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
    ipc::{Operation, ResponseBody},
    paths::AppPaths,
};

const UPDATE_DAEMON: &str =
    "Restart mendad with the new build. The running daemon has no hex layout support.";

enum Destination {
    Project(String),
    Task(String),
}

pub(super) struct SavedMap {
    live: Live,
    source: TaskCache,
    connected: bool,
    connection_error: Option<String>,
    layout_supported: bool,
    project_placement_supported: bool,
    session_pending: bool,
    save_pending: bool,
    layout_pending: bool,
    center_on: Option<Destination>,
}

impl SavedMap {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            live: Live::start(paths),
            source: TaskCache::default(),
            connected: false,
            connection_error: None,
            layout_supported: true,
            project_placement_supported: false,
            session_pending: false,
            save_pending: false,
            layout_pending: false,
            center_on: None,
        }
    }

    pub fn save(&mut self, draft: Operation) -> Result<(), String> {
        if !self.connected {
            return Err(self.connection_error.clone().unwrap_or_else(|| {
                "Connecting to mendad. Try saving again when connected.".into()
            }));
        }
        if !self.layout_supported {
            return Err(UPDATE_DAEMON.into());
        }
        if matches!(&draft, Operation::RegisterProject { hex: Some(_), .. })
            && !self.project_placement_supported
        {
            return Err("Restart mendad with the new build before placing a project.".into());
        }
        if self.layout_pending {
            return Err("Map layout is loading. Try again in a moment.".into());
        }
        self.live
            .request(draft)
            .map_err(|error| error.to_string())?;
        self.save_pending = true;
        Ok(())
    }

    pub fn task_form(
        &self,
        input: &mut Input,
        scene: &Scene,
        index: Option<usize>,
    ) -> Option<String> {
        let project = index
            .and_then(|i| scene.projects.get(i))
            .and_then(|target| self.source.projects.iter().find(|p| p.id == target.id));
        if let Some(project) = project {
            input.task_form(project.name.clone(), project.id.clone());
            None
        } else {
            Some("Point the crosshair at a territory. t jumps to one, p creates one.".into())
        }
    }

    pub fn confirm_deletion(
        &self,
        input: &mut Input,
        scene: &Scene,
        target: Option<Task>,
    ) -> Result<Task, String> {
        let target =
            target.ok_or_else(|| "Point the crosshair at a task before pressing d.".to_owned())?;
        let tile = scene.tile(target);
        let record = self
            .source
            .tasks
            .iter()
            .find_map(|task| task.record.as_ref().filter(|record| record.id == tile.id))
            .ok_or_else(|| "That task is no longer available.".to_owned())?;
        input.confirm_deletion(tile.title.clone(), record.id.clone(), record.revision);
        Ok(target)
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
                        self.connection_error = Some(message.clone());
                        notice = Some(message);
                    } else {
                        self.connection_error = None;
                        if !self.layout_supported {
                            notice = Some(UPDATE_DAEMON.into());
                        } else if !self.connected && self.source.projects.is_empty() {
                            notice = Some("Press p to create a project territory.".into());
                        }
                    }
                    self.connected = connected;
                }
                Update::Data(ResponseBody::Config {
                    kitty_hex_layout,
                    kitty_project_placement,
                    ..
                }) => {
                    self.layout_supported = kitty_hex_layout;
                    self.project_placement_supported = kitty_project_placement;
                }
                Update::Data(body) => {
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(body @ ResponseBody::Mutation { .. }) => {
                    if let ResponseBody::Mutation { change, .. } = &body {
                        self.center_on = Some(Destination::Task(change.todo.id.clone()));
                        input.repo_hint.clone_from(&change.project.repo_path);
                    }
                    self.save_pending = false;
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(body @ ResponseBody::Project { .. }) => {
                    if let ResponseBody::Project { project, .. } = &body {
                        self.center_on = Some(Destination::Project(project.id.clone()));
                        input.repo_hint.clone_from(&project.repo_path);
                    }
                    self.save_pending = false;
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(body @ ResponseBody::Deleted { .. }) => {
                    self.save_pending = false;
                    input.finish_deletion();
                    changed = true;
                    self.source.apply(body);
                    notice = Some("Task deleted.".into());
                }
                Update::Result(body @ ResponseBody::Placements { .. }) => {
                    self.layout_pending = false;
                    changed = true;
                    self.source.apply(body);
                }
                Update::Result(ResponseBody::Error { message, .. }) => {
                    self.layout_pending = false;
                    if self.center_on.take().is_some() {
                        input.saved();
                        notice = Some(format!("Saved, but could not load its hex: {message}"));
                    } else if std::mem::take(&mut self.save_pending) {
                        changed = true;
                        if !input.finish_deletion() {
                            input.save_failed(message.clone());
                        }
                    }
                    if notice.is_none() {
                        notice = Some(message);
                    }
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
        if changed && self.layout_supported {
            let available: std::collections::HashSet<_> = self
                .source
                .placements
                .iter()
                .filter(|p| p.hex.is_some())
                .map(|p| (p.target.kind(), p.target.id()))
                .collect();
            let missing_layout = self
                .source
                .projects
                .iter()
                .any(|p| !available.contains(&("project", p.id.as_str())))
                || self
                    .source
                    .tasks
                    .iter()
                    .any(|t| !available.contains(&("task", t.key())));
            if missing_layout {
                if !self.layout_pending
                    && !self.save_pending
                    && self.live.request(Operation::GetLayout).is_ok()
                {
                    self.layout_pending = true;
                }
                return notice;
            }
            let scene = Scene::saved(&self.source);
            if *display.scene != scene || self.center_on.is_some() {
                *focus = remap_focus(*focus, &display.scene, &scene);
                match self.center_on.take() {
                    Some(Destination::Task(id)) => {
                        input.saved();
                        notice = Some("Task saved. Shift-O starts its main session.".into());
                        if let Some(task) = scene.tasks().find(|&task| scene.tile(task).id == id) {
                            center_task(&mut input.camera, focus, &scene, task);
                        }
                    }
                    Some(Destination::Project(id)) => {
                        input.saved();
                        notice = Some("Project saved. Press n to add a task.".into());
                        if let Some(project) = scene.projects.iter().position(|p| p.id == id) {
                            center_project(&mut input.camera, focus, &scene, project);
                        }
                    }
                    None => {}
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

pub(super) fn next_project(camera: &mut Camera, focus: &mut Focus, scene: &Scene) {
    if !scene.projects.is_empty() {
        let next = focus
            .project()
            .map_or(0, |i| (i + 1) % scene.projects.len());
        center_project(camera, focus, scene, next);
    }
}

fn center_project(camera: &mut Camera, focus: &mut Focus, scene: &Scene, project: usize) {
    [camera.x, camera.y] = super::scene::world(scene.projects[project].anchor);
    *focus = Focus::Project(project);
}

fn center_task(camera: &mut Camera, focus: &mut Focus, scene: &Scene, task: Task) {
    [camera.x, camera.y] = super::scene::world(scene.projects[task.project].cells[task.ordinal]);
    *focus = Focus::Task(task);
}
