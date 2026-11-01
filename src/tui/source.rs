//! A presentation cache. Persistent records are changed only through daemon requests.

use std::collections::HashSet;

use crate::ipc::protocol::EventPayload;
use crate::ipc::{Change, Project, ResponseBody, Todo};
use crate::model::{Draft, Status, Task};

#[derive(Debug, Default)]
pub(super) struct BoardCache {
    pub(super) tasks: Vec<Task>,
    deleted: HashSet<String>,
    pub(super) projects: Vec<Project>,
}
impl BoardCache {
    pub(super) fn demo() -> Self {
        Self {
            tasks: crate::demo::fixtures(),
            projects: vec![],
            deleted: HashSet::new(),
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
            ResponseBody::Snapshot {
                projects, todos, ..
            } => {
                self.projects = projects;
                self.tasks.clear();
                for todo in todos {
                    self.todo(todo);
                }
            }
            ResponseBody::Events { events, .. } => {
                for event in events {
                    match event.payload {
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
    pub(super) fn remove(&mut self, id: &str) {
        self.deleted.insert(id.into());
        self.tasks
            .retain(|task| task.record.as_ref().is_none_or(|record| record.id != id));
    }

    pub(super) fn delete_demo(&mut self, index: usize) -> Result<(), &'static str> {
        let task = self.tasks.get(index).ok_or("Task no longer exists.")?;
        if task.status != Status::Todo || task.step.is_some() || !task.history.is_empty() {
            return Err("Only unstarted Todos can be deleted.");
        }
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
        if self.deleted.contains(&todo.id) {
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
        let mut cache = BoardCache::default();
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
