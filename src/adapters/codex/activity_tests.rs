use std::io::Write;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;

const LEAD: Uuid = Uuid::from_u128(101);
const CHILD: Uuid = Uuid::from_u128(102);
const TURN: Uuid = Uuid::from_u128(201);

struct Fixture {
    root: TempDir,
    home: PathBuf,
    workspace: PathBuf,
    rollout: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("private fixture root");
        let home = root.path().join("provider");
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).expect("provider sessions");
        let workspace = root.path().join("workspace");
        std::fs::create_dir(&workspace).expect("test workspace");
        let rollout = sessions.join("exact-lead.jsonl");
        Self {
            root,
            home,
            workspace,
            rollout,
        }
    }

    fn index(&self, session: Uuid, path: &Path) {
        let connection = Connection::open(self.home.join("state_5.sqlite")).expect("fixture index");
        connection
            .execute(
                "CREATE TABLE IF NOT EXISTS threads(id TEXT PRIMARY KEY, rollout_path TEXT)",
                [],
            )
            .expect("fixture index schema");
        connection
            .execute(
                "INSERT INTO threads VALUES(?1,?2)",
                [session.to_string(), path.display().to_string()],
            )
            .expect("index the fixture");
    }

    fn observer(&self) -> Activity {
        Activity::new(self.home.clone(), LEAD, self.workspace.clone())
    }

    fn header(&self, session: Uuid, cwd: &Path) -> Value {
        json!({"type":"session_meta","payload":{"id":session,"cwd":cwd,"source":"exec"}})
    }
}

fn line(file: &mut File, record: Value) {
    writeln!(file, "{record}").expect("append native record");
}

fn turn(kind: &str, id: Uuid) -> Value {
    json!({"type": "event_msg", "payload": {"type": kind, "turn_id": id}})
}

fn child(record: &str, thread: Uuid, turn: Uuid, kind: Transition) -> Value {
    json!({"type": "event_msg", "payload": {"type": "item_completed", "thread_id": thread,
        "turn_id": turn, "item": {
            "type": "SubAgentActivity", "id": record, "kind": kind,
            "agent_thread_id": CHILD, "agent_path": "/root/check",
        },
    }})
}

#[test]
fn reads_only_typed_records_from_the_exact_first_turn() {
    let fixture = Fixture::new();
    fixture.index(LEAD, &fixture.rollout);
    let mut file = File::create(&fixture.rollout).expect("fixture rollout");
    line(&mut file, fixture.header(LEAD, &fixture.workspace));
    line(&mut file, turn("task_started", TURN));
    let first = child("first", LEAD, TURN, Transition::Started).to_string();
    let (head, tail) = first.split_at(first.len() - 5);
    write!(file, "{head}").expect("partial native record");
    let mut observer = fixture.observer();
    assert!(observer.poll().is_empty());
    writeln!(file, "{tail}").expect("complete native record");
    let starts = observer.finish();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].child_id, CHILD);
    assert_eq!(starts[0].transition, Transition::Started);
    assert!(
        observer.finish().is_empty(),
        "the cursor does not replay reads"
    );

    line(
        &mut file,
        child("foreign-lead", CHILD, TURN, Transition::Completed),
    );
    line(
        &mut file,
        child("foreign-turn", LEAD, CHILD, Transition::Completed),
    );
    let typed = child("text-only", LEAD, TURN, Transition::Completed);
    line(
        &mut file,
        json!({"type":"response_item","payload":{"text":typed.to_string()}}),
    );
    writeln!(file, "{}", "x".repeat(MAX_LINE)).expect("oversized line");
    writeln!(file, "{{broken").expect("malformed line");
    line(
        &mut file,
        child("complete", LEAD, TURN, Transition::Completed),
    );
    line(&mut file, turn("task_complete", TURN));
    line(&mut file, turn("task_started", CHILD));
    line(
        &mut file,
        child("later-turn", LEAD, CHILD, Transition::Completed),
    );
    let completions = observer.finish();
    assert_eq!(completions.len(), 1);
    assert_eq!(completions[0].record_id, "complete");
    assert_eq!(completions[0].transition, Transition::Completed);
    assert_eq!(observer.parser.state, State::Done);
}

#[test]
fn ignores_missing_catalog_rows_and_rollouts_outside_the_sessions_directory() {
    let fixture = Fixture::new();
    let mut observer = fixture.observer();
    assert!(observer.finish().is_empty());
    assert!(
        !fixture.home.join("state_5.sqlite").exists(),
        "readers must not create the index"
    );

    let other = fixture.root.path().join("outside.jsonl");
    let mut file = File::create(&other).expect("outside fixture");
    line(&mut file, fixture.header(LEAD, &fixture.workspace));
    line(&mut file, turn("task_started", TURN));
    line(&mut file, child("outside", LEAD, TURN, Transition::Started));
    fixture.index(CHILD, &other);
    assert!(
        observer.finish().is_empty(),
        "no index row for the exact lead"
    );
    std::os::unix::fs::symlink(other, &fixture.rollout).expect("outside path symlink");
    fixture.index(LEAD, &fixture.rollout);
    assert!(observer.finish().is_empty());
    assert!(
        observer.file.is_none(),
        "must not open an out-of-root rollout"
    );
}

#[test]
fn mismatched_metadata_cannot_supply_child_facts() {
    for (session, wrong_cwd, source) in [
        (CHILD, false, "exec"),
        (LEAD, true, "exec"),
        (LEAD, false, "cli"),
    ] {
        let fixture = Fixture::new();
        fixture.index(LEAD, &fixture.rollout);
        let cwd = if wrong_cwd {
            fixture.root.path()
        } else {
            &fixture.workspace
        };
        let mut file = File::create(&fixture.rollout).expect("mismatched rollout");
        let mut header = fixture.header(session, cwd);
        header["payload"]["source"] = source.into();
        line(&mut file, header);
        line(&mut file, turn("task_started", TURN));
        line(
            &mut file,
            child("not-owned", LEAD, TURN, Transition::Started),
        );
        let mut observer = fixture.observer();
        assert!(observer.finish().is_empty());
        assert_eq!(observer.parser.state, State::Done);
    }
}
