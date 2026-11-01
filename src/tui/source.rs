//! A presentation cache. Persistent records are changed only through daemon requests.

use crate::ipc::protocol::EventPayload;
use crate::ipc::{Change, Project, ResponseBody, Todo};
use crate::model::{Draft, Status, Task};

#[derive(Debug, Default)]
pub(super) struct BoardCache {
    pub(super) tasks: Vec<Task>,
    pub(super) projects: Vec<Project>,
}
impl BoardCache {
    pub(super) fn demo() -> Self {
        Self {
            tasks: crate::demo::fixtures(),
            projects: vec![],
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
                        EventPayload::Todo(change) => self.change(*change),
                        EventPayload::Project { project } => self.project(project),
                    }
                }
            }
            ResponseBody::Mutation { change, .. } => self.change(*change),
            ResponseBody::Project { project, .. } => self.project(*project),
            _ => {}
        }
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
