//! Runtime process-group ownership is anchored by an unreaped Child, never a stored PID.
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::execution::OBSERVATION_ATTEMPTS;

pub(super) fn observe_exit(child: &Child) -> Result<Option<WaitIdStatus>, String> {
    let pid = Pid::from_raw(child.id() as i32).ok_or("invalid child ID")?;
    process::waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map_err(|e| e.to_string())
}
pub(super) fn signal(child: &Child, signal: Signal) -> Result<(), String> {
    let _ = observe_exit(child)?; // ECHILD or unknown ownership never authorizes a signal.
    let group = Pid::from_raw(child.id() as i32).ok_or("invalid owned process group")?;
    process::kill_process_group(group, signal)
        .or_else(|e| {
            if e == rustix::io::Errno::SRCH {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(|e| e.to_string())
}
pub(super) fn nonblocking(fd: &impl std::os::fd::AsFd) -> Result<(), String> {
    let flags = rustix::fs::fcntl_getfl(fd).map_err(|e| e.to_string())?;
    rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())
}
/// Reads the live members of one process group without signalling any process.
///
/// # Errors
///
/// Returns an error when the bounded process observation fails.
pub(crate) fn group_members(group: u32) -> Result<Vec<u32>, String> {
    Ok(table()?.live_members(group))
}
#[derive(Debug)]
struct Record {
    pid: u32,
    parent: u32,
    group: u32,
    zombie: bool,
}
/// One bounded snapshot of the OS process table.
#[derive(Debug, Default)]
pub(super) struct Table(Vec<Record>);
impl Table {
    /// This snapshot is proof of stopped ordinary group members only.
    pub(super) fn live_members(&self, group: u32) -> Vec<u32> {
        self.0
            .iter()
            .filter(|record| record.group == group && !record.zombie)
            .map(|record| record.pid)
            .collect()
    }
    #[cfg(test)]
    pub(super) fn with_member(pid: u32, parent: u32, group: u32) -> Self {
        Self(vec![Record {
            pid,
            parent,
            group,
            zombie: false,
        }])
    }
}
pub(super) fn table() -> Result<Table, String> {
    let mut command = Command::new("/bin/ps");
    command
        .args(["-axo", "pid=,ppid=,pgid=,stat="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().ok_or("ps output missing")?;
    if let Err(e) = nonblocking(&stdout) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let result = (|| {
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if bytes.len() + n > 1024 * 1024 {
                        return Err("process observation exceeded 1 MiB".into());
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
            if Instant::now() >= deadline {
                return Err("process observation timed out".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("process observation failed".into());
        }
        let output = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let mut members = Vec::new();
        for line in output.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() != 4 {
                return Err("invalid process observation".into());
            }
            members.push(Record {
                pid: fields[0].parse::<u32>().map_err(|e| e.to_string())?,
                parent: fields[1].parse::<u32>().map_err(|e| e.to_string())?,
                group: fields[2].parse::<u32>().map_err(|e| e.to_string())?,
                zombie: fields[3].starts_with('Z'),
            });
        }
        Ok(Table(members))
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
/// Native shell tools can create subordinate groups. Runtime observations exclude false
/// stopped results, but never authorize signalling these PIDs or any saved restart identity.
#[derive(Default)]
pub(super) struct Descendants {
    seen: std::collections::BTreeSet<u32>,
}
impl Descendants {
    pub(super) fn remember_group_members(&mut self, members: Vec<u32>) {
        // A helper can be reparented before its first descendant observation.
        self.seen.extend(members);
    }

    /// Records new descendants of `leader` and reports whether all known descendants stopped.
    ///
    /// Each successful snapshot is a complete observation, so one earlier failure does not
    /// make later proof impossible.
    pub(super) fn observe_table(&mut self, table: &Table, leader: u32) -> bool {
        let mut parents = self.seen.clone();
        parents.insert(leader);
        loop {
            let previous = parents.len();
            for record in &table.0 {
                if parents.contains(&record.parent) {
                    parents.insert(record.pid);
                }
            }
            if parents.len() == previous {
                break;
            }
        }
        parents.remove(&leader);
        self.seen.extend(parents);
        !table
            .0
            .iter()
            .any(|record| self.seen.contains(&record.pid) && !record.zombie)
    }
}

/// The result of one failed observation attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Failure {
    /// Consecutive failed attempts, including this one.
    pub(super) count: u8,
    /// Menda gave up: no more attempts follow.
    pub(super) lost: bool,
}

/// Exponential retry schedule for process observation.
///
/// After failure `n` (1 to 4) the next attempt waits `base * 2^(n-1)`. Failure number
/// [`OBSERVATION_ATTEMPTS`] ends the schedule. A success resets the count.
#[derive(Debug, Default)]
pub(super) struct Backoff {
    failures: u8,
    retry_at: Option<Instant>,
}
impl Backoff {
    /// An attempt is allowed now. Always false after Menda gave up.
    pub(super) fn ready(&self, now: Instant) -> bool {
        !self.lost() && self.retry_at.is_none_or(|at| now >= at)
    }

    pub(super) fn lost(&self) -> bool {
        self.failures >= OBSERVATION_ATTEMPTS
    }

    /// A retry is scheduled and Menda has not given up.
    pub(super) fn retry_pending(&self) -> bool {
        self.failures > 0 && !self.lost()
    }

    pub(super) fn fail(&mut self, now: Instant, base: Duration) -> Failure {
        self.failures = self.failures.saturating_add(1).min(OBSERVATION_ATTEMPTS);
        let lost = self.lost();
        self.retry_at = (!lost).then(|| now + base.saturating_mul(1 << (self.failures - 1)));
        Failure {
            count: self.failures,
            lost,
        }
    }

    /// Returns true when this success ends a series of failures.
    pub(super) fn succeed(&mut self) -> bool {
        let changed = self.failures > 0;
        self.failures = 0;
        self.retry_at = None;
        changed
    }
}

pub(super) fn birth(pid: u32) -> String {
    #[cfg(target_os = "linux")]
    {
        format!(
            "linux /proc stat: {} | boot: {}",
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .unwrap_or_else(|_| "unavailable".into()),
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .unwrap_or_else(|_| "unavailable".into())
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!(
            "runtime-owned unreaped Child pid={pid}; observed UNIX time {:?}; diagnostic only, no restart signalling authority",
            std::time::SystemTime::now()
        )
    }
}
