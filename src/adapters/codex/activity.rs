//! Read typed child-session facts from the exact Codex exec rollout.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use rustix::fs::{Mode, OFlags};
use serde::Deserialize;
use uuid::Uuid;

use crate::core::run_activity::{Observation, Transition};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const POLL_BYTES: usize = 128 * 1024;
const FINAL_BYTES: usize = 1024 * 1024;
const MAX_LINE: usize = 256 * 1024;
const MAX_FIELD: usize = 160;

/// An optional, incremental observer for one lead session.
pub(crate) struct Activity {
    home: PathBuf,
    file: Option<File>,
    next_poll: Instant,
    parser: Parser,
}

impl Activity {
    /// Resolve the same Codex home as the process started in the workspace.
    pub(crate) fn for_lead(id: &str, workspace: &Path) -> Option<Self> {
        // In-process daemon tests use fake providers. The separate binary tests
        // supply a private Codex home and cover the live observer connection.
        if cfg!(test) {
            return None;
        }
        let home = match std::env::var_os("CODEX_HOME").filter(|path| !path.is_empty()) {
            Some(path) => workspace.join(path),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".codex"),
        };
        Some(Self::new(home, Uuid::parse_str(id).ok()?, workspace.into()))
    }

    fn new(home: PathBuf, lead_id: Uuid, workspace: PathBuf) -> Self {
        Self {
            home,
            file: None,
            next_poll: Instant::now(),
            parser: Parser {
                lead_id,
                workspace,
                state: State::Metadata,
                line: Vec::new(),
                discard: false,
            },
        }
    }

    /// Read a bounded slice while the process runs. Missing data is not a run error.
    pub(crate) fn poll(&mut self) -> Vec<Observation> {
        let now = Instant::now();
        if now < self.next_poll {
            return Vec::new();
        }
        self.next_poll = now + POLL_INTERVAL;
        self.read(POLL_BYTES)
    }

    /// Make one final bounded read without waiting for the next poll.
    pub(crate) fn finish(&mut self) -> Vec<Observation> {
        self.read(FINAL_BYTES)
    }

    fn read(&mut self, limit: usize) -> Vec<Observation> {
        if self.parser.state == State::Done {
            return Vec::new();
        }
        if self.file.is_none() {
            self.file = self.open();
        }
        let Some(file) = &mut self.file else {
            return Vec::new();
        };
        let mut observations = Vec::new();
        let mut remaining = limit;
        let mut buffer = [0_u8; 8192];
        while remaining > 0 && self.parser.state != State::Done {
            let capacity = buffer.len().min(remaining);
            let Ok(read) = file.read(&mut buffer[..capacity]) else {
                break;
            };
            if read == 0 {
                break;
            }
            self.parser.push(&buffer[..read], &mut observations);
            remaining -= read;
        }
        observations
    }

    fn open(&self) -> Option<File> {
        let home = self.home.canonicalize().ok()?;
        let path = home.join("state_5.sqlite");
        if !std::fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        // Do not initiate a WAL shared-memory file in the provider's directory.
        if path.with_extension("sqlite-wal").exists()
            && !path.with_extension("sqlite-shm").is_file()
        {
            return None;
        }
        let index = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        index.busy_timeout(Duration::ZERO).ok()?;
        let path: String = index
            .query_row(
                "SELECT rollout_path FROM threads WHERE id=?1",
                [self.parser.lead_id.to_string()],
                |row| row.get(0),
            )
            .ok()?;
        let sessions = home.join("sessions").canonicalize().ok()?;
        let path = PathBuf::from(path).canonicalize().ok()?;
        if !sessions.starts_with(&home) || !path.starts_with(&sessions) {
            return None;
        }
        let file = File::from(
            rustix::fs::open(
                &path,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .ok()?,
        );
        file.metadata().ok()?.is_file().then_some(file)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Metadata,
    AwaitTurn,
    Turn(Uuid),
    Done,
}

struct Parser {
    lead_id: Uuid,
    workspace: PathBuf,
    state: State,
    line: Vec<u8>,
    discard: bool,
}

impl Parser {
    fn push(&mut self, bytes: &[u8], observations: &mut Vec<Observation>) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.state == State::Done {
                break;
            }
            if self.line.len() + part.len() > MAX_LINE {
                self.discard = true;
                self.line.clear();
            }
            if !self.discard {
                self.line.extend_from_slice(part);
            }
            if part.ends_with(b"\n") {
                if self.discard {
                    if self.state == State::Metadata {
                        self.state = State::Done;
                    }
                } else if let Some(observation) = self.record() {
                    observations.push(observation);
                }
                self.line.clear();
                self.discard = false;
            }
        }
    }

    fn record(&mut self) -> Option<Observation> {
        if self.state == State::Metadata {
            self.state = State::Done;
            let header = serde_json::from_slice::<Record<Session>>(&self.line).ok()?;
            if header.kind == "session_meta"
                && header.payload.id == self.lead_id
                && header.payload.cwd == self.workspace
                && header.payload.source == "exec"
            {
                self.state = State::AwaitTurn;
            }
            return None;
        }

        let record = serde_json::from_slice::<Record<ProviderEvent>>(&self.line).ok()?;
        if record.kind != "event_msg" {
            return None;
        }
        let event = record.payload;
        if event.thread_id.is_some_and(|thread| thread != self.lead_id) {
            return None;
        }
        let turn = event.turn_id.filter(|turn| !turn.is_nil())?;
        match (&self.state, event.kind.as_str()) {
            (State::AwaitTurn, "task_started") => self.state = State::Turn(turn),
            (State::Turn(active), "task_complete") if *active == turn => self.state = State::Done,
            (State::Turn(active), "task_started") if *active != turn => self.state = State::Done,
            (State::Turn(active), "item_completed")
                if *active == turn && event.thread_id == Some(self.lead_id) =>
            {
                return event.item?.observation(self.lead_id);
            }
            _ => {}
        }
        None
    }
}

#[derive(Deserialize)]
struct Record<T> {
    #[serde(rename = "type")]
    kind: String,
    payload: T,
}

#[derive(Deserialize)]
struct Session {
    id: Uuid,
    cwd: PathBuf,
    source: String,
}

#[derive(Deserialize)]
struct ProviderEvent {
    #[serde(rename = "type")]
    kind: String,
    turn_id: Option<Uuid>,
    thread_id: Option<Uuid>,
    item: Option<ChildItem>,
}

#[derive(Deserialize)]
struct ChildItem {
    #[serde(rename = "type")]
    kind: String,
    id: String,
    agent_thread_id: Uuid,
    agent_path: String,
    #[serde(rename = "kind")]
    transition: Transition,
}

impl ChildItem {
    fn observation(self, lead: Uuid) -> Option<Observation> {
        let valid = |field: &str| {
            !field.trim().is_empty()
                && field.len() <= MAX_FIELD
                && !field.chars().any(char::is_control)
        };
        (self.kind == "SubAgentActivity"
            && self.agent_thread_id != lead
            && !self.agent_thread_id.is_nil()
            && valid(&self.id)
            && valid(&self.agent_path))
        .then_some(Observation {
            record_id: self.id,
            child_id: self.agent_thread_id,
            agent_path: self.agent_path,
            transition: self.transition,
        })
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
