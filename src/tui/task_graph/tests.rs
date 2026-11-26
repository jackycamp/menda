use super::*;
use crate::core::{
    exec::Exec,
    outcomes::Outcome,
    provider::{Contract, NativeResult, Policy},
    settings::{Planned, Role, WorkspaceMode},
    workflow::{Scenario, Workflow},
};
use crate::model::{Draft, Status};

fn task() -> Task {
    let mut task = Task::todo(Draft {
        title: "Greeting".into(),
        repo: "/fixture/repo".into(),
        objective: "Add greeting".into(),
        acceptance: String::new(),
    });
    task.record = Some(
        serde_json::from_value(serde_json::json!({
            "id":"task", "project_id":"project", "title":"Greeting", "objective":"Add greeting",
            "acceptance":"", "status":"todo", "revision":1, "created_at":1, "updated_at":1
        }))
        .expect("fixture task"),
    );
    task
}

fn planned() -> Planned {
    let config = crate::config::Config::defaults(std::path::Path::new("/fixture/app"));
    let role = Role {
        provider: config.default_agent,
        agent: config.agent(config.default_agent),
    };
    Planned {
        workspace_mode: WorkspaceMode::Existing,
        worktree_directory: "/fixture/unused".into(),
        base_branch_choice: "current".into(),
        base_branch: "feature".into(),
        base_branch_issue: None,
        implementation: role.clone(),
        review: role.clone(),
        lead: role,
        max_concurrent_agents: 1,
        max_review_iterations: 2,
        max_process_retries: 1,
        step_timeout_seconds: 10,
        resume_sessions: false,
        unattended_default: false,
        unattended_opt_in: false,
    }
}

fn native_task() -> Task {
    let mut task = task();
    task.record.as_mut().expect("record").exec = Some(Exec {
        initial_snapshot: "initial".into(),
        expected_fingerprint: None,
        pending_snapshot: None,
        approved_snapshot: None,
        review_snapshot: None,
        review_fingerprint: None,
        cancellation_requested: false,
        sessions: vec![],
    });
    task
}

fn execution(id: &str, step: Step, phase: ExecutionPhase) -> Execution {
    Execution {
        id: id.into(),
        workstream_id: "task".into(),
        launch_token: id.into(),
        fixture: false,
        scenario: None,
        contract: ResultContract::Codex(Contract {
            step,
            agent: planned().lead.agent,
            cli_version: "fixture".into(),
            policy: Policy::ReadOnly,
            requested_session: None,
            source_fingerprint: None,
        }),
        native_result: None,
        spec: crate::core::execution::Spec {
            executable: "/fixture/codex".into(),
            arguments: vec![],
            directory: "/fixture/repo".into(),
            prompt: String::new(),
            timeout_seconds: 10,
            output_limit: 100,
            artifacts: "/fixture/artifacts".into(),
            permission: "read-only".into(),
        },
        phase,
        process: None,
        cancellation_requested: false,
        intended_at: 1,
        finished_at: None,
    }
}

#[test]
fn repeated_steps_preserve_insertion_order_and_form_a_cycle() {
    let task = native_task();
    let executions: Vec<_> = [
        Step::Plan,
        Step::Implement,
        Step::Review,
        Step::Assess,
        Step::Implement,
        Step::Review,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, step)| execution(&format!("{}", 9 - i), step, ExecutionPhase::Running))
    .collect();
    let graph = Graph::recorded(&task, &executions, &[]);
    assert_eq!(
        graph.nodes.iter().map(|n| n.step).collect::<Vec<_>>(),
        vec![
            Some(Step::Plan),
            Some(Step::Implement),
            Some(Step::Review),
            Some(Step::Assess)
        ]
    );
    assert_eq!(graph.edges, vec![(0, 1), (1, 2), (2, 3), (3, 1)]);
}

#[test]
fn current_execution_replaces_stale_history_without_duplicate_nodes_or_edges() {
    let mut task = native_task();
    let stale = execution("current", Step::Implement, ExecutionPhase::LaunchIntended);
    task.record.as_mut().expect("record").execution = Some(execution(
        "current",
        Step::Implement,
        ExecutionPhase::Running,
    ));
    let graph = Graph::recorded(&task, &[stale.clone(), stale], &[]);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].status, "Running");
    assert!(graph.edges.is_empty());
    let graph = Graph::recorded(&task, &[], &[]);
    assert_eq!(graph.nodes[0].step, Some(Step::Implement));
}

#[test]
fn failed_stopped_and_interrupted_work_never_appears_done() {
    for (phase, status) in [
        (
            ExecutionPhase::Finished {
                success: true,
                stopped: false,
                reason: String::new(),
                exit_code: Some(0),
            },
            "Failed",
        ),
        (
            ExecutionPhase::Finished {
                success: false,
                stopped: true,
                reason: String::new(),
                exit_code: None,
            },
            "Stopped",
        ),
        (
            ExecutionPhase::Interrupted {
                reason: "Uncertain".into(),
            },
            "Interrupted",
        ),
    ] {
        let graph = Graph::recorded(&native_task(), &[execution("one", Step::Plan, phase)], &[]);
        assert_eq!(graph.nodes[0].status, status);
    }
    let mut valid = execution(
        "valid",
        Step::Plan,
        ExecutionPhase::Finished {
            success: true,
            stopped: false,
            reason: String::new(),
            exit_code: Some(0),
        },
    );
    valid.native_result = Some(NativeResult {
        session_id: "saved".into(),
        outcome: Outcome::SafeProcessFailure {
            reason: "Retry".into(),
        },
    });
    assert_eq!(
        Graph::recorded(&native_task(), &[valid], &[]).nodes[0].status,
        "Failed"
    );
}

#[test]
fn simulation_uses_attempts_and_has_no_future_nodes() {
    let mut task = task();
    task.record.as_mut().expect("record").workflow = Some(Workflow::new_simulated(
        planned(),
        Scenario::Happy,
        "fake-lead".into(),
        "fake-implementation".into(),
    ));
    let attempts: Vec<_> = [Step::Plan, Step::Implement, Step::Review, Step::Implement]
        .into_iter()
        .enumerate()
        .map(|(i, step)| Attempt {
            id: i.to_string(),
            step,
            pass: 1,
            attempt_number: 1,
            session_id: "fake".into(),
            started_at: 1,
            finished_at: Some(1),
            result: Some(AttemptResult::Interrupted),
            artifact_path: None,
        })
        .collect();
    let graph = Graph::recorded(&task, &[], &attempts);
    assert_eq!(graph.nodes.len(), 3);
    assert_eq!(graph.edges, vec![(0, 1), (1, 2), (2, 1)]);
    assert!(graph.nodes.iter().all(|n| n.status == "Interrupted"));
}

#[test]
fn empty_task_does_not_invent_a_workflow_or_branch() {
    let task = task();
    let graph = Graph::recorded(&task, &[], &[]);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].label, "Task");
    assert_eq!(graph.nodes[0].status, "Todo");
    assert!(graph.edges.is_empty());
    assert_eq!(branch(&task), "—");
}

#[test]
fn retained_checkout_branch_remains_visible_after_completion() {
    use crate::core::{
        checkout::{Baseline, Checkout, Choice, InitialChanges, State},
        workspace::Identity,
    };
    let identity = Identity {
        path: "/fixture/repo".into(),
        device: 1,
        inode: 2,
    };
    let mut task = task();
    task.status = Status::Completed;
    task.record.as_mut().expect("record").checkout = Some(Checkout {
        owner: "task".into(),
        token: "token".into(),
        repository: identity.clone(),
        workspace: identity.clone(),
        git_directory: identity,
        original_branch: "feature".into(),
        branch: "feature/greeting".into(),
        starting_commit: "pinned".into(),
        choice: Choice::Current,
        effective: planned(),
        baseline: Baseline {
            directory: "/fixture/evidence".into(),
            initial_changes: InitialChanges {
                staged: true,
                unstaged: true,
                untracked: 1,
            },
            hash_algorithm: "sha1".into(),
        },
        state: State::Ready,
        preparation_completed_at: Some(1),
    });
    assert_eq!(branch(&task), "feature/greeting");
    let long_branch = format!("feature/{}end-of-branch", "segment-".repeat(8));
    task.record
        .as_mut()
        .expect("record")
        .checkout
        .as_mut()
        .expect("checkout")
        .branch = long_branch.clone();
    let mut app = App::demo();
    app.source.tasks = vec![task];
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    app.screen = crate::tui::Screen::Details;
    for (width, height) in [(80, 24), (40, 15)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                .expect("terminal");
        terminal
            .draw(|frame| crate::tui::view::render(frame, &mut app))
            .expect("wrapped branch");
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        let joined_rows: String = (0..height)
            .map(|y| {
                (3..width - 3)
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol())
                    .collect::<String>()
                    .trim()
                    .to_owned()
            })
            .collect();
        assert!(
            text.contains("Branch:") && (width < 80 || joined_rows.contains(&long_branch)),
            "{width}x{height} must wrap the saved branch: {joined_rows}"
        );
    }
    app.source.tasks[0].status = Status::Blocked;
    app.source.tasks[0]
        .record
        .as_mut()
        .expect("record")
        .checkout
        .as_mut()
        .expect("checkout")
        .state = State::Blocked {
        reason: "The checkout identity changed".into(),
    };
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("terminal");
    terminal
        .draw(|frame| crate::tui::view::render(frame, &mut app))
        .expect("blocked checkout graph");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("The checkout identity changed"),
        "a non-workflow block must retain its reason"
    );
}

#[test]
fn graph_draws_return_edges_and_keeps_the_selected_node_visible() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut graph = Graph::default();
    let mut previous = None;
    for step in [
        Step::Plan,
        Step::Implement,
        Step::Review,
        Step::Assess,
        Step::Implement,
        Step::Implement,
    ] {
        graph.visit(step, "Done", &mut previous);
    }
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).expect("terminal");
    terminal
        .draw(|frame| layout::render(frame, frame.area(), &graph, 1))
        .expect("graph");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("←"),
        "revision must have a visible return edge"
    );
    assert!(
        text.matches("←").count() >= 2,
        "a repeated role must show its self-loop"
    );
    terminal.backend_mut().resize(20, 5);
    terminal.autoresize().expect("resize");
    terminal
        .draw(|frame| layout::render(frame, frame.area(), &graph, 3))
        .expect("narrow graph");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("Assess"),
        "selected node must remain in the viewport"
    );
}

#[test]
fn late_history_keeps_the_selected_step_identity() {
    let mut app = App::demo();
    let mut task = native_task();
    task.record.as_mut().expect("record").execution = Some(execution(
        "implementation",
        Step::Implement,
        ExecutionPhase::Running,
    ));
    app.source.tasks = vec![task];
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    app.graph_node = Some(NodeKey::Role(Step::Implement));
    assert_eq!(app.task_graph().nodes.len(), 1);
    app.executions.insert(
        "task".into(),
        vec![
            execution("plan", Step::Plan, ExecutionPhase::Running),
            execution("implementation", Step::Implement, ExecutionPhase::Running),
        ],
    );
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("terminal");
    terminal
        .draw(|frame| super::super::view::render(frame, &mut app))
        .expect("render");
    assert_eq!(
        app.graph_node,
        Some(NodeKey::Role(Step::Implement)),
        "new history must not move the selected role"
    );
    app.move_graph(KeyCode::Left);
    assert_eq!(app.graph_node, Some(NodeKey::Role(Step::Plan)));
}

#[test]
fn blocked_graph_and_response_dialog_retain_the_saved_reason_and_question() {
    use crate::tui::{Screen, view};
    use crossterm::event::{KeyEvent, KeyModifiers};
    let mut task = task();
    let mut workflow = Workflow::new_simulated(
        planned(),
        Scenario::Clarification,
        "fake-lead".into(),
        "fake-implementation".into(),
    );
    workflow.phase = Phase::Blocked {
        reason: "The greeting needs clarification".into(),
        requested_information: Some("Which greeting should the test expect?".into()),
        continuation: Some(Step::Plan),
        response: None,
        recoverable: true,
    };
    task.status = Status::Blocked;
    let record = task.record.as_mut().expect("record");
    record.status = crate::core::models::TodoStatus::Blocked;
    record.workflow = Some(workflow);
    let mut app = App::demo();
    app.simulation = true;
    app.source.tasks = vec![task];
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    app.spatial.selection = Some(app.source.tasks[0].key().to_owned());
    app.screen = Screen::Details;
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).expect("terminal");
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("blocked graph");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("The greeting needs clarification"));
    app.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("clarification dialog");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(text.contains("Which greeting should the test expect?"));
    assert!(text.contains("Response (required)"));
    if let Some(Phase::Blocked {
        requested_information,
        ..
    }) = app.source.tasks[0]
        .record
        .as_mut()
        .and_then(|record| record.workflow.as_mut())
        .map(|workflow| &mut workflow.phase)
    {
        *requested_information = None;
    }
    app.screen = Screen::Details;
    app.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    terminal
        .draw(|frame| view::render(frame, &mut app))
        .expect("reason fallback dialog");
    let text: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    assert!(
        text.contains("The greeting needs clarification"),
        "missing question must fall back to the saved reason"
    );
}
