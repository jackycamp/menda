//! Project saved tasks and execution records into desktop status.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Result, bail};
use eframe::egui;
use tokio::sync::watch;

use crate::core::task_report::Status as ReportStatus;
use crate::core::{execution, status::TodoStatus};
use crate::ipc::protocol::EventPayload;
use crate::ipc::{Cursor, ResponseBody, Todo, client};
use crate::paths::AppPaths;

use super::map::{Status, World};
use super::run_card;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Activity {
    pub kind: Status,
    pub detail: Option<String>,
    pub run: RunAppearance,
}

/// The execution state that drives the map, separate from the reported task status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunAppearance {
    Unstarted,
    Running,
    Started,
}

impl Activity {
    pub fn saved(task: &Todo) -> Self {
        let mut activity = Self::saved_status(task);
        let phase = task
            .latest_run
            .as_ref()
            .map(|run| &run.phase)
            .or_else(|| task.execution.as_ref().map(|run| &run.phase));
        if phase.is_some() || task.has_started_run {
            activity.run = match phase {
                Some(execution::Phase::Running) => RunAppearance::Running,
                _ if task.has_started_run => RunAppearance::Started,
                _ => RunAppearance::Unstarted,
            };
        }
        if let Some(session) = task.sessions.first().filter(|s| s.active) {
            use execution::Attention;
            activity.kind = match session.attention {
                Attention::Waiting => Status::Waiting,
                Attention::Working => Status::Running,
                Attention::Idle => Status::Idle,
                Attention::Finished => Status::Completed,
                Attention::Failed => Status::Failed,
            };
            activity.run = if session.attention == Attention::Working {
                RunAppearance::Running
            } else {
                RunAppearance::Started
            };
        }
        activity
    }

    fn saved_status(task: &Todo) -> Self {
        if let Some(report) = &task.task_report {
            return match &report.status {
                ReportStatus::Update(message) => Self::new(Status::Updated, Some(message.clone())),
                ReportStatus::Blocked(message) => Self::new(Status::Blocked, Some(message.clone())),
            };
        }
        if matches!(
            task.status,
            TodoStatus::Queued | TodoStatus::Running | TodoStatus::Cancelling
        ) && !task
            .execution
            .as_ref()
            .is_some_and(|run| run.lead.is_none() && run.phase.active())
        {
            return Self::new(Status::Blocked, None);
        }
        match task.status {
            TodoStatus::Todo => Self::new(Status::Idle, None),
            TodoStatus::Queued => Self::new(Status::Queued, None),
            TodoStatus::Running => Self::new(Status::Running, None),
            TodoStatus::Blocked => Self::blocked(task),
            TodoStatus::NeedsReview => Self::new(Status::Waiting, None),
            TodoStatus::Completed => Self::new(Status::Completed, None),
            TodoStatus::Cancelling => Self::new(Status::Cancelling, None),
            TodoStatus::Cancelled => Self::new(Status::Stopped, None),
        }
    }

    fn blocked(task: &Todo) -> Self {
        if let Some(run) = &task.execution
            && run.lead.is_none()
            && !run.cancellation_requested
            && let execution::Phase::Finished {
                success: false,
                stopped: true,
                reason,
                ..
            } = &run.phase
        {
            return Self::new(Status::Failed, Some(reason.clone()));
        }
        Self::new(Status::Blocked, None)
    }

    pub fn new(kind: Status, detail: Option<String>) -> Self {
        Self {
            kind,
            detail,
            run: match kind {
                Status::Idle | Status::Queued => RunAppearance::Unstarted,
                Status::Running => RunAppearance::Running,
                _ => RunAppearance::Started,
            },
        }
    }
}

#[derive(PartialEq, Eq)]
struct SavedState {
    title: String,
    activity: Activity,
    run: run_card::State,
}

struct Statuses {
    by_task: HashMap<String, SavedState>,
    cursor: Cursor,
}

pub(super) struct Feed {
    updates: watch::Receiver<Option<Statuses>>,
    pending_creates: HashMap<String, Cursor>,
}

impl Feed {
    #[cfg(test)]
    pub(super) fn confirmed_for_test() -> Self {
        let (_, updates) = watch::channel(Some(Statuses {
            by_task: HashMap::new(),
            cursor: Cursor {
                database_id: "fixture".into(),
                sequence: 0,
            },
        }));
        Self {
            updates,
            pending_creates: HashMap::new(),
        }
    }

    pub fn start(paths: AppPaths, ctx: egui::Context) -> Result<Self> {
        let (send, updates) = watch::channel(None);
        let runtime = super::runtime()?;
        std::thread::Builder::new()
            .name("menda-map-status".into())
            .spawn(move || runtime.block_on(watch_status(paths, send, ctx)))?;
        Ok(Self {
            updates,
            pending_creates: HashMap::new(),
        })
    }

    pub fn note_task_creation(&mut self, id: String, cursor: Cursor) {
        self.pending_creates.insert(id, cursor);
    }

    pub fn run_state(&self, id: &str) -> Option<run_card::State> {
        self.updates
            .borrow()
            .as_ref()?
            .by_task
            .get(id)
            .map(|state| state.run.clone())
    }

    pub fn rename_source(&self, id: &str) -> Option<(i64, String)> {
        self.updates
            .borrow()
            .as_ref()?
            .by_task
            .get(id)
            .map(|state| (state.run.revision, state.title.clone()))
    }

    pub fn sync(&mut self, world: &mut World) -> bool {
        let refresh =
            self.updates.has_changed().unwrap_or(false) || !self.pending_creates.is_empty();
        if refresh && let Some(statuses) = self.updates.borrow_and_update().as_ref() {
            // The form can receive its create acknowledgement before the feed sees it.
            self.pending_creates.retain(|_, created| {
                created.database_id == statuses.cursor.database_id
                    && created.sequence > statuses.cursor.sequence
            });
            world.sync_tasks(|task| {
                let Some(id) = &task.id else { return true };
                if let Some(status) = statuses.by_task.get(id) {
                    task.title.clone_from(&status.title);
                    task.activity.clone_from(&status.activity);
                    true
                } else {
                    self.pending_creates.contains_key(id)
                }
            });
        }
        self.updates.borrow().is_some()
    }
}

async fn watch_status(paths: AppPaths, send: watch::Sender<Option<Statuses>>, ctx: egui::Context) {
    loop {
        tokio::select! {
            () = send.closed() => break,
            _ = subscribe(&paths, &send, &ctx) => {}
        }
        if send.send_if_modified(|state| state.take().is_some()) {
            ctx.request_repaint();
        }
        tokio::select! {
            () = send.closed() => break,
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

async fn subscribe(
    paths: &AppPaths,
    send: &watch::Sender<Option<Statuses>>,
    ctx: &egui::Context,
) -> Result<()> {
    let mut subscription = client::Subscription::open(paths).await?;
    loop {
        match subscription.next().await? {
            ResponseBody::Snapshot { todos, cursor, .. } => {
                send.send_replace(Some(Statuses {
                    by_task: todos.into_iter().map(project_status).collect(),
                    cursor,
                }));
                ctx.request_repaint();
            }
            ResponseBody::Events { events, cursor, .. } => {
                if send.send_if_modified(|states| {
                    let Some(states) = states else { return false };
                    let mut changed = states.cursor != cursor;
                    states.cursor = cursor;
                    for event in events {
                        match event.payload {
                            EventPayload::Todo(change) => {
                                let (id, status) = project_status(change.todo);
                                if states.by_task.get(&id) != Some(&status) {
                                    states.by_task.insert(id, status);
                                    changed = true;
                                }
                            }
                            EventPayload::Deleted { deleted_todo_id } => {
                                changed |= states.by_task.remove(&deleted_todo_id).is_some();
                            }
                            _ => {}
                        }
                    }
                    changed
                }) {
                    ctx.request_repaint();
                }
            }
            _ => bail!("Unexpected status feed response"),
        }
    }
}

fn project_status(task: Todo) -> (String, SavedState) {
    let activity = Activity::saved(&task);
    let run = run_card::State::saved(&task);
    (
        task.id,
        SavedState {
            title: task.title,
            activity,
            run,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lagging_status_snapshot_keeps_an_acknowledged_new_task() {
        use crate::core::layout::{Placement, Target};
        use crate::ipc::Project;

        let project = Project {
            id: "test-project".into(),
            name: "Test observatory".into(),
            repo_path: "/fixture".into(),
            created_at: 1,
            registration: None,
            subdirectory: String::new(),
        };
        let task: Todo = serde_json::from_value(serde_json::json!({
            "id": "new-task", "project_id": project.id, "title": "Check status",
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 1, "updated_at": 1,
        }))
        .expect("fixture task");
        let placement = Placement {
            target: Target::Project {
                id: project.id.clone(),
            },
            x: 0,
            y: 0,
            revision: 1,
            hex: Some((0, 0)),
        };
        let mut world = World::saved(vec![project.clone()], Vec::new(), &[placement]);
        let cursor = |sequence| Cursor {
            database_id: "test-database".into(),
            sequence,
        };
        let statuses = |sequence| {
            Some(Statuses {
                by_task: HashMap::new(),
                cursor: cursor(sequence),
            })
        };
        let (send, updates) = watch::channel(statuses(1));
        let mut feed = Feed {
            updates,
            pending_creates: HashMap::new(),
        };
        feed.note_task_creation(task.id.clone(), cursor(2));
        world.insert_saved(project, Some(task), (0, 1));
        assert!(feed.sync(&mut world));
        assert_eq!(world.tasks[0].id.as_deref(), Some("new-task"));

        send.send_replace(statuses(3));
        assert!(feed.sync(&mut world));
        assert!(
            world.tasks.is_empty(),
            "a newer snapshot can confirm the task is gone"
        );
        assert!(!world.tiles.contains_key(&(0, 1)));
        assert_eq!(world.reserves.get(&(0, 1)), Some(&0));
    }

    #[test]
    fn a_stored_active_status_does_not_show_activity_without_live_execution() {
        let mut task: Todo = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "running", "revision": 1,
            "created_at": 0, "updated_at": 0,
            "workflow": {"phase": {"state": "running"}}
        }))
        .expect("saved task with retired metadata");
        for status in [
            TodoStatus::Queued,
            TodoStatus::Running,
            TodoStatus::Cancelling,
        ] {
            task.status = status;
            assert_eq!(Activity::saved(&task).kind, Status::Blocked);
        }
    }

    #[test]
    fn a_queued_run_uses_any_prior_start_but_a_first_spawn_failure_stays_unstarted() {
        let mut task: Todo = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 0, "updated_at": 0,
            "latest_run": {
                "id": "run", "phase": {"phase": "launch_intended"},
                "cancellation_requested": false, "provider": "codex", "directory": "/fixture"
            }
        }))
        .expect("saved task with a projected lead run");
        assert_eq!(Activity::saved(&task).run, RunAppearance::Unstarted);

        let queued = task.latest_run.clone();
        let run = task.latest_run.as_mut().expect("fixture lead run");
        run.phase = execution::Phase::Finished {
            success: false,
            stopped: true,
            reason: "spawn failed".into(),
            exit_code: None,
        };
        let failed = Activity::saved(&task);
        assert_eq!(
            failed.kind,
            Status::Idle,
            "the lead run does not set task status"
        );
        assert_eq!(failed.run, RunAppearance::Unstarted);

        task.latest_run = queued;
        task.has_started_run = true;
        assert_eq!(Activity::saved(&task).run, RunAppearance::Started);
    }

    #[test]
    fn a_confirmed_failed_run_is_distinct_from_a_block_or_a_stop() {
        let mut task: Todo = serde_json::from_value(serde_json::json!({
            "id": "test-task", "project_id": "test-project", "title": "Check status",
            "objective": "", "acceptance": "", "status": "blocked", "revision": 1,
            "created_at": 0, "updated_at": 0,
            "execution": {
                "id": "test-run", "workstream_id": "test-task", "launch_token": "test-token",
                "fixture": true, "cancellation_requested": false, "intended_at": 0,
                "spec": {"executable": "/fixture", "arguments": [], "directory": "/fixture",
                    "prompt": "", "timeout_seconds": 1, "output_limit": 1,
                    "artifacts": "/fixture", "permission": "read-only"},
                "phase": {"phase": "finished", "success": false, "stopped": true,
                    "reason": "Verification failed", "exit_code": 1}
            }
        }))
        .expect("fixture task with a stopped failed execution");
        let failed = Activity::saved(&task);
        assert_eq!(failed.kind, Status::Failed);
        assert_eq!(failed.detail.as_deref(), Some("Verification failed"));

        task.execution.as_mut().expect("fixture execution").phase = execution::Phase::Interrupted {
            reason: "Lost connection".into(),
            stopped: false,
        };
        assert_eq!(Activity::saved(&task).kind, Status::Blocked);
        task.status = TodoStatus::Cancelled;
        assert_eq!(Activity::saved(&task).kind, Status::Stopped);
        task.status = TodoStatus::NeedsReview;
        assert_eq!(Activity::saved(&task).kind, Status::Waiting);
    }
}
