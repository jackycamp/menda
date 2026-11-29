//! Project saved workflow and execution records into desktop task states.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use eframe::egui;
use tokio::io::BufReader;
use tokio::net::UnixStream;
use tokio::sync::watch;

use crate::core::{execution, outcomes::Outcome, status::TodoStatus, workflow};
use crate::ipc::protocol::{EventPayload, MAX_RESPONSE};
use crate::ipc::{Operation, Request, Response, ResponseBody, Todo, VERSION, client, read_frame};
use crate::paths::AppPaths;

use super::world::World;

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

type Statuses = HashMap<String, Activity>;

pub(super) struct Feed {
    updates: watch::Receiver<Option<Statuses>>,
    task_count: usize,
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
            task_count: 0,
        })
    }

    pub fn sync(&mut self, world: &mut World) -> bool {
        if self.updates.has_changed().unwrap_or(false) || self.task_count != world.tasks.len() {
            self.task_count = world.tasks.len();
            if let Some(states) = self.updates.borrow_and_update().as_ref() {
                for task in &mut world.tasks {
                    if let Some(status) = task.id.as_ref().and_then(|id| states.get(id)) {
                        task.activity.clone_from(status);
                    }
                }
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
    // Opening a saved map can start mendad. An idle subscription never restarts it.
    let mut stream = UnixStream::connect(paths.socket()).await?;
    let request = Request {
        version: VERSION,
        request_id: uuid::Uuid::new_v4().to_string(),
        operation: Operation::Subscribe { after: None },
    };
    client::send(&mut stream, &request).await?;
    let mut reader = BufReader::new(stream);
    loop {
        let frame = read_frame(&mut reader, MAX_RESPONSE)
            .await?
            .context("Daemon closed status feed")?;
        let reply: Response = serde_json::from_slice(&frame)?;
        ensure!(
            reply.version == VERSION && reply.request_id == request.request_id,
            "Status feed protocol mismatch"
        );
        match reply.body {
            ResponseBody::Snapshot { todos, .. } => {
                let states = todos.into_iter().map(project_status).collect();
                send.send_replace(Some(states));
                ctx.request_repaint();
            }
            ResponseBody::Events { events, .. } => {
                if send.send_if_modified(|states| {
                    let Some(states) = states else { return false };
                    let mut changed = false;
                    for event in events {
                        match event.payload {
                            EventPayload::Todo(change) => {
                                let (id, status) = project_status(change.todo);
                                if states.get(&id) != Some(&status) {
                                    states.insert(id, status);
                                    changed = true;
                                }
                            }
                            EventPayload::Deleted { deleted_todo_id } => {
                                changed |= states.remove(&deleted_todo_id).is_some();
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
