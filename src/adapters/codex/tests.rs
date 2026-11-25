use super::*;
use crate::core::execution::{Phase, Spec};
use crate::core::settings::Agent;
use crate::core::workflow::Step;
use serde_json::{Value, json};
use std::path::PathBuf;
fn agent() -> Agent {
    Agent {
        command: "codex".into(),
        model: None,
        effort: None,
        model_configured: false,
        effort_configured: false,
    }
}
fn directory() -> Identity {
    Identity {
        path: "/fixture/repo".into(),
        device: 1,
        inode: 2,
    }
}
fn native_contract(step: Step) -> Contract {
    contract(
        "task",
        step,
        agent(),
        &directory(),
        "codex-cli 0.166.0".into(),
        None,
    )
    .expect("contract")
}
fn final_value() -> Value {
    json!({"status":"success","result":{"summary":"Implemented","files_changed":["greeting.py"],"verification":{"checks":[{"command":"python3 -m unittest","working_directory":".","status":"passed","exit_code":0,"reason":"","evidence":["stdout.log"]}],"gaps":[]}},"intervention":null})
}
fn event_log(value: &Value) -> Vec<u8> {
    let events = [
        json!({"type":"thread.started","thread_id":"01900000-0000-7000-8000-000000000001"}),
        json!({"type":"turn.started"}),
        json!({"type":"item.completed","item":{"type":"agent_message","text":"Inspecting the project."}}),
        json!({"type":"item.completed","item":{"type":"agent_message","text":value.to_string()}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":10}}),
    ];
    events
        .iter()
        .map(|event| format!("{event}\n"))
        .collect::<String>()
        .into_bytes()
}
#[test]
fn commands_pin_role_permissions_exact_session_and_disable_unrelated_integrations() {
    for step in [Step::Plan, Step::Implement, Step::Review, Step::Assess] {
        let c = native_contract(step);
        let args = arguments(
            &c,
            Path::new("/fixture/repo"),
            Path::new("/fixture/artifacts"),
        );
        assert_eq!(&args[..3], ["--no-daemon", "exec", "--ignore-user-config"]);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--sandbox", Policy::for_step(step).name()])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-c", "approval_policy=\"never\""])
        );
        assert!(args.windows(2).any(|pair| pair == ["-C", "/fixture/repo"]));
        for feature in ["hooks", "apps", "plugins", "multi_agent"] {
            assert!(args.windows(2).any(|pair| pair == ["--disable", feature]));
        }
        for forbidden in [
            "--last",
            "--all",
            "--ignore-rules",
            "--approve-for-me",
            "--dangerously-bypass-approvals-and-sandbox",
        ] {
            assert!(!args.iter().any(|a| a == forbidden));
        }
        let schema = schema::for_step(step);
        assert_eq!(schema["additionalProperties"], false);
    }
    let session = Session {
        id: "01900000-0000-7000-8000-000000000001".into(),
        task: "task".into(),
        step: Step::Plan,
        agent: agent(),
        directory: directory(),
        policy: Policy::ReadOnly,
    };
    let resumed = contract(
        "task",
        Step::Assess,
        agent(),
        &directory(),
        "codex-cli 0.166.0".into(),
        Some(&session),
    )
    .expect("Lead-compatible resume");
    assert!(
        arguments(
            &resumed,
            Path::new("/fixture/repo"),
            Path::new("/fixture/artifacts")
        )
        .windows(2)
        .any(|p| p == ["resume", session.id.as_str()])
    );
    for step in [Step::Implement, Step::Review] {
        assert!(
            contract(
                "task",
                step,
                agent(),
                &directory(),
                "version".into(),
                Some(&session)
            )
            .is_err()
        );
    }
    let mut changed = agent();
    changed.model = Some("different-model".into());
    assert!(
        contract(
            "task",
            Step::Plan,
            changed,
            &directory(),
            "version".into(),
            Some(&session)
        )
        .is_err()
    );
    assert!(
        contract(
            "another-task",
            Step::Plan,
            agent(),
            &directory(),
            "version".into(),
            Some(&session)
        )
        .is_err()
    );
}
#[test]
fn native_events_and_role_contracts_have_independent_failure_guards() {
    let value = final_value();
    let c = native_contract(Step::Implement);
    let log = event_log(&value);
    let good =
        events::decode(&log, value.to_string().as_bytes(), &c).expect("native and role success");
    assert!(matches!(
        good.outcome,
        crate::core::outcomes::Outcome::Implement(_)
    ));
    let native_lines: Vec<&[u8]> = log
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .collect();
    for remove in [0, 1, 3, 4] {
        let altered = native_lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != remove)
            .flat_map(|(_, line)| line.iter().copied().chain([b'\n']))
            .collect::<Vec<_>>();
        assert!(
            events::decode(&altered, value.to_string().as_bytes(), &c).is_err(),
            "removed event {remove}"
        );
    }
    for native_error in [
        json!({"type":"error","message":"authentication lost"}),
        json!({"type":"turn.failed","error":{"message":"model unavailable"}}),
    ] {
        let altered = [
            native_error.to_string().into_bytes(),
            vec![b'\n'],
            log.clone(),
        ]
        .concat();
        assert!(events::decode(&altered, value.to_string().as_bytes(), &c).is_err());
    }
    let duplicate = [native_lines[0], b"\n", &log].concat();
    assert!(events::decode(&duplicate, value.to_string().as_bytes(), &c).is_err());
    assert!(events::decode(b"{broken}\n", b"{}", &c).is_err());
    assert!(events::decode(&vec![b'x'; 256 * 1024 + 1], b"{}", &c).is_err());
    assert!(events::decode(&log, b"{}", &c).is_err());
    let mut resumed = c.clone();
    resumed.requested_session = Some("01900000-0000-7000-8000-000000000002".into());
    assert!(events::decode(&log, value.to_string().as_bytes(), &resumed).is_err());
    for invalid in [
        json!({"status":"success","result":{"summary":"missing verification","files_changed":[]},"intervention":null}),
        json!({"status":"needs_intervention","result":null,"intervention":{"reason":"permission denied","requested_information":"Choose an available check","verification":null}}),
    ] {
        assert!(events::decode(&event_log(&invalid), invalid.to_string().as_bytes(), &c).is_err());
    }
    let mut bad_reference = value.clone();
    bad_reference["result"]["verification"]["checks"][0]["evidence"] = json!(["../../unrecorded"]);
    assert!(
        events::decode(
            &event_log(&bad_reference),
            bad_reference.to_string().as_bytes(),
            &c
        )
        .is_err()
    );
}
fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .status()
        .expect("fixture Git");
    assert!(status.success());
}
#[test]
fn project_configuration_is_rejected_before_any_provider_command() {
    let root = tempfile::tempdir().expect("isolated project");
    git(root.path(), &["init", "--quiet"]);
    std::fs::create_dir(root.path().join(".codex")).expect("project config directory");
    std::fs::write(
        root.path().join(".codex/config.toml"),
        "[mcp_servers.unrelated]\ncommand=\"do-not-run\"\n",
    )
    .expect("unsupported project layer");
    let mut agent = agent();
    agent.command = "/does-not-exist-and-must-not-run".into();
    assert!(
        capability(&agent, root.path())
            .expect_err("project config rejected first")
            .contains("Project Codex configuration")
    );
}
fn live_fixture() -> (tempfile::TempDir, PathBuf) {
    assert_eq!(
        std::env::var("MENDA_CODEX_LIVE").as_deref(),
        Ok("1"),
        "explicit opt-in required"
    );
    let root = tempfile::tempdir().expect("isolated live application");
    let source = root.path().join("source");
    std::fs::create_dir(&source).expect("source");
    git(&source, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(source.join("seed"), "fixture\n").expect("seed");
    git(&source, &["add", "seed"]);
    git(
        &source,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "seed",
        ],
    );
    let workspace = root.path().join("workspace");
    git(
        &source,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "adapter-probe",
            workspace.to_str().expect("path"),
        ],
    );
    (root, workspace)
}
fn invocation(
    root: &Path,
    workspace: &Path,
    step: Step,
    prompt: String,
    session: Option<&Session>,
) -> Execution {
    let agent = agent();
    let identity = crate::worktrees::identity(workspace).expect("workspace identity");
    let version = capability(&agent, workspace).expect("native Codex available");
    let contract = contract("task", step, agent.clone(), &identity, version, session)
        .expect("compatible contract");
    let id = uuid::Uuid::new_v4().to_string();
    let artifacts = root.join("artifacts/task/executions").join(&id);
    let prompt = format!(
        "Work only in this disposable repository. Do not read home/auth/config. Do not commit/merge/reset/stash, change branches or remove pre-existing work. {prompt}\nReturn only the schema JSON envelope. Success: status success, result for the requested role, intervention null. If blocked: status needs_intervention, result null, intervention with reason/requested_information/verification. Verification evidence references use stdout.log or stderr.log only."
    );
    Execution {
        id,
        workstream_id: "task".into(),
        launch_token: uuid::Uuid::new_v4().to_string(),
        fixture: false,
        scenario: None,
        contract: ResultContract::Codex(contract.clone()),
        native_result: None,
        spec: Spec {
            executable: agent.command,
            arguments: arguments(&contract, workspace, &artifacts),
            directory: workspace.into(),
            prompt,
            timeout_seconds: 120,
            output_limit: 8 * 1024 * 1024,
            artifacts,
            permission: format!("{}; approval never", contract.policy.name()),
        },
        phase: Phase::LaunchIntended,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: None,
    }
}
fn run(
    execution: Execution,
    stop: std::sync::Arc<std::sync::atomic::AtomicU8>,
) -> crate::runner::Outcome {
    let mut current = execution.clone();
    crate::runner::run(execution, stop, |update| {
        if let crate::core::execution::Update::Started(process) = update {
            current.phase = Phase::Running;
            current.process = Some(process);
        }
        Ok(current.clone())
    })
}
#[test]
#[ignore = "explicit opt-in live native Codex adapter acceptance"]
fn live_new_and_exact_resume_validate_native_result_in_disposable_worktree() {
    let (root, workspace) = live_fixture();
    let prompt = "You are the Task Lead for a tiny capability task. Read seed using a shell command. Return a plan to add a greeting function and a test, with acceptance criteria, exclusions, verification_requirements and assignment. Do not modify source.";
    let execution = invocation(root.path(), &workspace, Step::Plan, prompt.into(), None);
    let outcome = run(execution.clone(), Default::default());
    assert!(outcome.success, "{outcome:?}");
    assert!(outcome.stopped);
    let result = retained(&execution).expect("retained native identity and result");
    let session = Session {
        id: result.session_id,
        task: "task".into(),
        step: Step::Plan,
        agent: agent(),
        directory: crate::worktrees::identity(&workspace).expect("identity"),
        policy: Policy::ReadOnly,
    };
    let resumed = invocation(
        root.path(),
        &workspace,
        Step::Plan,
        prompt.into(),
        Some(&session),
    );
    let outcome = run(resumed.clone(), Default::default());
    assert!(outcome.success, "{outcome:?}");
    assert_eq!(
        retained(&resumed).expect("resumed result").session_id,
        session.id
    );
    assert_eq!(
        std::fs::read(workspace.join("seed")).expect("source"),
        b"fixture\n"
    );
    println!(
        "Live new/resume adapter evidence: {}",
        root.path().display()
    );
    let _ = root.keep();
}

#[test]
#[ignore = "explicit opt-in native Codex descendant cancellation acceptance"]
fn live_cancel_stops_native_shell_command_and_its_child() {
    let (root, workspace) = live_fixture();
    std::fs::write(workspace.join("long.py"),r#"import os,pathlib,subprocess,sys,time
root=pathlib.Path.cwd()
child=subprocess.Popen([sys.executable,'-c',"import pathlib,time,os; p=pathlib.Path('child.pid'); p.write_text(str(os.getpid())); [(pathlib.Path('ticks').open('a').write('tick\\n'),time.sleep(.1)) for _ in range(1200)]"])
(root/'parent.pid').write_text(str(os.getpid()))
child.wait()
"#).expect("test-owned long command");
    let execution=invocation(root.path(),&workspace,Step::Implement,"Run python3 long.py in the foreground through your shell tool and wait for it. This command is intentionally long-running for a cancellation test. Do not background, detach or execute any other command. Do not edit files. If it completes, report verification truthfully.".into(),None);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let runner_stop = stop.clone();
    let worker = std::thread::spawn(move || run(execution, runner_stop));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while !workspace.join("child.pid").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    stop.store(crate::runner::CANCEL, std::sync::atomic::Ordering::SeqCst);
    let outcome = worker.join().expect("native runner thread");
    let mut survivors = Vec::new();
    for marker in ["parent.pid", "child.pid"] {
        if let Ok(pid) = std::fs::read_to_string(workspace.join(marker)) {
            let pid = pid.trim().parse::<i32>().expect("test child PID");
            if rustix::process::Pid::from_raw(pid)
                .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
            {
                survivors.push(pid);
            }
        }
    }
    let before = std::fs::read(workspace.join("ticks")).unwrap_or_default();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let after = std::fs::read(workspace.join("ticks")).unwrap_or_default();
    // These PIDs come only from this explicitly test-owned command's live markers.
    for pid in &survivors {
        if let Some(pid) = rustix::process::Pid::from_raw(*pid) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
    assert!(
        workspace.join("child.pid").exists(),
        "native tool did not start the intended command: {outcome:?}"
    );
    assert!(
        survivors.is_empty(),
        "native command survivors {survivors:?}; runner outcome {outcome:?}"
    );
    assert_eq!(before, after, "files must stop changing after cancellation");
    assert!(!outcome.success);
    assert!(outcome.stopped, "{outcome:?}");
    println!(
        "Live native cancellation evidence: {}",
        root.path().display()
    );
    let _ = root.keep();
}
