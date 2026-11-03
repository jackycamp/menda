use super::*;
use crate::core::execution::{FixtureScenario, Phase, Spec};
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn specification(root: &std::path::Path) -> Execution {
    let cwd = root.join("workspace with spaces");
    fs::create_dir(&cwd).expect("fixture cwd");
    let executable = root.join("fixture script.sh");
    fs::write(&executable,r#"#!/bin/sh
printf '%s' "$1" > argv.txt
cat > fixture-prompt.json
printf 'fixture subprocess wrote this file\n' > fixture-output.txt
printf 'fixture stdout\n'
printf 'fixture stderr\n' >&2
printf '{"fixture":true,"execution_id":"%s","launch_token":"%s","summary":"verified local fixture","verification_passed":true}' "$MENDA_EXECUTION_ID" "$MENDA_LAUNCH_TOKEN" > "$2"
"#).expect("fixture executable");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("executable");
    let artifacts = root.join("artifacts/task/executions/run");
    Execution {
        id: "run".into(),
        workstream_id: "task".into(),
        launch_token: "token".into(),
        fixture: true,
        scenario: FixtureScenario::Happy,
        spec: Spec {
            executable: "/bin/sh".into(),
            arguments: vec![
                executable.to_string_lossy().into_owned(),
                "$HOME $(touch escaped) ; * space".into(),
                artifacts
                    .join("fixture-result.json")
                    .to_string_lossy()
                    .into_owned(),
            ],
            directory: cwd,
            prompt: "{\"prompt\":\"spaces, Unicode ✓ and \\\"quotes\\\"\"}".into(),
            timeout_seconds: 5,
            output_limit: 65536,
            artifacts,
            permission: "local test fixture".into(),
        },
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: None,
    }
}
fn apply(execution: &mut Execution, update: Update) -> Result<Execution, String> {
    if let Update::Started(process) = update {
        execution.phase = Phase::Running;
        execution.process = Some(process);
    }
    Ok(execution.clone())
}
#[test]
fn explicit_argv_cwd_prompt_and_both_streams_round_trip_without_shell_interpolation() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = specification(root.path());
    let mut observed = execution.clone();
    let outcome = run(execution.clone(), Arc::new(AtomicU8::new(0)), |update| {
        apply(&mut observed, update)
    });
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped);
    assert_eq!(
        fs::read_to_string(execution.spec.directory.join("argv.txt")).expect("argv"),
        execution.spec.arguments[1]
    );
    assert!(!execution.spec.directory.join("escaped").exists());
    assert_eq!(
        fs::read_to_string(execution.spec.directory.join("fixture-prompt.json")).expect("prompt"),
        execution.spec.prompt
    );
    for stream in ["stdout", "stderr"] {
        assert!(
            fs::read_to_string(execution.spec.artifacts.join(format!("{stream}.log")))
                .expect("log")
                .contains(stream)
        );
    }
}
#[test]
fn retained_log_failure_prevents_spawn_and_never_follows_an_artifact_directory_alias() {
    let root = tempfile::tempdir().expect("isolated application");
    let execution = specification(root.path());
    fs::create_dir(root.path().join("artifacts")).expect("artifact root");
    fs::set_permissions(
        root.path().join("artifacts"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("root private");
    let outside = tempfile::tempdir().expect("outside");
    std::os::unix::fs::symlink(outside.path(), root.path().join("artifacts/task")).expect("alias");
    let mut observed = execution.clone();
    let outcome = run(execution.clone(), Arc::new(AtomicU8::new(0)), |update| {
        apply(&mut observed, update)
    });
    assert!(!outcome.success);
    assert!(outcome.stopped);
    assert!(observed.process.is_none());
    assert_eq!(
        fs::read_dir(outside.path())
            .expect("outside untouched")
            .count(),
        0
    );
    assert!(!execution.spec.directory.join("argv.txt").exists());
}
