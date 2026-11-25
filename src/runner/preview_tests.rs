use super::*;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
};
const THREAD: &str = "01900000-0000-7000-8000-000000000005";
fn fixture() -> (tempfile::TempDir, Execution) {
    let root = tempfile::tempdir().expect("private app");
    let path = root.path().join("artifacts/task/executions/run");
    let mut builder = fs::DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(&path)
        .expect("private artifacts");
    let execution = serde_json::from_value(serde_json::json!({
        "id":uuid::Uuid::new_v4().to_string(),"workstream_id":"task","launch_token":"token","fixture":false,"scenario":null,
        "spec":{"executable":"/never-called","arguments":[],"directory":root.path(),"prompt":"","timeout_seconds":1,"output_limit":1048576,"artifacts":path,"permission":"read-only"},
        "phase":{"phase":"running"},"process":null,"cancellation_requested":false,"intended_at":1,"finished_at":null
    })).expect("recorded execution");
    (root, execution)
}
fn write(execution: &Execution, bytes: &[u8]) {
    let path = execution.spec.artifacts.join("stdout.log");
    fs::write(&path, bytes).expect("retained log");
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("private log");
}
fn event(kind: &str, text: &str) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"item.completed","item":{"type":kind,"text":text}})
    )
}
fn thread() -> String {
    format!("{{\"type\":\"thread.started\",\"thread_id\":\"{THREAD}\"}}\n")
}
#[test]
fn retained_file_supplies_exact_identity_and_latest_assistant_message_and_refreshes() {
    let (_root, execution) = fixture();
    write(
        &execution,
        format!(
            "{}{}{}{}",
            thread(),
            event("agent_message", "First message"),
            event("command_execution", "tool secret"),
            event("agent_message", "Latest e\u{301} 👩‍💻 message")
        )
        .as_bytes(),
    );
    let preview = read(&execution);
    assert_eq!(preview.task_id, execution.workstream_id);
    assert_eq!(preview.execution_id, execution.id);
    assert_eq!(preview.session_id.as_deref(), Some(THREAD));
    assert_eq!(preview.source, Source::AssistantMessage);
    assert_eq!(preview.text, "Latest e\u{301} 👩‍💻 message");
    assert_eq!(
        read(&execution),
        preview,
        "unchanged observation is reusable"
    );
    write(
        &execution,
        format!(
            "{}{}",
            thread(),
            event("agent_message", "A different complete assistant message")
        )
        .as_bytes(),
    );
    assert_eq!(
        read(&execution).text,
        "A different complete assistant message"
    );
}
#[test]
fn missing_identity_file_and_invalid_events_are_explicitly_unavailable() {
    let (_root, mut execution) = fixture();
    assert_eq!(read(&execution).source, Source::Unavailable);
    write(
        &execution,
        event("agent_message", "Without a thread").as_bytes(),
    );
    let missing = read(&execution);
    assert_eq!(missing.source, Source::Unavailable);
    assert!(missing.session_id.is_none());
    let mut bytes = format!(
        "{}bad json\n{}{}",
        thread(),
        event("command_execution", "secret"),
        event("agent_message", &"x".repeat(256 * 1024))
    )
    .into_bytes();
    bytes.extend_from_slice(
        b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"",
    );
    bytes.extend_from_slice(&[0xf0, 0x9f]); // Unfinished UTF-8 and unfinished JSON event.
    write(&execution, &bytes);
    assert_eq!(read(&execution).source, Source::Unavailable);
    bytes.push(b'\n');
    bytes.extend_from_slice(event("agent_message", "Recovered complete message").as_bytes());
    write(&execution, &bytes);
    assert_eq!(read(&execution).text, "Recovered complete message");
    execution.spec.output_limit = 8;
    assert_eq!(
        read(&execution).source,
        Source::Unavailable,
        "quota failures cannot reuse a prior message"
    );
}
#[test]
fn validated_completed_summary_does_not_depend_on_the_log() {
    let (_root, mut execution) = fixture();
    execution.native_result = Some(crate::core::provider::NativeResult {
        session_id: THREAD.into(),
        outcome: crate::core::outcomes::Outcome::SafeProcessFailure {
            reason: "Known validated failure summary".into(),
        },
    });
    let preview = read(&execution);
    assert_eq!(preview.source, Source::LastResult);
    assert_eq!(preview.session_id.as_deref(), Some(THREAD));
    assert_eq!(preview.text, "Known validated failure summary");
}
