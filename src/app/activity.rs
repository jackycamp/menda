//! Project saved workflow and execution records into desktop task states.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Result, bail};
use eframe::egui;
use tokio::sync::watch;

use crate::core::{execution, outcomes::Outcome, status::TodoStatus, workflow};
use crate::ipc::protocol::EventPayload;
use crate::ipc::{Cursor, ResponseBody, Todo, client};
use crate::paths::AppPaths;

use super::map::World;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Idle,
    Queued,
    Running,
    Waiting,
    Blocked,
    Failed,
    Completed,
    Cancelling,
    Stopped,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Waiting => "Waiting on you",
            Self::Blocked => "Blocked",
            Self::Failed => "Failed",
            Self::Completed => "Completed",
            Self::Cancelling => "Cancelling",
            Self::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Activity {
    pub kind: Kind,
    pub detail: Option<String>,
}

impl Activity {
    pub fn saved(task: &Todo) -> Self {
        match task.status {
            TodoStatus::Todo => Self::new(Kind::Idle, None),
            TodoStatus::Queued => Self::new(Kind::Queued, None),
            TodoStatus::Running => Self::new(Kind::Running, None),
            TodoStatus::Blocked => Self::blocked(task),
            TodoStatus::NeedsReview => {
                Self::new(Kind::Waiting, Some("Review and approve the result."))
            }
            TodoStatus::Completed => Self::new(Kind::Completed, None),
            TodoStatus::Cancelling => Self::new(Kind::Cancelling, None),
            TodoStatus::Cancelled => Self::new(Kind::Stopped, None),
        }
    }

    fn blocked(task: &Todo) -> Self {
        let reason = match task.workflow.as_ref().map(|workflow| &workflow.phase) {
            Some(workflow::Phase::Blocked {
                requested_information: Some(question),
                recoverable: true,
                continuation: Some(_),
                response,
                ..
            }) => {
                return Self::new(
                    Kind::Waiting,
                    Some(if response.is_some() {
                        "Answer saved. Resume the task to continue."
                    } else {
                        question
                    }),
                );
            }
            Some(workflow::Phase::Blocked { reason, .. }) => Some(reason.as_str()),
            _ => None,
        };
        if let Some(run) = &task.execution
            && !run.cancellation_requested
            && let execution::Phase::Finished {
                success,
                stopped: true,
                reason: failure,
                ..
            } = &run.phase
        {
            if !success {
                return Self::new(Kind::Failed, Some(failure));
            }
            if let Some(Outcome::SafeProcessFailure { reason }) =
                run.native_result.as_ref().map(|result| &result.outcome)
            {
                return Self::new(Kind::Failed, Some(reason));
            }
        }
        Self::new(Kind::Blocked, reason)
    }

    pub fn demo(kind: Kind) -> Self {
        let detail = match kind {
            Kind::Blocked => Some("A required dependency is unavailable."),
            Kind::Failed => Some("The last verification command failed."),
            Kind::Waiting => Some("Which approach should this task use?"),
            _ => None,
        };
        Self::new(kind, detail)
    }

    fn new(kind: Kind, detail: Option<&str>) -> Self {
        Self {
            kind,
            detail: detail.map(str::to_owned),
        }
    }
}

struct Statuses {
    by_task: HashMap<String, Activity>,
    cursor: Cursor,
}

pub(super) struct Feed {
    updates: watch::Receiver<Option<Statuses>>,
    pending_creates: HashMap<String, Cursor>,
}

impl Feed {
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

    pub fn sync(&mut self, world: &mut World) -> bool {
        if self.updates.has_changed().unwrap_or(false) || !self.pending_creates.is_empty() {
            if let Some(statuses) = self.updates.borrow_and_update().as_ref() {
                // The form can receive its create acknowledgement before the feed sees it.
                self.pending_creates.retain(|_, created| {
                    created.database_id == statuses.cursor.database_id
                        && created.sequence > statuses.cursor.sequence
                });
                world.sync_tasks(|task| {
                    let Some(id) = &task.id else { return true };
                    if let Some(status) = statuses.by_task.get(id) {
                        task.activity.clone_from(status);
                        true
                    } else {
                        self.pending_creates.contains_key(id)
                    }
                });
            }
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

fn project_status(task: Todo) -> (String, Activity) {
    let activity = Activity::saved(&task);
    (task.id, activity)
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
        assert_eq!(
            Activity::saved(&task),
            Activity::new(Kind::Failed, Some("Verification failed"))
        );

        task.execution.as_mut().expect("fixture execution").phase = execution::Phase::Interrupted {
            reason: "Lost connection".into(),
        };
        assert_eq!(Activity::saved(&task).kind, Kind::Blocked);
        task.status = TodoStatus::Cancelled;
        assert_eq!(Activity::saved(&task).kind, Kind::Stopped);
        task.status = TodoStatus::NeedsReview;
        assert_eq!(Activity::saved(&task).kind, Kind::Waiting);
    }
}
