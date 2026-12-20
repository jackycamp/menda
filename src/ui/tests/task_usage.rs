use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui::{Context as UiContext, FullOutput};

use super::support::{
    app_with_claude_home, find_text_in, fixture_daemon, fixture_repository, frame, task_menu_rect,
    wait_for,
};
use crate::app_data::AppData;
use crate::core::agent::Provider;
use crate::core::usage::claude::folder_name;
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, Task, client};
use crate::ui::map::Map;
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

    fn ended_claude_session(&self, task: &Task) -> PathBuf {
        let ResponseBody::InteractiveLaunch {
            execution_id,
            session_id,
            ..
        } = self.request(Operation::StartInteractive {
            id: task.id.clone(),
            provider: Provider::Claude,
            parent_execution_id: None,
            owner_pid: std::process::id(),
        })
        else {
            panic!("expected an interactive launch");
        };
        let exited = self.request(Operation::InteractiveExited {
            execution_id,
            exit_code: Some(0),
        });
        assert!(
            matches!(exited, ResponseBody::Mutation { .. }),
            "{exited:?}"
        );
        let session_id = session_id.expect("Claude sessions have an ID from the start");
        self.claude_home()
            .join("projects")
            .join(folder_name(&self.repo))
            .join(format!("{session_id}.jsonl"))
    }

    fn claude_home(&self) -> PathBuf {
        self.directory.path().join("claude")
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

fn append_opus_reply(file: &Path, id: &str, input: u64, write_1h: u64, read: u64, output: u64) {
    let line = serde_json::json!({
        "type": "assistant",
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
            },
        },
    });
    fs::create_dir_all(file.parent().expect("transcript folder")).expect("transcript folder");
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut opened| writeln!(opened, "{line}"))
        .expect("write transcript");
}

fn shows(ctx: &UiContext, output: &FullOutput, texts: &[&str]) -> bool {
    let menu = task_menu_rect(ctx);
    texts
        .iter()
        .all(|text| find_text_in(output, menu, text).is_some())
}

fn wait_until_shown(ctx: &UiContext, app: &mut App, texts: &[&str]) -> FullOutput {
    let deadline = Instant::now() + crate::ui::TEST_DEADLINE;
    loop {
        let output = frame(ctx, app, Vec::new());
        if shows(ctx, &output, texts) {
            return output;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {texts:?}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn overview_shows_the_claude_token_use_and_cost_and_counts_again_when_the_task_opens_again() {
    let fixture = Fixture::new();
    let counted = fixture.task("Counted task", (0, 0));
    let quiet = fixture.task("Quiet task", (1, 0));
    let transcript = fixture.ended_claude_session(&counted);
    append_opus_reply(&transcript, "msg-1", 1186, 99166, 4947601, 23088);
    let ctx = UiContext::default();
    let mut app = fixture.app(&ctx);

    app.map.select(&ctx, Some((0, 0)));
    let order = [
        "Resume agent session",
        "Tokens used",
        "Estimated cost",
        "Instructions",
    ];
    let output = wait_until_shown(&ctx, &mut app, &[&order[..], &["123.4K", "$2.25"]].concat());
    let menu = task_menu_rect(&ctx);
    let heights: Vec<_> = order
        .iter()
        .map(|text| find_text_in(&output, menu, text).map(|at| at.y))
        .collect();
    assert!(heights.is_sorted(), "{order:?} at {heights:?}");

    let first = fs::read_to_string(&transcript).expect("read transcript");
    let rewritten = first.replace("msg-1", "msg-9").replace("1186", "9186");
    fs::write(&transcript, rewritten).expect("rewrite transcript");
    append_opus_reply(&transcript, "msg-2", 0, 0, 0, 1_000);
    app.map.select(&ctx, None);
    frame(&ctx, &mut app, Vec::new());
    app.map.select(&ctx, Some((0, 0)));
    wait_for(&ctx, &mut app, "the second count", |app| {
        app.task_menu.usage_settled(&counted.id)
    });
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(
        shows(&ctx, &output, &["124.4K", "$2.27"]),
        "an open counts the new reply and reads only the lines after the saved offset, so the \
         reply that was rewritten at the same length does not count again"
    );

    app.map.select(&ctx, Some((1, 0)));
    wait_for(&ctx, &mut app, "the quiet task", |app| {
        app.task_menu.usage_settled(&quiet.id)
    });
    let output = frame(&ctx, &mut app, Vec::new());
    assert!(shows(&ctx, &output, &["Instructions"]));
    assert!(!shows(&ctx, &output, &["Tokens used"]));
}
