//! Keeps the ui's copy of tasks in sync with daemon events.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Result, bail};
use eframe::egui;
use tokio::sync::watch;

use crate::app_data::AppData;
use crate::core::exec;
use crate::core::geom::{HexCell, Placement, Target};
use crate::core::task::report::Status as ReportStatus;
use crate::core::task::{ManualStatus, TaskStatus};
use crate::ipc::{Change, Cursor, EventPayload, Operation, Project, ResponseBody, Task, client};

use super::map::{Status, World};
use super::task_menu;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Activity {
    pub(super) kind: Status,
    pub(super) detail: Option<String>,
    pub(super) run: RunAppearance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunAppearance {
    Unstarted,
    Running,
    Started,
}

impl Activity {
    pub(super) fn saved(task: &Task) -> Self {
        let mut activity = match task.manual_status {
            Some(status) => Self::new(status.into(), None),
            None => Self::automatic(task),
        };
        if task.has_started_run && activity.run == RunAppearance::Unstarted {
            activity.run = RunAppearance::Started;
        }
        activity
    }

    fn automatic(task: &Task) -> Self {
        let mut activity = Self::saved_status(task);
        let Some(session) = task.sessions.first() else {
            return activity;
        };
        if session.active {
            use exec::Attention;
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
        } else if let Some(previous) = session.interrupted_attention {
            use exec::InterruptedAttention;
            // A blocker from this session also sets waiting. Keep its explicit status.
            let blocked = task.task_report.as_ref().is_some_and(|report| {
                report.run_id == session.id && matches!(report.status, ReportStatus::Blocked(_))
            });
            activity.kind = match previous {
                InterruptedAttention::Working => Status::Interrupted,
                InterruptedAttention::Waiting if blocked => Status::Blocked,
                InterruptedAttention::Waiting => Status::Waiting,
            };
        }
        activity
    }

    fn saved_status(task: &Task) -> Self {
        if let Some(report) = &task.task_report {
            return match &report.status {
                ReportStatus::Update(message) => Self::new(Status::Updated, Some(message.clone())),
                ReportStatus::Blocked(message) => Self::new(Status::Blocked, Some(message.clone())),
            };
        }
        match task.status {
            TaskStatus::Todo => Self::new(Status::Idle, None),
            // No engine advances these retired run states, so they need attention.
            TaskStatus::Queued
            | TaskStatus::Running
            | TaskStatus::Cancelling
            | TaskStatus::Blocked => Self::new(Status::Blocked, None),
            TaskStatus::NeedsReview => Self::new(Status::Waiting, None),
            TaskStatus::Completed => Self::new(Status::Completed, None),
            TaskStatus::Cancelled => Self::new(Status::Stopped, None),
        }
    }

    pub(super) fn new(kind: Status, detail: Option<String>) -> Self {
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

impl From<ManualStatus> for Status {
    fn from(status: ManualStatus) -> Self {
        match status {
            ManualStatus::Idle => Status::Idle,
            ManualStatus::Running => Status::Running,
            ManualStatus::Waiting => Status::Waiting,
            ManualStatus::Blocked => Status::Blocked,
            ManualStatus::Failed => Status::Failed,
            ManualStatus::Completed => Status::Completed,
            ManualStatus::Stopped => Status::Stopped,
        }
    }
}

// The project and hex let the map add a task that it did not load.
#[derive(PartialEq, Eq)]
struct SavedState {
    project: Project,
    task: Task,
    cell: Option<HexCell>,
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

    pub(super) fn start(app_data: AppData, ctx: egui::Context) -> Result<Self> {
        let (send, updates) = watch::channel(None);
        let runtime = super::runtime()?;
        std::thread::Builder::new()
            .name("menda-map-status".into())
            .spawn(move || runtime.block_on(watch_status(app_data, send, ctx)))?;
        Ok(Self {
            updates,
            pending_creates: HashMap::new(),
        })
    }

    pub(super) fn note_task_creation(&mut self, id: String, cursor: Cursor) {
        self.pending_creates.insert(id, cursor);
    }

    pub(super) fn run_state(&self, id: &str) -> Option<task_menu::State> {
        self.updates
            .borrow()
            .as_ref()?
            .by_task
            .get(id)
            .map(|state| task_menu::State::saved(&state.task))
    }

    pub(super) fn rename_source(&self, id: &str) -> Option<(i64, String)> {
        self.updates
            .borrow()
            .as_ref()?
            .by_task
            .get(id)
            .map(|state| (state.task.revision, state.task.title.clone()))
    }

    pub(super) fn sync(&mut self, world: &mut World) -> bool {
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
                    task.title.clone_from(&status.task.title);
                    task.activity = Activity::saved(&status.task);
                    task.linked_from.clone_from(&status.task.linked_from);
                    true
                } else {
                    self.pending_creates.contains_key(id)
                }
            });
            let shown: HashSet<&str> = world
                .tasks
                .iter()
                .filter_map(|task| task.id.as_deref())
                .collect();
            let mut arrivals: Vec<_> = statuses
                .by_task
                .values()
                .filter(|status| !shown.contains(status.task.id.as_str()))
                .filter_map(|status| Some((status, status.cell?)))
                .collect();
            arrivals.sort_by_key(|(status, _)| (status.task.created_at, &status.task.id));
            for (status, cell) in arrivals {
                world.insert_saved(status.project.clone(), Some(status.task.clone()), cell);
            }
        }
        self.updates.borrow().is_some()
    }
}

async fn watch_status(
    app_data: AppData,
    send: watch::Sender<Option<Statuses>>,
    ctx: egui::Context,
) {
    loop {
        tokio::select! {
            () = send.closed() => break,
            _ = subscribe(&app_data, &send, &ctx) => {}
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
    app_data: &AppData,
    send: &watch::Sender<Option<Statuses>>,
    ctx: &egui::Context,
) -> Result<()> {
    let mut subscription = client::Subscription::open(app_data).await?;
    loop {
        match subscription.next().await? {
            ResponseBody::Snapshot {
                placements,
                projects,
                todos,
                cursor,
            } => {
                let cells = task_cells(placements);
                let projects: HashMap<_, _> = projects
                    .into_iter()
                    .map(|project| (project.id.clone(), project))
                    .collect();
                let by_task = todos
                    .into_iter()
                    .filter_map(|task| {
                        let status = SavedState {
                            project: projects.get(&task.project_id)?.clone(),
                            cell: cells.get(&task.id).copied(),
                            task,
                        };
                        Some((status.task.id.clone(), status))
                    })
                    .collect();
                send.send_replace(Some(Statuses { by_task, cursor }));
                ctx.request_repaint();
            }
            ResponseBody::Events { events, cursor, .. } => {
                let unknown = send.borrow().as_ref().is_some_and(|states| {
                    events.iter().any(|event| {
                        matches!(&event.payload, EventPayload::Task(change)
                            if !states.by_task.contains_key(&change.todo.id))
                    })
                });
                // Task events do not carry the hex of a new task.
                let cells = if unknown {
                    let ResponseBody::Placements { placements } =
                        client::request(app_data, Operation::GetLayout).await?
                    else {
                        bail!("Unexpected layout response");
                    };
                    task_cells(placements)
                } else {
                    HashMap::new()
                };
                if send.send_if_modified(|states| {
                    let Some(states) = states else { return false };
                    let mut changed = states.cursor != cursor;
                    states.cursor = cursor;
                    for event in events {
                        match event.payload {
                            EventPayload::Task(change) => {
                                let Change { project, todo } = *change;
                                let cell = cells.get(&todo.id).copied().or_else(|| {
                                    states.by_task.get(&todo.id).and_then(|status| status.cell)
                                });
                                let status = SavedState {
                                    project,
                                    task: todo,
                                    cell,
                                };
                                if states.by_task.get(&status.task.id) != Some(&status) {
                                    states.by_task.insert(status.task.id.clone(), status);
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

fn task_cells(placements: Vec<Placement>) -> HashMap<String, HexCell> {
    placements
        .into_iter()
        .filter_map(|placement| match placement.target {
            Target::Task { id } => Some((id, placement.hex?)),
            Target::Project { .. } => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lagging_status_snapshot_keeps_an_acknowledged_new_task() {
        let project = Project {
            id: "test-project".into(),
            name: "Test observatory".into(),
            repo_path: "/fixture".into(),
            created_at: 1,
            registration: None,
        };
        let task: Task = serde_json::from_value(serde_json::json!({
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
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "running", "revision": 1,
            "created_at": 0, "updated_at": 0,
            "workflow": {"phase": {"state": "running"}}
        }))
        .expect("saved task with retired metadata");
        for status in [
            TaskStatus::Queued,
            TaskStatus::Running,
            TaskStatus::Cancelling,
        ] {
            task.status = status;
            assert_eq!(Activity::saved(&task).kind, Status::Blocked);
        }
    }

    #[test]
    fn a_recorded_process_shows_as_started_without_a_live_session() {
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 0, "updated_at": 0
        }))
        .expect("saved task");
        assert_eq!(Activity::saved(&task).run, RunAppearance::Unstarted);
        task.has_started_run = true;
        let started = Activity::saved(&task);
        assert_eq!(
            started.kind,
            Status::Idle,
            "a recorded process does not set task status"
        );
        assert_eq!(started.run, RunAppearance::Started);
    }

    #[test]
    fn retired_statuses_map_to_attention_and_a_saved_run_is_ignored() {
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": "test-task", "project_id": "test-project", "title": "Check status",
            "objective": "", "acceptance": "", "status": "blocked", "revision": 1,
            "created_at": 0, "updated_at": 0,
            "execution": {
                "id": "test-run", "workstream_id": "test-task", "launch_token": "test-token",
                "fixture": true, "cancellation_requested": false, "intended_at": 0,
                "spec": {"executable": "/fixture", "arguments": [], "directory": "/fixture",
                    "prompt": "", "timeout_seconds": 1, "output_limit": 1,
                    "artifacts": "/fixture", "permission": "read-only"},
                "phase": {"phase": "running"}
            }
        }))
        .expect("task with a saved retired run");
        assert_eq!(Activity::saved(&task).kind, Status::Blocked);
        assert_eq!(Activity::saved(&task).run, RunAppearance::Started);
        task.status = TaskStatus::Running;
        assert_eq!(
            Activity::saved(&task).kind,
            Status::Blocked,
            "a saved running phase does not show live activity"
        );
        task.status = TaskStatus::Cancelled;
        assert_eq!(Activity::saved(&task).kind, Status::Stopped);
        task.status = TaskStatus::NeedsReview;
        assert_eq!(Activity::saved(&task).kind, Status::Waiting);
    }

    #[test]
    fn only_a_blocker_from_the_waiting_session_overrides_its_request_for_input() {
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "todo", "revision": 1,
            "created_at": 0, "updated_at": 0, "has_started_run": true,
            "sessions": [{"id": "run", "kind": "interactive", "provider": "codex",
                "attention": "failed", "active": false, "interrupted_attention": "waiting"}],
            "task_report": {"run_id": "run", "reported_at": 1,
                "status": {"kind": "blocked", "message": "Need a key"}}
        }))
        .expect("an explicit blocker on quit");
        let saved = Activity::saved(&task);
        assert_eq!(saved.kind, Status::Blocked);
        assert_eq!(saved.detail.as_deref(), Some("Need a key"));
        task.sessions[0].id = "next".into();
        assert_eq!(Activity::saved(&task).kind, Status::Waiting);
    }

    #[test]
    fn a_manual_status_replaces_the_session_and_the_report() {
        let mut task: Task = serde_json::from_value(serde_json::json!({
            "id": "task", "project_id": "project", "title": "Saved task",
            "objective": "", "acceptance": "", "status": "cancelled", "revision": 1,
            "created_at": 0, "updated_at": 0, "has_started_run": true,
            "sessions": [{"id": "run", "kind": "interactive", "provider": "codex",
                "attention": "working", "active": true}],
            "task_report": {"run_id": "run", "reported_at": 1,
                "status": {"kind": "blocked", "message": "Need a key"}}
        }))
        .expect("saved task with a live session and a report");
        let automatic = Activity::saved(&task);
        assert_eq!(automatic.kind, Status::Running);
        task.manual_status = Some(ManualStatus::Completed);
        assert_eq!(Activity::saved(&task).kind, Status::Completed);
        task.manual_status = None;
        assert_eq!(Activity::saved(&task), automatic);
    }
}
