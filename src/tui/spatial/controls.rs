//! Local camera and tentative movement; only placing a tile sends a daemon mutation.
use super::super::{App, Screen};
use super::{geometry::Camera, scene::Scene};
use crate::core::layout::{MAX_COORDINATE, Placement, Target};
use crate::core::preview::Preview;
use crate::ipc::{Operation, ResponseBody};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub(in crate::tui) struct Grab {
    pub original: Placement,
    pub preview: Placement,
    project_hops: (i32, i32),
}
#[derive(Debug, Default)]
pub(in crate::tui) struct State {
    pub camera: Camera,
    pub selection: Option<String>,
    pub last_focus: Option<String>,
    pub initialized: bool,
    pub grab: Option<Grab>,
    pub pending_move: Option<Target>,
    pub pending_focus: Option<String>,
    pub previews: HashMap<String, Preview>,
    pub last_poll: Option<Instant>,
    pub history_revision: HashMap<String, i64>,
    territory: Option<std::sync::Arc<super::territory::Territories>>,
}
impl State {
    pub(super) fn scene(&self, source: &super::super::source::TaskCache) -> Scene {
        let mut scene = Scene::new(source);
        if let Some(grab) = &self.grab {
            scene.placement(&grab.preview);
        }
        scene
    }
    pub(super) fn territories(
        &mut self,
        scene: &Scene,
    ) -> std::sync::Arc<super::territory::Territories> {
        if self
            .territory
            .as_ref()
            .is_none_or(|territory| !territory.matches(scene))
        {
            self.territory = Some(std::sync::Arc::new(super::territory::Territories::new(
                scene,
            )));
        }
        self.territory
            .as_ref()
            .expect("derived geometry cache")
            .clone()
    }
    pub fn focus(&mut self, source: &super::super::source::TaskCache, id: &str) {
        self.selection = Some(id.into());
        self.last_focus = Some(id.into());
        self.pending_focus = Some(id.into());
        if let Some(tile) = Scene::new(source).tiles.iter().find(|tile| tile.key == id) {
            self.camera.x = tile.x;
            self.camera.y = tile.y;
            self.pending_focus = None;
        }
    }
    fn preview_is_current(&self, id: &str, finished_at: Option<i64>) -> bool {
        finished_at.is_some()
            && self
                .previews
                .get(id)
                .is_some_and(|p| p.finished_at == finished_at)
    }
    pub fn accept(&mut self, body: &ResponseBody) {
        if let ResponseBody::Preview { preview } = body {
            self.previews
                .insert(preview.execution_id.clone(), preview.clone());
        }
    }
    pub fn reconcile(&mut self, source: &super::super::source::TaskCache) -> Option<&'static str> {
        if let Some(id) = self.pending_focus.clone() {
            self.focus(source, &id);
        }
        if self
            .last_focus
            .as_ref()
            .is_some_and(|id| !source.tasks.iter().any(|task| task.key() == id))
        {
            self.last_focus = None;
        }
        self.previews.retain(|_, preview| {
            source
                .tasks
                .iter()
                .any(|task| task.key() == preview.task_id)
        });
        if let Some(grab) = &self.grab {
            let current = source
                .placements
                .iter()
                .find(|p| p.target == grab.original.target);
            if current.is_none_or(|p| p.revision != grab.original.revision) {
                self.grab = None;
                return Some("The map changed remotely. The tentative move was cancelled.");
            }
        }
        None
    }
}
impl App {
    pub(in crate::tui) fn spatial_key(&mut self, key: KeyEvent) -> bool {
        if !matches!(self.screen, Screen::Map) {
            return false;
        }
        let direction = match key.code {
            KeyCode::Left | KeyCode::Char('h') => (-1, 0),
            KeyCode::Right | KeyCode::Char('l') => (1, 0),
            KeyCode::Up | KeyCode::Char('k') => (0, -1),
            KeyCode::Down | KeyCode::Char('j') => (0, 1),
            _ => (0, 0),
        };
        if direction != (0, 0) {
            self.spatial.initialized = true;
            if let Some(grab) = &mut self.spatial.grab {
                if matches!(grab.original.target, Target::Project { .. }) {
                    let next = (
                        grab.project_hops.0.saturating_add(direction.0),
                        grab.project_hops.1.saturating_add(if direction.0 == 0 {
                            direction.1
                        } else {
                            0
                        }),
                    );
                    let delta = super::hex::Cell {
                        q: next.0,
                        r: next.1,
                    }
                    .center();
                    let x = (f64::from(grab.original.x) + delta.0.round())
                        .clamp(f64::from(-MAX_COORDINATE), f64::from(MAX_COORDINATE))
                        as i32;
                    let y = (f64::from(grab.original.y) + delta.1.round())
                        .clamp(f64::from(-MAX_COORDINATE), f64::from(MAX_COORDINATE))
                        as i32;
                    if (x, y) != (grab.preview.x, grab.preview.y) {
                        grab.project_hops = next;
                        grab.preview.x = x;
                        grab.preview.y = y;
                    }
                } else {
                    grab.preview.x =
                        (grab.preview.x + direction.0 * 5).clamp(-MAX_COORDINATE, MAX_COORDINATE);
                    grab.preview.y =
                        (grab.preview.y + direction.1 * 5).clamp(-MAX_COORDINATE, MAX_COORDINATE);
                }
            } else {
                self.spatial.camera.pan(direction.0, direction.1);
                let scene = self.spatial.scene(&self.source);
                self.spatial.selection = scene
                    .nearest_task(self.spatial.camera.x, self.spatial.camera.y)
                    .filter(|t| {
                        (t.x - self.spatial.camera.x).abs() <= t.width / 2.0 + 6.0
                            && (t.y - self.spatial.camera.y).abs() <= t.height / 2.0 + 6.0
                    })
                    .map(|t| t.key.clone());
                if self.spatial.selection.is_some() {
                    self.spatial.last_focus = self.spatial.selection.clone();
                }
            }
            return true;
        }
        match key.code {
            KeyCode::Char('+' | '=') if self.spatial.grab.is_none() => {
                self.spatial.initialized = true;
                self.spatial.camera.zoom(1)
            }
            KeyCode::Char('-' | '_') if self.spatial.grab.is_none() => {
                self.spatial.initialized = true;
                self.spatial.camera.zoom(-1)
            }
            KeyCode::Esc if self.spatial.grab.is_some() => {
                self.spatial.grab = None;
                self.notice = "Map move cancelled.".into();
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let count = self.source.tasks.len();
                if count > 0 {
                    let old = self.selected().unwrap_or(0);
                    let reverse =
                        key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                    let next = if reverse {
                        (old + count - 1) % count
                    } else {
                        (old + 1) % count
                    };
                    self.spatial
                        .focus(&self.source, self.source.tasks[next].key());
                    self.spatial.camera.zoom = self.spatial.camera.zoom.max(8);
                }
            }
            KeyCode::Home => {
                if let Some(id) = self
                    .spatial
                    .selection
                    .clone()
                    .or_else(|| self.spatial.last_focus.clone())
                {
                    self.spatial.focus(&self.source, &id);
                    self.spatial.camera.zoom = self.spatial.camera.zoom.max(8);
                }
            }
            KeyCode::Char('g') => {
                if self.spatial.pending_move.is_some() {
                    self.notice = "Waiting for the saved map move.".into();
                    return true;
                }
                if let Some(grab) = self.spatial.grab.take() {
                    if let Some(live) = &self.live {
                        let target = grab.preview.target.clone();
                        match live.request(Operation::MoveLayout {
                            target: target.clone(),
                            expected_revision: grab.original.revision,
                            x: grab.preview.x,
                            y: grab.preview.y,
                        }) {
                            Ok(()) => {
                                self.spatial.pending_move = Some(target);
                                self.notice = "Saving map position…".into();
                            }
                            Err(error) => {
                                self.spatial.grab = Some(grab);
                                self.notice = error.to_string();
                            }
                        }
                    } else {
                        let mut placement = grab.preview;
                        placement.revision += 1;
                        self.source.apply(ResponseBody::Layout {
                            placement,
                            cursor: crate::ipc::Cursor {
                                database_id: "demo".into(),
                                sequence: 0,
                            },
                        });
                        self.notice = "Demo position changed in memory.".into();
                    }
                } else {
                    let scene = self.spatial.scene(&self.source);
                    let target = if self.spatial.camera.scale() < 0.25 {
                        let territory = self.spatial.territories(&scene);
                        let owners = territory.owners(super::hex::Cell::at(
                            self.spatial.camera.x,
                            self.spatial.camera.y,
                        ));
                        if owners.len() > 1 {
                            self.notice = format!(
                                "Contested cell: {}. Project positions are unchanged.",
                                owners
                                    .iter()
                                    .map(|&i| territory.projects[i].name.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            );
                            None
                        } else if let Some(&owner) = owners.first() {
                            Some(Target::Project {
                                id: territory.projects[owner].id.clone(),
                            })
                        } else {
                            scene
                                .nearest_project(self.spatial.camera.x, self.spatial.camera.y)
                                .map(|p| Target::Project { id: p.id.clone() })
                        }
                    } else {
                        self.spatial
                            .selection
                            .as_ref()
                            .map(|id| Target::Task { id: id.clone() })
                    };
                    if let Some(target) = target {
                        if let Some(original) = self
                            .source
                            .placements
                            .iter()
                            .find(|p| p.target == target)
                            .cloned()
                        {
                            self.spatial.grab = Some(Grab {
                                preview: original.clone(),
                                original,
                                project_hops: (0, 0),
                            });
                            self.notice = "Moving tile: arrows move, g places, Esc cancels.".into();
                        } else {
                            self.notice =
                                "Map position is loading. Try again after connecting.".into();
                        }
                    }
                }
            }
            _ => return false,
        }
        true
    }
    pub(in crate::tui) fn spatial_tick(&mut self) -> bool {
        if self.live.is_none() || !matches!(self.screen, Screen::Map | Screen::Details) {
            return false;
        }
        if self
            .spatial
            .last_poll
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return false;
        }
        self.spatial.last_poll = Some(Instant::now());
        let Some(live) = &self.live else {
            return false;
        };
        if self.source.projects.iter().any(|p| {
            !self
                .source
                .placements
                .iter()
                .any(|v| v.target == Target::Project { id: p.id.clone() })
        }) || self.source.tasks.iter().any(|task| {
            !self.source.placements.iter().any(|v| {
                v.target
                    == Target::Task {
                        id: task.key().into(),
                    }
            })
        }) {
            let _ = live.request(Operation::GetLayout);
        }
        if let Some(index) = self.selected() {
            let task = &self.source.tasks[index];
            if let Some(record) = &task.record {
                if self.spatial.history_revision.get(&record.id) != Some(&record.revision)
                    && live
                        .request(if record.exec.is_some() {
                            Operation::GetExecutions {
                                id: record.id.clone(),
                            }
                        } else {
                            Operation::GetHistory {
                                id: record.id.clone(),
                            }
                        })
                        .is_ok()
                {
                    self.spatial
                        .history_revision
                        .insert(record.id.clone(), record.revision);
                }
                if self.spatial.camera.scale() >= 0.65 {
                    let executions = self
                        .executions
                        .get(&record.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    for execution in executions.iter().rev().take(4) {
                        if self
                            .spatial
                            .preview_is_current(&execution.id, execution.finished_at)
                        {
                            continue;
                        }
                        let _ = live.request(Operation::ReadPreview {
                            id: record.id.clone(),
                            execution_id: execution.id.clone(),
                        });
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_execution_requires_a_final_preview_after_a_running_observation() {
        let mut state = State::default();
        let mut preview = Preview {
            task_id: "task".into(),
            execution_id: "execution".into(),
            session_id: None,
            finished_at: None,
            source: crate::core::preview::Source::Unavailable,
            text: "No complete message".into(),
        };
        state.accept(&ResponseBody::Preview {
            preview: preview.clone(),
        });
        assert!(
            !state.preview_is_current("execution", None),
            "active logs remain observable"
        );
        assert!(
            !state.preview_is_current("execution", Some(12)),
            "completion requires a final fetch"
        );
        preview.finished_at = Some(12);
        state.accept(&ResponseBody::Preview { preview });
        assert!(
            state.preview_is_current("execution", Some(12)),
            "terminal failures are cached too"
        );
        assert!(
            !state.preview_is_current("execution", Some(13)),
            "a different observation is never reused"
        );
    }
}

#[cfg(test)]
mod territory_tests {
    use super::*;
    use crate::tui::source::TaskCache;
    #[test]
    fn claim_cache_changes_only_with_geometry_inputs_not_camera_or_status() {
        let mut source = TaskCache::demo();
        let mut state = State::default();
        let first = state.territories(&Scene::new(&source));
        state.camera.pan(1, 1);
        state.camera.zoom(4);
        source.tasks[0].status = crate::model::Status::Running;
        let same = state.territories(&Scene::new(&source));
        assert!(std::sync::Arc::ptr_eq(&first, &same));
        source.placements.push(Placement {
            target: Target::Task {
                id: source.tasks[0].key().into(),
            },
            x: 900,
            y: -800,
            revision: 1,
            hex: None,
        });
        let changed = state.territories(&Scene::new(&source));
        assert!(!std::sync::Arc::ptr_eq(&same, &changed));
        assert_eq!(
            same.projects[0].seed, changed.projects[0].seed,
            "task move does not move the seed"
        );
    }
    #[test]
    fn project_grab_hops_neighbors_reverses_exactly_and_task_grab_stays_fine() {
        let mut app = App::demo();
        let project = Target::Project {
            id: format!("demo:{}", app.source.tasks[0].draft.repo),
        };
        let task = Target::Task {
            id: app.source.tasks[0].key().into(),
        };
        app.source.placements = vec![
            Placement {
                target: project.clone(),
                x: 123,
                y: 456,
                revision: 1,
                hex: None,
            },
            Placement {
                target: task.clone(),
                x: 17,
                y: -23,
                revision: 1,
                hex: None,
            },
        ];
        app.spatial.camera.x = 233.0;
        app.spatial.camera.y = 496.0;
        app.spatial.camera.zoom = 0;
        let original = app.source.placements.clone();
        let statuses: Vec<_> = app.source.tasks.iter().map(|t| t.status).collect();
        let key = |app: &mut App, code| {
            assert!(app.spatial_key(KeyEvent::new(code, KeyModifiers::NONE)));
        };
        key(&mut app, KeyCode::Char('g'));
        assert!(app.spatial.grab.is_some());
        key(&mut app, KeyCode::Right);
        let preview = &app.spatial.grab.as_ref().expect("preview").preview;
        let delta = super::super::hex::Cell { q: 1, r: 0 }.center();
        assert_eq!(
            (preview.x, preview.y),
            (123 + delta.0.round() as i32, 456 + delta.1.round() as i32)
        );
        key(&mut app, KeyCode::Left);
        key(&mut app, KeyCode::Up);
        key(&mut app, KeyCode::Down);
        assert_eq!(
            app.spatial.grab.as_ref().expect("reverse preview").preview,
            original[0]
        );
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.source.placements, original);
        key(&mut app, KeyCode::Char('g'));
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Char('g'));
        let moved = app
            .source
            .placements
            .iter()
            .find(|p| p.target == project)
            .expect("placed project");
        assert_eq!(
            (moved.x, moved.y),
            (123 + delta.0.round() as i32, 456 + delta.1.round() as i32)
        );
        assert_eq!(
            app.source
                .tasks
                .iter()
                .map(|t| t.status)
                .collect::<Vec<_>>(),
            statuses
        );
        let id = app.source.tasks[0].key().to_owned();
        app.spatial.focus(&app.source, &id);
        app.spatial.camera.zoom = 8;
        key(&mut app, KeyCode::Char('g'));
        key(&mut app, KeyCode::Right);
        let preview = &app
            .spatial
            .grab
            .as_ref()
            .expect("fine task preview")
            .preview;
        assert_eq!(preview.target, task);
        assert_eq!((preview.x, preview.y), (22, -23));
    }
}
