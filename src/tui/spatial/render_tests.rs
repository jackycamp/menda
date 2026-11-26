use super::*;
use crate::core::{
    models::{Attempt, AttemptResult},
    settings::{Planned, Role, WorkspaceMode},
    workflow::{Scenario, Workflow},
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
fn app() -> App {
    let mut app = App::demo();
    app.source.tasks.truncate(1);
    let task = &mut app.source.tasks[0];
    task.draft.title = "Recorded task".into();
    let mut record:crate::ipc::Todo=serde_json::from_value(serde_json::json!({"id":"task","project_id":"project","title":"Recorded task","objective":"truthful recorded visits","acceptance":"","status":"blocked","revision":3,"created_at":1,"updated_at":1})).expect("saved task");
    let config = crate::config::Config::defaults(std::path::Path::new("/unused"));
    let role = Role {
        provider: config.default_agent,
        agent: config.agent(config.default_agent),
    };
    record.workflow = Some(Workflow::new_simulated(
        Planned {
            workspace_mode: WorkspaceMode::Existing,
            worktree_directory: "/unused".into(),
            base_branch_choice: "current".into(),
            base_branch: "main".into(),
            base_branch_issue: None,
            implementation: role.clone(),
            review: role.clone(),
            lead: role,
            max_concurrent_agents: 1,
            max_review_iterations: 2,
            max_process_retries: 1,
            step_timeout_seconds: 10,
            resume_sessions: false,
            unattended_default: false,
            unattended_opt_in: false,
        },
        Scenario::Happy,
        "recorded-lead".into(),
        "recorded-worker".into(),
    ));
    task.record = Some(record);
    app.source.projects = vec![
        crate::ipc::Project {
            id: "project".into(),
            name: "First repo".into(),
            repo_path: "/first".into(),
            created_at: 1,
            registration: None,
        },
        crate::ipc::Project {
            id: "other".into(),
            name: "Second repo".into(),
            repo_path: "/second".into(),
            created_at: 1,
            registration: None,
        },
    ];
    app.source.placements = vec![
        Placement {
            target: Target::Project {
                id: "project".into(),
            },
            x: 0,
            y: 0,
            revision: 1,
        },
        Placement {
            target: Target::Project { id: "other".into() },
            x: 520,
            y: 320,
            revision: 1,
        },
        Placement {
            target: Target::Task { id: "task".into() },
            x: 0,
            y: 0,
            revision: 1,
        },
    ];
    app.histories.insert(
        "task".into(),
        [Step::Plan, Step::Implement, Step::Review, Step::Implement]
            .into_iter()
            .enumerate()
            .map(|(i, step)| Attempt {
                id: i.to_string(),
                step,
                pass: 1,
                attempt_number: 1,
                session_id: format!("recorded-{i}"),
                started_at: 1,
                finished_at: Some(2),
                result: Some(AttemptResult::Interrupted),
                artifact_path: None,
            })
            .collect(),
    );
    app.spatial.selection = Some("task".into());
    app.spatial.initialized = true;
    app.spatial.camera.x = 12.0;
    app.spatial.camera.y = 8.0;
    app
}
fn frame(app: &mut App, w: u16, h: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    terminal
        .draw(|f| render(f, Rect::new(0, 0, w, h), app))
        .expect("map frame");
    terminal.backend().buffer().clone()
}
fn labelled_box(buffer: &Buffer, label: &str) -> (u16, u16, u16, u16) {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width.saturating_sub(2) {
            if buffer[(x, y)].symbol() != "┌" {
                continue;
            }
            let text: String = (x + 2..buffer.area.width)
                .map(|column| buffer[(column, y)].symbol())
                .collect();
            if !text.starts_with(label) {
                continue;
            }
            let right = (x + 1..buffer.area.width)
                .find(|&column| buffer[(column, y)].symbol() == "┐")
                .expect("labelled box right corner");
            let bottom = (y + 1..buffer.area.height)
                .find(|&row| {
                    buffer[(x, row)].symbol() == "└" && buffer[(right, row)].symbol() == "┘"
                })
                .expect("labelled box bottom corners");
            return (x, y, right, bottom);
        }
    }
    panic!("no visible box labelled {label}");
}
struct Geometry {
    width: u16,
    height: u16,
    nodes: Vec<(u16, u16)>,
}
#[test]
fn recorded_graph_grows_in_place_through_adjacent_zoom_and_reverse_after_resize() {
    for (w, h) in [(180, 90), (140, 72)] {
        let mut app = app();
        let graph = scene::task_graph(&app, &app.source.tasks[0]);
        assert_eq!(graph.edges, vec![(0, 1), (1, 2), (2, 1)]);
        let mut previous: Option<Geometry> = None;
        let mut frames = Vec::new();
        for zoom in 18..=24 {
            app.spatial.camera.zoom = zoom;
            let buffer = frame(&mut app, w, h);
            let (left, up, right, down) = labelled_box(&buffer, "Recorded task");
            let expected_x = f64::from(w / 2) - 12.0 * app.spatial.camera.scale();
            assert!(
                ((f64::from(left + right) + 1.0) / 2.0 - expected_x).abs() <= 1.0,
                "off-center world anchor moved"
            );
            let nodes: Vec<_> = ["Plan", "Implement", "Review"]
                .into_iter()
                .map(|label| {
                    let (x, y, _, _) = labelled_box(&buffer, label);
                    (x, y)
                })
                .collect();
            assert_eq!(nodes.len(), 3, "actual recorded roles visible");
            for &position in &nodes {
                assert_eq!(
                    buffer[position].modifier,
                    ratatui::style::Modifier::empty(),
                    "active node must not inherit island dimming"
                );
            }
            assert_eq!(
                buffer[(left, up)].modifier,
                ratatui::style::Modifier::BOLD,
                "selected tile has exact emphasis"
            );
            if let Some(old) = previous {
                assert!(right - left >= old.width && down - up >= old.height);
                for (new, old) in nodes.iter().zip(old.nodes) {
                    assert!((i32::from(new.0) - i32::from(old.0)).abs() <= 5);
                    assert!((i32::from(new.1) - i32::from(old.1)).abs() <= 2);
                }
            }
            previous = Some(Geometry {
                width: right - left,
                height: down - up,
                nodes,
            });
            assert_eq!(app.spatial.selection.as_deref(), Some("task"));
            assert_eq!((app.spatial.camera.x, app.spatial.camera.y), (12.0, 8.0));
            assert!(
                (up + 1..down).any(|y| (left + 1..right).any(|x| {
                    buffer[(x, y)].symbol() == "┘"
                        && buffer[(x, y)]
                            .modifier
                            .contains(ratatui::style::Modifier::DIM)
                })),
                "recorded feedback route has a corner"
            );
            let mini = minimap_area(Rect::new(0, 0, w, h));
            assert!(
                buffer.content.iter().enumerate().any(|(i, c)| {
                    let x = (i % usize::from(w)) as u16;
                    let y = (i / usize::from(w)) as u16;
                    mini.contains(ratatui::layout::Position::new(x, y)) && c.symbol() == "#"
                }),
                "bottom-left minimap contains repos"
            );
            frames.push(buffer);
        }
        for (zoom, expected) in (18..=24).rev().zip(frames.iter().rev()) {
            app.spatial.camera.zoom = zoom;
            assert_eq!(
                &frame(&mut app, w, h),
                expected,
                "reverse zoom restores rendered cells"
            );
        }
    }
}
#[test]
fn wrapped_unicode_preserves_whole_graphemes() {
    assert_eq!(
        wrap_excerpt("e\u{301} 👩‍💻 界", 2, 4),
        vec!["e\u{301}", "👩‍💻", "界"]
    );
    assert_eq!(wrap_excerpt("👩‍💻abc", 3, 1), vec!["👩‍💻…"]);
}
#[test]
fn accepted_extreme_placements_render_a_small_viewport() {
    let mut app = app();
    app.source.placements[0].x = 1_000_000;
    app.source.placements[0].y = 1_000_000;
    app.source.placements[2].x = 1_000_000;
    app.source.placements[2].y = 1_000_000;
    app.spatial.camera.zoom = 8;
    app.spatial.focus(&app.source, "task");
    assert_eq!(
        (app.spatial.camera.x, app.spatial.camera.y),
        (2_000_000.0, 2_000_000.0)
    );
    app.spatial.camera.pan(1, 1);
    assert_eq!(
        (app.spatial.camera.x, app.spatial.camera.y),
        (2_000_012.0, 2_000_024.0)
    );
    app.spatial.camera.zoom = 40;
    let buffer = frame(&mut app, 80, 24);
    assert_eq!(buffer.content.len(), 80 * 24);
}

#[test]
fn remote_layout_cancels_grab_rejects_old_ack_and_does_not_restore_deleted_tiles() {
    use crate::ipc::{
        Cursor, ResponseBody,
        protocol::{Event, EventPayload},
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut app = app();
    app.spatial.camera.zoom = 8;
    let camera = (
        app.spatial.camera.x,
        app.spatial.camera.y,
        app.spatial.camera.zoom,
    );
    app.spatial_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
    assert!(app.spatial.grab.is_some());
    let old = app.source.placements[2].clone();
    let mut newer = old.clone();
    newer.x += 20;
    newer.revision += 1;
    let cursor = Cursor {
        database_id: "test".into(),
        sequence: 2,
    };
    app.apply(ResponseBody::Events {
        more: false,
        events: vec![Event {
            sequence: 2,
            id: "layout-event".into(),
            workstream_id: None,
            event_type: "MapPositionChanged".into(),
            timestamp: 2,
            payload: EventPayload::Layout {
                placement: newer.clone(),
            },
        }],
        cursor: cursor.clone(),
    });
    assert!(app.spatial.grab.is_none());
    assert!(app.notice.contains("changed remotely"));
    app.apply(ResponseBody::Layout {
        placement: old.clone(),
        cursor: cursor.clone(),
    });
    assert_eq!(
        app.source
            .placements
            .iter()
            .find(|p| p.target == old.target),
        Some(&newer)
    );
    assert_eq!(
        (
            app.spatial.camera.x,
            app.spatial.camera.y,
            app.spatial.camera.zoom
        ),
        camera
    );
    app.apply(ResponseBody::Deleted {
        deleted_todo_id: "task".into(),
        cursor: cursor.clone(),
    });
    app.apply(ResponseBody::Layout {
        placement: newer,
        cursor,
    });
    assert!(app.source.placements.iter().all(|p| p.target != old.target));
    assert!(app.selected().is_none());
}

#[test]
fn map_uses_the_right_edge_without_a_side_pane() {
    let mut app = app();
    app.source.tasks[0].draft.title = "Far edge".into();
    app.source.placements[2].x = 120;
    app.spatial.camera.x = 0.0;
    app.spatial.camera.y = 0.0;
    app.spatial.camera.zoom = 8;
    let buffer = frame(&mut app, 110, 38);
    let (left, _, right, _) = labelled_box(&buffer, "Far edge");
    assert!(
        left < 86 && right > 86,
        "task crosses the former side-pane boundary"
    );
    assert!(
        !(2..35).all(|y| buffer[(86, y)].symbol() == "│"),
        "no permanent right-hand divider"
    );
}
#[test]
fn minimap_clears_covered_content_and_uses_stable_scene_extents() {
    for (w, h) in [(80, 24), (110, 38), (140, 40), (234, 66)] {
        let mut app = app();
        let area = Rect::new(0, 2, w, h - 6);
        let mini = minimap_area(area);
        let scene = Scene::new(&app.source);
        let capture = |app: &App| {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("terminal");
            terminal
                .draw(|f| {
                    for cell in &mut f.buffer_mut().content {
                        cell.set_symbol("X");
                    }
                    minimap_render(f, area, app, &scene);
                })
                .expect("overlay");
            terminal.backend().buffer().clone()
        };
        let before = capture(&app);
        for y in mini.y..mini.bottom() {
            for x in mini.x..mini.right() {
                assert_ne!(
                    before[(x, y)].symbol(),
                    "X",
                    "overlay clears every covered cell"
                );
            }
        }
        assert_eq!(
            before[(mini.right(), mini.y)].symbol(),
            "X",
            "overlay stays within its bounds"
        );
        assert_eq!(before[(0, 0)].symbol(), "X", "fixed chrome is untouched");
        let locate = |buffer: &Buffer, symbol: &str| {
            (mini.y + 1..mini.bottom() - 1)
                .flat_map(|y| (mini.x + 1..mini.right() - 1).map(move |x| (x, y)))
                .filter(|&p| buffer[p].symbol() == symbol)
                .collect::<Vec<_>>()
        };
        let repos = locate(&before, "#");
        let camera = locate(&before, "+");
        app.spatial.camera.x = 1_000_000.0;
        app.spatial.camera.y = 1_000_000.0;
        let after = capture(&app);
        assert_eq!(
            locate(&after, "#"),
            repos,
            "panning does not rescale project locations"
        );
        assert_ne!(locate(&after, "+"), camera, "camera marker follows panning");
        assert!(
            locate(&after, "+")
                .iter()
                .all(|&(x, y)| x == mini.right() - 2 && y == mini.bottom() - 2),
            "off-map camera clamps to the minimap edge"
        );
    }
}

#[test]
fn empty_hex_field_extends_beyond_projects_without_decorative_dots() {
    let mut app = app();
    app.source.tasks.clear();
    app.source.projects.clear();
    app.source.placements.clear();
    app.spatial.selection = None;
    app.spatial.camera.x = 900.0;
    app.spatial.camera.y = -700.0;
    app.spatial.camera.zoom = 0;
    let buffer = frame(&mut app, 110, 38);
    let glyphs: Vec<_> = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(
        glyphs.contains(&"/") && glyphs.contains(&"\\"),
        "empty field continues far from project positions"
    );
    assert!(!glyphs.contains(&"·"), "hex field introduces no dot grid");
    app.spatial.camera.pan(1, 1);
    assert_ne!(
        frame(&mut app, 110, 38),
        buffer,
        "panning moves field through the world transform"
    );
    app.spatial.camera.pan(-1, -1);
    assert_eq!(
        frame(&mut app, 110, 38),
        buffer,
        "reverse pan restores the field"
    );
}

#[test]
fn project_labels_keep_a_blank_cell_inside_rasterized_shoulders() {
    let mut app = app();
    for zoom in [-7, -5, -3, 1, 3] {
        app.spatial.camera.zoom = zoom;
        let buffer = frame(&mut app, 140, 72);
        let label = "First repo";
        let position = (0..72)
            .find_map(|y| {
                let row: String = (0..140).map(|x| buffer[(x, y)].symbol()).collect();
                row.find(label).map(|x| (x as u16, y))
            })
            .expect("full project label visible");
        assert_eq!(
            buffer[(position.0 - 1, position.1)].symbol(),
            " ",
            "left label padding at fractional zoom {zoom}"
        );
        assert_eq!(
            buffer[(position.0 + label.len() as u16, position.1)].symbol(),
            " ",
            "right label padding at fractional zoom {zoom}"
        );
    }
}
