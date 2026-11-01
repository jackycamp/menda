//! Explicit in-memory fixtures, never a fallback for production state.

use crate::model::{Draft, Status, Task};

#[derive(Debug)]
pub(crate) struct DemoSource {
    pub(crate) tasks: Vec<Task>,
}

impl DemoSource {
    pub(crate) fn fixtures() -> Self {
        let mut tasks = vec![Task::todo(Draft {
            repo: "/demo/menda".into(),
            title: "Add search".into(),
            objective: "Add a search field for saved tasks.".into(),
            acceptance: "Search matches task titles.".into(),
        })];
        for (status, title, step, activity, attention) in [
            (
                Status::Queued,
                "Cache project summary",
                0,
                "Waiting for capacity",
                "None",
            ),
            (
                Status::Running,
                "Add greeting function",
                1,
                "Editing tests (fixture)",
                "None",
            ),
            (
                Status::Paused,
                "Refactor settings",
                2,
                "Paused at step boundary",
                "Manual resume required",
            ),
            (
                Status::NeedsReview,
                "Add greeting test",
                4,
                "Waiting for approval",
                "Inspect demo review",
            ),
            (
                Status::Blocked,
                "Clarify migration scope",
                0,
                "Waiting for clarification",
                "Which schema version should be supported?",
            ),
            (
                Status::Completed,
                "Add pagination",
                5,
                "Completed (fixture)",
                "None",
            ),
        ] {
            tasks.push(Task {
                draft: Draft {
                    repo: "/demo/menda".into(),
                    title: title.into(),
                    objective: "Add a greeting function and a test.".into(),
                    acceptance: "The greeting returns Hello; a unit test passes.".into(),
                },
                status,
                step: Some(step),
                activity,
                agent: if status == Status::Running {
                    "Codex (fixture; no process)"
                } else {
                    "None active (fixture)"
                },
                elapsed: "2m 14s (fixed)",
                attention,
                history: [
                    "Pass 1 / Plan / fixture plan prepared",
                    "Pass 1 / Implement / fixture implementation",
                    "Pass 1 / Review / fixture review findings",
                    "Pass 1 / Assess / fixture readiness rationale",
                ]
                .into_iter()
                .take(if status == Status::Running {
                    2
                } else {
                    step.min(4)
                })
                .collect(),
            });
        }
        Self { tasks }
    }

    pub(crate) fn save(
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
}
