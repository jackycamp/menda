use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Context as UiContext, Event, FullOutput, Pos2, vec2};

use super::support::{
    MONITORING, OUTPUTS, OVERVIEW, SETTINGS, app_with_claude_home, click_tab, find_text,
    find_text_in, fixture_daemon, fixture_repository, frame, frame_at, task_menu_rect, texts,
    wait_for,
};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::usage::claude::folder_name;
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, Task, client};
use crate::ui::map::Map;
use crate::ui::task_menu::task_menu_id;
use crate::ui::{App, SavedMap, install_icon_font, load, runtime};

struct Fixture {
    directory: tempfile::TempDir,
    repo: PathBuf,
    app_data: AppData,
    runtime: tokio::runtime::Runtime,
    daemon: Option<Mendaemon>,
    project: String,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("private task usage test directory");
        let repo = directory.path().join("Observatory");
        fixture_repository(&repo);
        let repo = repo.canonicalize().expect("canonical fixture checkout");
        let app_data =
            AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
        let daemon = Some(fixture_daemon(app_data.clone()));
        let mut fixture = Self {
            directory,
            repo,
            app_data,
            runtime: runtime().expect("client runtime"),
            daemon,
            project: String::new(),
        };
        let ResponseBody::Project { project, .. } = fixture.request(Operation::RegisterProject {
            repo_path: fixture.repo.to_string_lossy().into_owned(),
            name: None,
            hex: Some((0, 0)),
        }) else {
            panic!("expected a saved project");
        };
        fixture.project = project.id;
        fixture
    }

    fn request(&self, operation: Operation) -> ResponseBody {
        self.runtime
            .block_on(client::request(&self.app_data, operation))
            .expect("fixture daemon response")
    }

    fn task(&self, title: &str, hex: (i32, i32)) -> Task {
        let ResponseBody::Mutation { change, .. } = self.request(Operation::CreateTerritoryTask {
            project_id: self.project.clone(),
            title: title.into(),
            objective: "Count the tokens.".into(),
            hex: Some(hex),
        }) else {
            panic!("expected a saved task");
        };
        change.todo
    }

    fn start(&self, task: &Task, provider: Provider) -> (String, Option<String>) {
        let ResponseBody::InteractiveLaunch {
            execution_id,
            session_id,
            ..
        } = self.request(Operation::StartInteractive {
            id: task.id.clone(),
            provider,
            parent_execution_id: None,
            owner_pid: std::process::id(),
        })
        else {
            panic!("expected an interactive launch");
        };
        (execution_id, session_id)
    }

    fn exit(&self, execution_id: String) {
        let exited = self.request(Operation::InteractiveExited {
            execution_id,
            exit_code: Some(0),
        });
        assert!(
            matches!(exited, ResponseBody::Mutation { .. }),
            "{exited:?}"
        );
    }

    fn ended_claude_session(&self, task: &Task) -> PathBuf {
        let (execution, session) = self.start(task, Provider::Claude);
        self.exit(execution);
        self.transcript(&session.expect("Claude sessions have an ID from the start"))
    }

    fn claude_home(&self) -> PathBuf {
        self.directory.path().join("claude")
    }

    fn transcript(&self, session_id: &str) -> PathBuf {
        self.claude_home()
            .join("projects")
            .join(folder_name(&self.repo))
            .join(format!("{session_id}.jsonl"))
    }

    fn app(&self, ctx: &UiContext) -> App {
        install_icon_font(ctx);
        let saved = SavedMap::new(self.app_data.clone(), ctx).expect("start the status feed");
        let world = self
            .runtime
            .block_on(load(&self.app_data))
            .expect("load saved map");
        app_with_claude_home(Map::from_world(world), saved, &self.claude_home())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.stop();
        }
    }
}

fn opus_reply(id: &str, input: u64, write_1h: u64, read: u64, output: u64) -> String {
    let line = serde_json::json!({
        "type": "assistant",
        "requestId": format!("req-{id}"),
        "message": {
            "id": id,
            "model": "claude-opus-5-5",
            "role": "assistant",
            "usage": {
                "input_tokens": input,
                "cache_creation_input_tokens": write_1h,
                "cache_read_input_tokens": read,
                "output_tokens": output,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 0,
                    "ephemeral_1h_input_tokens": write_1h,
                },
                "inference_geo": "global",
                "speed": "standard",
            },
        },
    });
    format!("{line}\n")
}

fn first_reply() -> String {
    opus_reply("msg-1", 1186, 99166, 4947601, 23088)
}

fn append(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().expect("transcript folder")).expect("transcript folder");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut opened| opened.write_all(text.as_bytes()))
        .expect("write transcript");
}

fn usage_row(ctx: &UiContext, output: &FullOutput, label: &str) -> Option<String> {
    let menu = ctx.memory(|memory| memory.area_rect(task_menu_id()))?;
    let label = find_text_in(output, menu, label)?;
    texts(output)
        .into_iter()
        .filter(|(_, at)| menu.contains(*at) && (at.y - label.y).abs() < 2.0 && at.x > label.x)
        .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))
        .map(|(text, _)| text)
}

fn rows(ctx: &UiContext, output: &FullOutput) -> (Option<String>, Option<String>) {
    (
        usage_row(ctx, output, "Tokens used"),
        usage_row(ctx, output, "Estimated cost"),
    )
}

fn shown(tokens: &str, cost: &str) -> (Option<String>, Option<String>) {
    (Some(tokens.to_owned()), Some(cost.to_owned()))
}

fn wait_for_rows(ctx: &UiContext, app: &mut App, time: f64, tokens: &str, cost: &str) {
    let expected = shown(tokens, cost);
    let deadline = Instant::now() + crate::ui::TEST_DEADLINE;
    loop {
        let rows = rows(ctx, &frame_at(ctx, app, Vec::new(), Some(time)));
        if rows == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected:?}; shown {rows:?}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn select_at(ctx: &UiContext, app: &mut App, time: f64, cell: (i32, i32), id: &str) {
    app.map.select(ctx, Some(cell));
    let deadline = Instant::now() + crate::ui::TEST_DEADLINE;
    loop {
        frame_at(ctx, app, Vec::new(), Some(time));
        if app.saved.feed.run_state(id).is_some() && app.task_menu.usage_settled(id) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the token use of {id}"
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn hover(ctx: &UiContext, app: &mut App, target: Pos2, mut time: f64) -> FullOutput {
    for step in [30.0, 20.0, 10.0, 0.0] {
        time += 0.02;
        let pointer = Event::PointerMoved(target - vec2(step, 0.0));
        frame_at(ctx, app, vec![pointer], Some(time));
    }
    frame_at(ctx, app, Vec::new(), Some(time + 1.0));
    frame_at(ctx, app, Vec::new(), Some(time + 1.1))
}

const RESUME: &str = "Resume agent session";

#[test]
fn overview_shows_the_claude_token_use_and_cost_between_the_session_control_and_the_instructions() {
    let fixture = Fixture::new();
    let counted = fixture.task("Counted task", (0, 0));
    let quiet = fixture.task("Quiet task", (1, 0));
    let codex = fixture.task("Codex task", (0, 1));
    let first = fixture.ended_claude_session(&counted);
    let (codex_execution, _) = fixture.start(&codex, Provider::Codex);
    fixture.exit(codex_execution);
    let prompt =
        serde_json::json!({ "type": "user", "message": { "role": "user", "content": "Go" } });
    append(&first, &format!("{prompt}\n{}", first_reply()));
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    let time = 100.0;
    select_at(&ctx, &mut app, time, (0, 0), &counted.id);

    let output = frame_at(&ctx, &mut app, Vec::new(), Some(time));
    let menu = task_menu_rect(&ctx);
    let control = find_text_in(&output, menu, RESUME).expect("the resume control shows");
    let tokens = find_text_in(&output, menu, "Tokens used").expect("the token use shows");
    let cost = find_text_in(&output, menu, "Estimated cost").expect("the cost shows");
    let header = find_text_in(&output, menu, "Instructions").expect("the instructions show");
    assert!(
        control.y < tokens.y && tokens.y < cost.y && cost.y < header.y,
        "the session control, the token use, the cost, and the instructions show in this \
         order: {control:?}, {tokens:?}, {cost:?}, {header:?}"
    );
    assert_eq!(rows(&ctx, &output), shown("123.4K", "$2.25"));
    let mut block: Vec<_> = texts(&output)
        .into_iter()
        .filter(|(_, at)| menu.contains(*at) && control.y + 2.0 < at.y && at.y < header.y - 2.0)
        .map(|(text, _)| text)
        .collect();
    block.sort();
    assert_eq!(block, ["$2.25", "123.4K", "Estimated cost", "Tokens used"]);

    let (execution, session) = fixture.start(&counted, Provider::Claude);
    let second = fixture.transcript(&session.expect("a second Claude session ID"));
    append(&second, &opus_reply("msg-2", 0, 0, 0, 1_000));
    fixture.exit(execution);
    wait_for_rows(&ctx, &mut app, time, "124.4K", "$2.27");

    let mut later = time + 1.0;
    let value = find_text_in(
        &frame_at(&ctx, &mut app, Vec::new(), Some(later)),
        menu,
        "124.4K",
    )
    .expect("the token count shows");
    let hovered = hover(&ctx, &mut app, value, later);
    let hover = texts(&hovered)
        .into_iter()
        .map(|(text, _)| text)
        .find(|text| text.starts_with("Input: "))
        .expect("hover shows the token counts");
    let lines: Vec<_> = hover.lines().collect();
    assert!(
        lines.contains(&"Input: 1,186") && lines.contains(&"Cache read: 4,947,601"),
        "{hover}"
    );
    later += 1.2;
    frame_at(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(Pos2::new(10.0, 10.0))],
        Some(later),
    );

    append(&first, &opus_reply("msg-3", 0, 0, 0, 2_000_000));
    let output = frame_at(&ctx, &mut app, Vec::new(), Some(later + 6.0));
    assert!(
        app.task_menu.usage_settled(&counted.id),
        "ended sessions start no timed refresh"
    );
    assert_eq!(rows(&ctx, &output), shown("124.4K", "$2.27"));
    for tab in [MONITORING, OUTPUTS, SETTINGS] {
        click_tab(&ctx, &mut app, tab);
        let output = frame(&ctx, &mut app, Vec::new());
        for label in ["Tokens used", "Estimated cost", "124.4K"] {
            assert!(
                find_text(&output, label).is_none(),
                "{tab:?} hides {label:?}"
            );
        }
    }
    click_tab(&ctx, &mut app, OVERVIEW);
    let now = ctx.input(|input| input.time);
    wait_for_rows(&ctx, &mut app, now, "2.1M", "$42.27");

    for (cell, task) in [((1, 0), &quiet), ((0, 1), &codex)] {
        let now = ctx.input(|input| input.time);
        select_at(&ctx, &mut app, now, cell, &task.id);
        let output = frame(&ctx, &mut app, Vec::new());
        assert!(
            find_text(&output, "Instructions").is_some(),
            "{} shows its Overview",
            task.title
        );
        for label in [
            "Tokens used",
            "Estimated cost",
            "Token usage is not available.",
        ] {
            assert!(
                find_text(&output, label).is_none(),
                "{} hides {label:?}",
                task.title
            );
        }
    }
}

#[test]
fn the_token_use_of_an_active_claude_session_refreshes_after_exactly_five_seconds() {
    let fixture = Fixture::new();
    let task = fixture.task("Active task", (0, 0));
    let (_, session) = fixture.start(&task, Provider::Claude);
    let transcript = fixture.transcript(&session.expect("a Claude session ID"));
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    let mut loaded = 100.0;
    select_at(&ctx, &mut app, loaded, (0, 0), &task.id);
    wait_for_rows(&ctx, &mut app, loaded, "0", "$0.00");

    for (reply, (tokens, cost)) in [
        (first_reply(), ("123.4K", "$2.25")),
        (
            opus_reply("msg-2", 1000, 0, 0, 2_000_000),
            ("2.1M", "$42.25"),
        ),
    ] {
        let before = rows(&ctx, &frame_at(&ctx, &mut app, Vec::new(), Some(loaded)));
        append(&transcript, &reply);
        let early = frame_at(&ctx, &mut app, Vec::new(), Some(loaded + 4.9));
        assert!(
            app.task_menu.usage_settled(&task.id),
            "no refresh starts after 4.9 s"
        );
        assert_eq!(rows(&ctx, &early), before);
        frame_at(&ctx, &mut app, Vec::new(), Some(loaded + 5.0));
        assert!(
            !app.task_menu.usage_settled(&task.id),
            "a refresh starts after 5 s"
        );
        loaded += 5.0;
        wait_for_rows(&ctx, &mut app, loaded, tokens, cost);
    }
}

#[test]
fn a_task_switch_during_a_load_shows_the_totals_of_the_new_task() {
    let fixture = Fixture::new();
    let first = fixture.task("First task", (0, 0));
    let second = fixture.task("Second task", (1, 0));
    append(
        &fixture.ended_claude_session(&first),
        &opus_reply("first", 0, 0, 0, 1_000),
    );
    append(
        &fixture.ended_claude_session(&second),
        &opus_reply("second", 0, 0, 0, 2_000_000),
    );
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    wait_for(&ctx, &mut app, "saved task data", |app| {
        app.saved.feed.run_state(&first.id).is_some()
            && app.saved.feed.run_state(&second.id).is_some()
    });

    app.map.select(&ctx, Some((0, 0)));
    frame(&ctx, &mut app, Vec::new());
    let now = ctx.input(|input| input.time);
    select_at(&ctx, &mut app, now, (1, 0), &second.id);
    let output = frame(&ctx, &mut app, Vec::new());
    assert_eq!(rows(&ctx, &output), shown("2.0M", "$40.00"));
}

#[test]
fn a_claude_home_that_cannot_be_read_shows_that_token_usage_is_not_available() {
    let fixture = Fixture::new();
    let task = fixture.task("Unreadable task", (0, 0));
    fixture.ended_claude_session(&task);
    fs::write(fixture.claude_home(), "").expect("a file in place of the Claude home");
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);
    let time = 100.0;
    select_at(&ctx, &mut app, time, (0, 0), &task.id);

    let output = frame_at(&ctx, &mut app, Vec::new(), Some(time));
    let notice = find_text_in(
        &output,
        task_menu_rect(&ctx),
        "Token usage is not available.",
    )
    .expect("the notice shows");
    assert!(find_text(&output, "Tokens used").is_none());
    let projects = fixture.claude_home().join("projects");
    let reason = format!("could not read {}: ", projects.display());
    let hovered = hover(&ctx, &mut app, notice, time + 1.0);
    assert!(
        texts(&hovered)
            .iter()
            .any(|(text, _)| text.starts_with(&reason)),
        "the hover names {reason:?}"
    );
}
