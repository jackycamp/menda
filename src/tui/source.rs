//! A presentation cache. Persistent records are changed only through daemon requests.

use std::collections::HashSet;

use crate::ipc::protocol::EventPayload;
use crate::ipc::{Change, Project, ResponseBody, Todo};
use crate::model::{Draft, Status, Task};

#[derive(Debug, Default)]
pub(super) struct TaskCache {
    pub(super) placements: Vec<crate::core::layout::Placement>,
    pub(super) tasks: Vec<Task>,
    deleted: HashSet<String>,
    pub(super) projects: Vec<Project>,
}
impl TaskCache {
    pub(super) fn demo() -> Self {
        Self {
            placements: vec![],
            tasks: crate::demo::fixtures(),
            projects: vec![],
            deleted: HashSet::new(),
        }
    }
    pub(super) fn demo_large() -> Self {
        let (tasks, placements) = crate::demo::large::fixtures();
        Self {
            tasks,
            placements,
            ..Self::default()
        }
    }
    pub(super) fn save_demo(
        &mut self,
        draft: Draft,
        editing: Option<usize>,
    ) -> Result<usize, &'static str> {
        draft.validate()?;
        if let Some(index) = editing {
            let task = self.tasks.get_mut(index).ok_or("Task no longer exists.")?;
            if task.status != Status::Todo {
                return Err("Only Todo tasks can be edited.");
            }
            task.draft = draft;
            Ok(index)
        } else {
            self.tasks.push(Task::todo(draft));
            Ok(self.tasks.len() - 1)
        }
    }
    pub(super) fn apply(&mut self, body: ResponseBody) {
        match body {
            ResponseBody::Layout { placement, .. } => self.placement(placement),
            ResponseBody::Placements { placements } => {
                for placement in placements {
                    self.placement(placement);
                }
            }
            ResponseBody::Snapshot {
                projects,
                todos,
                placements,
                ..
            } => {
                self.placements = placements;
                self.projects = projects;
                self.tasks.clear();
                for todo in todos {
                    self.todo(todo);
                }
            }
            ResponseBody::Events { events, .. } => {
                for event in events {
                    match event.payload {
                        EventPayload::Layout { placement } => self.placement(placement),
                        EventPayload::Deleted { deleted_todo_id } => self.remove(&deleted_todo_id),
                        EventPayload::Todo(change) => self.change(*change),
                        EventPayload::Project { project } => self.project(project),
                    }
                }
            }
            ResponseBody::Deleted {
                deleted_todo_id, ..
            } => self.remove(&deleted_todo_id),
            ResponseBody::Mutation { change, .. } => self.change(*change),
            ResponseBody::Project { project, .. } => self.project(*project),
            _ => {}
        }
    }
    fn placement(&mut self, placement: crate::core::layout::Placement) {
        if matches!(&placement.target, crate::core::layout::Target::Task { id } if self.deleted.contains(id))
        {
            return;
        }
        if let Some(old) = self
            .placements
            .iter_mut()
            .find(|p| p.target == placement.target)
        {
            if old.revision <= placement.revision {
                *old = placement;
            }
        } else {
            self.placements.push(placement);
        }
    }
    pub(super) fn remove(&mut self, id: &str) {
        self.placements.retain(
            |p| !matches!(&p.target,crate::core::layout::Target::Task {id: value} if value==id),
        );
        self.deleted.insert(id.into());
        self.tasks
            .retain(|task| task.record.as_ref().is_none_or(|record| record.id != id));
    }

    pub(super) fn delete_demo(&mut self, index: usize) -> Result<(), &'static str> {
        let key = self
            .tasks
            .get(index)
            .ok_or("Task no longer exists.")?
            .key()
            .to_owned();
        self.placements
            .retain(|p| p.target != crate::core::layout::Target::Task { id: key.clone() });
        self.tasks.remove(index);
        Ok(())
    }
    fn change(&mut self, change: Change) {
        self.project(change.project);
        self.todo(change.todo);
    }
    fn project(&mut self, project: Project) {
        if let Some(old) = self.projects.iter_mut().find(|old| old.id == project.id) {
            *old = project;
        } else {
            self.projects.push(project);
        }
    }
    fn todo(&mut self, todo: Todo) {
        if self.deleted.contains(&todo.id)
            || self.tasks.iter().any(|task| {
                task.record
                    .as_ref()
                    .is_some_and(|old| old.id == todo.id && old.revision > todo.revision)
            })
        {
            return;
        }
        let repo = self
            .projects
            .iter()
            .find(|project| project.id == todo.project_id)
            .map(|p| p.repo_path.clone())
            .unwrap_or_else(|| "Unknown repository".into());
        let mut task = Task::todo(Draft {
            repo,
            title: todo.title.clone(),
            objective: todo.objective.clone(),
            acceptance: todo.acceptance.clone(),
        });
        task.status = match todo.status {
            crate::ipc::protocol::TodoStatus::Todo => Status::Todo,
            crate::ipc::protocol::TodoStatus::Queued => Status::Queued,
            crate::ipc::protocol::TodoStatus::Running => Status::Running,
            crate::ipc::protocol::TodoStatus::Blocked => Status::Blocked,
            crate::ipc::protocol::TodoStatus::NeedsReview => Status::NeedsReview,
            crate::ipc::protocol::TodoStatus::Completed => Status::Completed,
            crate::ipc::protocol::TodoStatus::Cancelling => Status::Cancelling,
            crate::ipc::protocol::TodoStatus::Cancelled => Status::Cancelled,
        };
        if let Some(workflow) = &todo.workflow {
            use crate::core::workflow::Phase;
            task.step = match &workflow.phase {
                Phase::Queued { step } | Phase::Running { step, .. } => Some(step.index()),
                Phase::Blocked { continuation, .. } => continuation.map(|step| step.index()),
                Phase::NeedsReview { .. } => Some(4),
                Phase::Completed { .. } => Some(5),
            };
            task.agent = if matches!(workflow.phase, Phase::Running { .. }) {
                "Simulated agent (no process)"
            } else {
                "None active"
            };
            task.activity = match workflow.phase {
                Phase::Queued { .. } => "Queued (simulation)",
                Phase::Running { .. } => "Running (simulation)",
                Phase::Blocked { .. } => "Human attention required",
                Phase::NeedsReview { .. } => "Awaiting simulated approval",
                Phase::Completed { .. } => "Completed (simulation)",
            };
            task.attention = if matches!(
                workflow.phase,
                Phase::Blocked { .. } | Phase::NeedsReview { .. }
            ) {
                "Human attention required"
            } else {
                "None"
            };
            task.elapsed = format!(
                "{}s (simulated)",
                todo.updated_at.saturating_sub(workflow.started_at)
            );
        }
        if todo.managed.is_some() {
            task.agent = "None active";
            task.activity = "Managed workspace reserved; execution unavailable";
            task.attention = "Human attention required";
        }
        if todo.execution.is_some() {
            task.activity = "Fixture subprocess supervision";
            task.agent = if todo.status == crate::ipc::protocol::TodoStatus::Running {
                "Local fixture executable"
            } else {
                "None active"
            };
        }
        if todo.checkout.is_some() {
            task.activity = "Checkout prepared; execution unavailable";
            task.agent = "None active";
            task.attention = "Pre-existing changes retained";
        }
        if todo.exec.is_some() {
            task.agent = if todo.status == crate::core::models::TodoStatus::Running {
                "Codex"
            } else {
                "None active"
            };
            task.activity = match todo.status {
                crate::core::models::TodoStatus::NeedsReview => "Awaiting approval",
                crate::core::models::TodoStatus::Completed => "Approved",
                crate::core::models::TodoStatus::Cancelled => "Cancelled",
                crate::core::models::TodoStatus::Blocked => "Human attention required",
                _ => "Native workflow",
            };
            task.elapsed = format!(
                "{}s",
                todo.updated_at.saturating_sub(
                    todo.workflow
                        .as_ref()
                        .map(|w| w.started_at)
                        .unwrap_or(todo.created_at)
                )
            );
        }
        task.record = Some(todo);
        if let Some(old) = self
            .tasks
            .iter_mut()
            .find(|old| old.record.as_ref().map(|r| &r.id) == task.record.as_ref().map(|r| &r.id))
        {
            *old = task;
        } else {
            self.tasks.push(task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{Cursor, TodoDraft};

    #[test]
    fn late_save_acknowledgements_and_replayed_creates_do_not_restore_deleted_tasks() {
        let draft = TodoDraft {
            repo_path: "/fixture/repo".into(),
            title: "Greeting".into(),
            objective: "Greeting".into(),
            acceptance: String::new(),
            base_branch: None,
        };
        let todo:Todo=serde_json::from_value(serde_json::json!({"id":"task","project_id":"project","title":draft.title,"objective":draft.objective,"acceptance":"","revision":1,"created_at":1,"updated_at":1,"status":"todo"})).expect("fixture task");
        let project:Project=serde_json::from_value(serde_json::json!({"id":"project","name":"repo","repo_path":draft.repo_path,"created_at":1})).expect("fixture project");
        let change = Change { todo, project };
        let cursor = Cursor {
            database_id: "fixture".into(),
            sequence: 2,
        };
        let mut cache = TaskCache::default();
        cache.apply(ResponseBody::Mutation {
            change: Box::new(change.clone()),
            cursor: cursor.clone(),
        });
        assert_eq!(cache.tasks.len(), 1);
        cache.apply(ResponseBody::Deleted {
            deleted_todo_id: "task".into(),
            cursor: cursor.clone(),
        });
        cache.apply(ResponseBody::Mutation {
            change: Box::new(change),
            cursor,
        });
        assert!(cache.tasks.is_empty());
        assert_eq!(cache.projects.len(), 1);
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::*;
    use crate::ipc::Cursor;
    #[test]
    fn delayed_mutation_acknowledgement_cannot_overwrite_a_newer_task_revision() {
        let project:Project=serde_json::from_value(serde_json::json!({"id":"project","name":"repo","repo_path":"/fixture/repo","created_at":1})).expect("project");
        let original:Todo=serde_json::from_value(serde_json::json!({"id":"task","project_id":"project","title":"Original","objective":"Greeting","acceptance":"","revision":1,"created_at":1,"updated_at":1,"status":"todo"})).expect("task");
        let mut latest = original.clone();
        latest.revision = 3;
        latest.title = "Latest".into();
        let cursor = Cursor {
            database_id: "fixture".into(),
            sequence: 3,
        };
        let mut cache = TaskCache::default();
        cache.apply(ResponseBody::Mutation {
            change: Box::new(Change {
                project: project.clone(),
                todo: latest,
            }),
            cursor: cursor.clone(),
        });
        cache.apply(ResponseBody::Mutation {
            change: Box::new(Change {
                project,
                todo: original,
            }),
            cursor,
        });
        assert_eq!(cache.tasks[0].draft.title, "Latest");
        assert_eq!(cache.tasks[0].record.as_ref().expect("record").revision, 3);
    }
}
