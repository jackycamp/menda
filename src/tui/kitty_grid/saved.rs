//! Connect the Kitty map to the same saved tasks as the terminal fallback.
use std::sync::Arc;

use super::{
    atlas::Camera,
    display::{Display, Viewport},
    focus::{Focus, Task},
    input::Input,
    scene::Scene,
    session_window,
};
use crate::tui::{
    live::{Live, Update},
    source::TaskCache,
};
use crate::{
    ipc::{Operation, ResponseBody, TodoDraft},
    paths::AppPaths,
};

pub(super) struct SavedMap {
    live: Live,
    source: TaskCache,
    connected: bool,
    session_pending: bool,
    save_pending: bool,
    layout_pending: bool,
    center_on: Option<String>,
}

impl SavedMap {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            live: Live::start(paths),
            source: TaskCache::default(),
            connected: false,
            session_pending: false,
            save_pending: false,
            layout_pending: false,
            center_on: None,
        }
    }

    pub fn save(&mut self, draft: TodoDraft) -> String {
        if !self.connected {
            return "Wait for Menda to connect before saving.".into();
        }
        if self.save_pending {
            return "Already saving a task.".into();
        }
        match self.live.request(Operation::CreateTodo { draft }) {
            Ok(()) => {
                self.save_pending = true;
                "Saving task...".into()
            }
            Err(error) => error.to_string(),
        }
    }

    pub fn open(&mut self, scene: &Scene, task: Option<Task>, start: bool) -> Option<String> {
        if !self.connected {
            return Some("Wait for Menda to connect first.".into());
        }
        let Some(task) = task else {
            return Some("No task under the crosshair. Tab selects a saved task.".into());
        };
        if self.session_pending {
            return None;
        }
        match self.live.main_session(scene.tile(task).id.clone(), start) {
            Ok(()) => {
                self.session_pending = true;
                Some(
                    if start {
                        "Preparing read-only main session..."
                    } else {
                        "Opening main session..."
                    }
                    .into(),
                )
            }
            Err(error) => Some(error.to_string()),
        }
    }

    pub fn poll(
        &mut self,
        display: &mut Display,
        input: &mut Input,
        focus: &mut Focus,
        view: Viewport,
    ) -> Option<String> {
        let mut changed = false;
        let mut notice = None;
        while let Ok(update) = self.live.updates.try_recv() {
            match update {
                Update::Connection { connected, message } => {
                    if !connected {
                        notice = Some(message);
                    } else if !self.connected && self.source.tasks.is_empty() {
                        notice = Some("No tasks yet. Press n to create one.".into());
                    }
                    self.connected = connected;
                }
                Update::Data(body) => {
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(body @ ResponseBody::Mutation { .. }) => {
                    if let ResponseBody::Mutation { change, .. } = &body {
                        self.center_on = Some(change.todo.id.clone());
                        input.repo_hint.clone_from(&change.project.repo_path);
                    }
                    self.save_pending = false;
                    changed = true;
                    self.source.apply(body);
                    notice = Some("Task saved. Shift-O starts its main session.".into());
                }
                Update::Result(body @ ResponseBody::Placements { .. }) => {
                    self.layout_pending = false;
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(ResponseBody::Error { message, .. }) => {
                    self.layout_pending = false;
                    self.save_pending = false;
                    notice = Some(message);
                }
                Update::Result(_) => {}
                Update::MainSession(result) => {
                    self.session_pending = false;
                    notice = result
                        .and_then(|session| {
                            session_window::open_saved(&session.id, session.workspace, view.cells())
                                .map_err(|error| format!("Session is saved. {error}"))
                        })
                        .err();
                    if notice.is_none() {
                        notice = Some("Main session opened in Kitty.".into());
                    }
                }
            }
        }
        if changed {
            use crate::core::layout::Target;
            let missing_layout = self.source.projects.iter().any(|project| {
                !self.source.placements.iter().any(|p| {
                    p.target
                        == Target::Project {
                            id: project.id.clone(),
                        }
                })
            }) || self.source.tasks.iter().any(|task| {
                !self
                    .source
                    .placements
                    .iter()
                    .any(|p| matches!(&p.target,Target::Task { id } if id==task.key()))
            });
            if missing_layout {
                if !self.layout_pending && self.live.request(Operation::GetLayout).is_ok() {
                    self.layout_pending = true;
                }
                return notice;
            }
            if input.repo_hint.is_empty()
                && let Some(project) = self.source.projects.first()
            {
                input.repo_hint.clone_from(&project.repo_path);
            }
            let scene = Scene::saved(&self.source);
            if *display.scene != scene {
                let old_empty = display.scene.projects.is_empty();
                *focus = remap_focus(*focus, &display.scene, &scene);
                let center = self
                    .center_on
                    .take()
                    .as_ref()
                    .and_then(|id| scene.tasks().find(|&task| &scene.tile(task).id == id))
                    .or_else(|| {
                        if old_empty {
                            scene.tasks().next()
                        } else {
                            None
                        }
                    });
                if let Some(task) = center {
                    center_task(&mut input.camera, focus, &scene, task);
                }
                display.scene = Arc::new(scene);
            }
        }
        notice
    }
}

fn remap_focus(focus: Focus, old: &Scene, next: &Scene) -> Focus {
    let project = focus.project().and_then(|i| old.projects.get(i));
    let index = project.and_then(|project| next.projects.iter().position(|p| p.id == project.id));
    let Some(index) = index else {
        return Focus::None;
    };
    if let Focus::Task(task) = focus
        && let Some(tile) = project.and_then(|p| p.tasks.get(task.ordinal))
        && let Some(ordinal) = next.projects[index]
            .tasks
            .iter()
            .position(|t| t.id == tile.id)
    {
        return Focus::Task(Task {
            project: index,
            ordinal,
        });
    }
    Focus::Project(index)
}

pub(super) fn next_task(camera: &mut Camera, focus: &mut Focus, scene: &Scene) {
    let mut tasks = scene.tasks();
    let next = match *focus {
        Focus::Task(task) => tasks.find(|&cell| cell == task).and_then(|_| tasks.next()),
        _ => tasks.next(),
    };
    if let Some(task) = next.or_else(|| scene.tasks().next()) {
        center_task(camera, focus, scene, task);
    }
}

fn center_task(camera: &mut Camera, focus: &mut Focus, scene: &Scene, task: Task) {
    let (q, r) = scene.projects[task.project].cells[task.ordinal];
    camera.x = 1.5 * f64::from(q);
    camera.y = f64::from(2 * r + q) * 3.0_f64.sqrt() / 2.0;
    *focus = Focus::Task(task);
}
