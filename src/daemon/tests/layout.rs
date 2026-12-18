use super::store::{Store, counts, delete, draft, request};
use crate::core::geom::{HexCell, MapView, SavedLayout, Target, TaskMenuState, WindowState};
use crate::db::layout;
use crate::db::project::projects;
use crate::db::task::todos;
use crate::ipc::{Fault, Operation, Request, ResponseBody, Task};

#[test]
fn new_tasks_get_distinct_hex_positions_without_cartesian_allocation() {
    let directory = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&directory.path().join("db")).expect("store");
    for number in 0..5 {
        store
            .handle(&request(
                &format!("create-{number}"),
                Operation::CreateTodo {
                    draft: draft(directory.path()),
                },
            ))
            .expect("create");
    }
    let placements = layout::list(&store.connection).expect("positions");
    let tasks: Vec<_> = placements
        .iter()
        .filter(|p| matches!(p.target, Target::Task { .. }))
        .collect();
    let unique: std::collections::HashSet<_> =
        tasks.iter().map(|p| p.hex.expect("hex position")).collect();
    assert!(tasks.iter().all(|p| (p.x, p.y) == (0, 0)));
    assert_eq!(tasks.len(), 5);
    assert_eq!(unique.len(), 5);
    let projects: Vec<_> = placements
        .iter()
        .filter(|p| matches!(p.target, Target::Project { .. }))
        .collect();
    assert_eq!(projects.len(), 1);
}

#[test]
fn named_project_comes_before_its_tasks_and_creation_uses_the_project_id() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let repo_path = draft(temp.path()).repo_path;
    let registration = request(
        "register",
        Operation::RegisterProject {
            hex: None,
            name: Some("Night market".into()),
            repo_path: repo_path.clone(),
        },
    );
    let response = store.handle(&registration).expect("save empty project");
    assert_eq!(store.handle(&registration).expect("retry"), response);
    let ResponseBody::Project { project, .. } = response else {
        panic!("registered project");
    };
    assert_eq!(project.name, "Night market");
    assert!(todos(&store.connection).expect("tasks").is_empty());
    let duplicate = request(
        "duplicate",
        Operation::RegisterProject {
            hex: None,
            name: Some("Different name".into()),
            repo_path,
        },
    );
    assert_eq!(
        store
            .handle(&duplicate)
            .expect_err("one territory per repository")
            .code,
        "project_exists"
    );
    let task = |project_id| Operation::CreateTerritoryTask {
        project_id,
        title: "A defined task".into(),
        objective: "Read the file".into(),
        hex: None,
    };
    assert_eq!(
        store
            .handle(&request("missing", task("missing".into())))
            .expect_err("unknown project")
            .code,
        "not_found"
    );
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request("task", task(project.id.clone())))
        .expect("add first task")
    else {
        panic!("task created");
    };
    assert_eq!(change.todo.project_id, project.id);
    assert_eq!(&change.project, project.as_ref());
}

#[test]
fn registration_uses_the_requested_hex_and_rejects_occupied_hexes_atomically() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let first = draft(temp.path()).repo_path;
    let second = draft(&temp.path().join("neighbor")).repo_path;
    let place = |repo_path: String, cell| Operation::RegisterProject {
        repo_path,
        name: None,
        hex: Some(cell),
    };
    let ResponseBody::Project { project, .. } = store
        .handle(&request("first", place(first, (2, -1))))
        .expect("first territory")
    else {
        panic!("project registration");
    };
    let first_id = project.id.clone();
    let original = layout::list(&store.connection).expect("first placement");
    assert_eq!(original[0].hex, Some((2, -1)));
    assert_eq!(
        store
            .handle(&request("occupied", place(second.clone(), (2, -1))))
            .expect_err("occupied hex")
            .code,
        "hex_occupied"
    );
    assert_eq!(
        projects(&store.connection).expect("registered projects"),
        [*project]
    );
    assert_eq!(
        layout::list(&store.connection).expect("unchanged map"),
        original
    );
    assert_eq!(
        store
            .handle(&request("reserved", place(second.clone(), (1, -1))))
            .expect_err("neighbor is reserved")
            .code,
        "hex_reserved"
    );
    let ResponseBody::Project {
        project: second_project,
        ..
    } = store
        .handle(&request("free", place(second, (0, -1))))
        .expect("unreserved hex")
    else {
        panic!("second territory registration");
    };
    let task = |project_id, cell| Operation::CreateTerritoryTask {
        project_id,
        title: "Title only".into(),
        objective: String::new(),
        hex: Some(cell),
    };
    for (id, operation) in [
        ("foreign", task(second_project.id, (2, 0))),
        ("shared", task(first_id.clone(), (1, -1))),
    ] {
        assert_eq!(
            store.handle(&request(id, operation)).expect_err(id).code,
            "hex_not_available"
        );
    }
    assert!(
        todos(&store.connection)
            .expect("no partial writes")
            .is_empty()
    );
    store
        .handle(&request("own", task(first_id, (2, 0))))
        .expect("add title-only task on an owned reserve");
    drop(store);
    let store = Store::open(&path).expect("reopened map");
    let saved = layout::list(&store.connection).expect("saved hexes");
    assert!(saved.contains(&original[0]));
    assert!(saved.iter().any(|placement| placement.hex == Some((0, -1))));
    assert!(saved.iter().any(|placement| placement.hex == Some((2, 0))));
}

fn get_saved(store: &mut Store) -> SavedLayout {
    let ResponseBody::MapView {
        view,
        window,
        task_menu,
    } = store
        .handle(&request("get-view", Operation::GetMapView))
        .expect("read the map view")
    else {
        panic!("expected the map view");
    };
    SavedLayout {
        view,
        window,
        task_menu,
    }
}

fn get_view(store: &mut Store) -> Option<MapView> {
    get_saved(store).view
}

fn save(
    store: &mut Store,
    id: &str,
    view: Option<MapView>,
    window: Option<WindowState>,
) -> Result<ResponseBody, Fault> {
    store.handle(&request(
        id,
        Operation::SaveMapView {
            view,
            window,
            task_menu: None,
        },
    ))
}

fn save_task_menu(
    store: &mut Store,
    id: &str,
    view: Option<MapView>,
    task_menu: TaskMenuState,
) -> Result<ResponseBody, Fault> {
    store.handle(&request(
        id,
        Operation::SaveMapView {
            view,
            window: None,
            task_menu: Some(task_menu),
        },
    ))
}

fn save_view(store: &mut Store, id: &str, view: MapView) -> Result<ResponseBody, Fault> {
    save(store, id, Some(view), None)
}

#[test]
fn the_map_view_overwrites_one_row_and_records_no_event_or_receipt() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    assert_eq!(get_view(&mut store), None);
    let first = MapView {
        center: (12.5, -3.25),
        scale: 75.0,
        cursor: (3, -2),
        cursor_shown: true,
    };
    assert_eq!(
        save_view(&mut store, "first", first).expect("save the first view"),
        ResponseBody::MapView {
            view: Some(first),
            window: None,
            task_menu: None,
        }
    );
    assert_eq!(get_view(&mut store), Some(first));
    let second = MapView {
        center: (-2_000_000.0, 2_000_000.0),
        scale: 3.0,
        cursor: (-1_000_000, 1_000_000),
        cursor_shown: false,
    };
    save_view(&mut store, "second", second).expect("overwrite the view");
    assert_eq!(counts(&store), (0, 0, 0, 0), "no event and no receipt");
    let rows: i64 = store
        .connection
        .query_row("SELECT count(*) FROM map_view", [], |row| row.get(0))
        .expect("count views");
    assert_eq!(rows, 1);
    drop(store);

    let mut store = Store::open(&path).expect("reopen");
    assert_eq!(get_view(&mut store), Some(second));
}

#[test]
fn an_invalid_map_view_is_refused_and_the_saved_view_stays() {
    let temp = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&temp.path().join("db")).expect("store");
    let saved = MapView {
        center: (12.5, -3.25),
        scale: 75.0,
        cursor: (0, 0),
        cursor_shown: false,
    };
    save_view(&mut store, "saved", saved).expect("save a valid view");
    for (id, view) in [
        (
            "infinite-center",
            MapView {
                center: (f32::INFINITY, 0.0),
                ..saved
            },
        ),
        (
            "far-center",
            MapView {
                center: (0.0, -2_000_001.0),
                ..saved
            },
        ),
        (
            "nan-center",
            MapView {
                center: (0.0, f32::NAN),
                ..saved
            },
        ),
        (
            "zero-scale",
            MapView {
                scale: 0.0,
                ..saved
            },
        ),
        (
            "nan-scale",
            MapView {
                scale: f32::NAN,
                ..saved
            },
        ),
        (
            "outside-cursor",
            MapView {
                cursor: (1_000_001, 0),
                ..saved
            },
        ),
    ] {
        assert_eq!(
            save_view(&mut store, id, view).expect_err(id).code,
            "validation"
        );
    }
    assert_eq!(get_view(&mut store), Some(saved));
}

const VIEW: MapView = MapView {
    center: (12.5, -3.25),
    scale: 75.0,
    cursor: (3, -2),
    cursor_shown: true,
};

#[test]
fn a_save_writes_the_view_or_window_that_it_carries_and_keeps_the_other() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    assert_eq!(get_saved(&mut store), SavedLayout::default());
    let window = WindowState {
        size: (1000.0, 700.5),
        position: Some((-1440.0, 25.0)),
        maximized: true,
    };
    assert_eq!(
        save_view(&mut store, "view-only", VIEW).expect("save only the view"),
        ResponseBody::MapView {
            view: Some(VIEW),
            window: None,
            task_menu: None,
        }
    );
    assert_eq!(
        save(&mut store, "window-only", None, Some(window)).expect("save only the window"),
        ResponseBody::MapView {
            view: Some(VIEW),
            window: Some(window),
            task_menu: None,
        }
    );
    assert_eq!(
        get_saved(&mut store),
        SavedLayout {
            view: Some(VIEW),
            window: Some(window),
            task_menu: None
        }
    );
    let zoomed_out = MapView {
        scale: 30.0,
        ..VIEW
    };
    let unplaced = WindowState {
        size: (700.0, 520.0),
        position: None,
        maximized: false,
    };
    assert_eq!(
        save(&mut store, "both", Some(zoomed_out), Some(unplaced))
            .expect("save the view and a window without a position"),
        ResponseBody::MapView {
            view: Some(zoomed_out),
            window: Some(unplaced),
            task_menu: None,
        }
    );
    assert_eq!(counts(&store), (0, 0, 0, 0), "no event and no receipt");
    let rows: i64 = store
        .connection
        .query_row("SELECT count(*) FROM window_state", [], |row| row.get(0))
        .expect("count windows");
    assert_eq!(rows, 1);
    drop(store);

    let mut store = Store::open(&path).expect("reopen");
    assert_eq!(
        get_saved(&mut store),
        SavedLayout {
            view: Some(zoomed_out),
            window: Some(unplaced),
            task_menu: None
        }
    );
}

#[test]
fn an_invalid_window_is_refused_and_neither_the_view_nor_the_window_changes() {
    let temp = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&temp.path().join("db")).expect("store");
    let window = WindowState {
        size: (1280.0, 825.0),
        position: Some((10.0, 30.0)),
        maximized: false,
    };
    save(&mut store, "saved", Some(VIEW), Some(window)).expect("save a valid view and window");
    let zoomed_out = MapView {
        scale: 30.0,
        ..VIEW
    };
    for (id, invalid) in [
        (
            "nan-width",
            WindowState {
                size: (f32::NAN, 825.0),
                ..window
            },
        ),
        (
            "zero-height",
            WindowState {
                size: (1280.0, 0.0),
                ..window
            },
        ),
        (
            "wide",
            WindowState {
                size: (100_001.0, 825.0),
                ..window
            },
        ),
        (
            "infinite-height",
            WindowState {
                size: (1280.0, f32::INFINITY),
                ..window
            },
        ),
        (
            "far-position",
            WindowState {
                position: Some((0.0, -100_001.0)),
                ..window
            },
        ),
        (
            "nan-position",
            WindowState {
                position: Some((f32::NAN, 0.0)),
                ..window
            },
        ),
    ] {
        assert_eq!(
            save(&mut store, id, Some(zoomed_out), Some(invalid))
                .expect_err(id)
                .code,
            "validation"
        );
    }
    assert_eq!(
        get_saved(&mut store),
        SavedLayout {
            view: Some(VIEW),
            window: Some(window),
            task_menu: None
        }
    );
}

const TASK_MENU: TaskMenuState = TaskMenuState {
    position: (-240.5, 32.0),
    size: (726.0, 553.6),
    menu_size: Some((450.0, 342.0)),
    terminal_size: Some((726.0, 553.6)),
};

#[test]
fn a_save_writes_the_task_menu_that_it_carries_and_keeps_the_view_and_window() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let window = WindowState {
        size: (1280.0, 825.0),
        position: Some((10.0, 30.0)),
        maximized: false,
    };
    save(&mut store, "view-and-window", Some(VIEW), Some(window))
        .expect("save the view and the window");
    assert_eq!(
        save_task_menu(&mut store, "task-menu-only", None, TASK_MENU)
            .expect("save only the task menu"),
        ResponseBody::MapView {
            view: Some(VIEW),
            window: Some(window),
            task_menu: Some(TASK_MENU),
        }
    );
    let menu_only = TaskMenuState {
        terminal_size: None,
        ..TASK_MENU
    };
    save_task_menu(&mut store, "menu-only", None, menu_only)
        .expect("overwrite the task menu without a terminal size");
    drop(store);

    let mut store = Store::open(&path).expect("reopen");
    assert_eq!(get_saved(&mut store).task_menu, Some(menu_only));
}

#[test]
fn an_invalid_task_menu_is_refused_and_nothing_changes() {
    let temp = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&temp.path().join("db")).expect("store");
    save_task_menu(&mut store, "saved", Some(VIEW), TASK_MENU)
        .expect("save a valid view and task menu");
    let zoomed_out = MapView {
        scale: 30.0,
        ..VIEW
    };
    for (id, invalid) in [
        (
            "far-position",
            TaskMenuState {
                position: (0.0, 100_001.0),
                ..TASK_MENU
            },
        ),
        (
            "nan-terminal-width",
            TaskMenuState {
                terminal_size: Some((f32::NAN, 553.6)),
                ..TASK_MENU
            },
        ),
    ] {
        assert_eq!(
            save_task_menu(&mut store, id, Some(zoomed_out), invalid)
                .expect_err(id)
                .code,
            "validation"
        );
    }
    assert_eq!(
        get_saved(&mut store),
        SavedLayout {
            view: Some(VIEW),
            window: None,
            task_menu: Some(TASK_MENU)
        }
    );
}

fn territory(store: &mut Store, id: &str, repo_path: String, anchor: HexCell) -> String {
    let ResponseBody::Project { project, .. } = store
        .handle(&request(
            id,
            Operation::RegisterProject {
                repo_path,
                name: None,
                hex: Some(anchor),
            },
        ))
        .expect("register a territory")
    else {
        panic!("project registration");
    };
    project.id
}

fn task_at(store: &mut Store, id: &str, project_id: &str, cell: HexCell) -> Task {
    let ResponseBody::Mutation { change, .. } = store
        .handle(&request(
            id,
            Operation::CreateTerritoryTask {
                project_id: project_id.into(),
                title: id.into(),
                objective: String::new(),
                hex: Some(cell),
            },
        ))
        .expect("place a task")
    else {
        panic!("task creation");
    };
    change.todo
}

fn move_task(id: &str, task: &str, from: HexCell, to: HexCell) -> Request {
    request(
        id,
        Operation::MoveTask {
            id: task.into(),
            from,
            to,
        },
    )
}

fn hex_of(store: &Store, id: &str) -> Option<HexCell> {
    layout::list(&store.connection)
        .expect("saved hexes")
        .into_iter()
        .find(|placement| placement.target == Target::Task { id: id.into() })
        .and_then(|placement| placement.hex)
}

#[test]
fn a_task_moves_only_to_a_free_hex_of_its_own_territory() {
    let temp = tempfile::tempdir().expect("private app");
    let mut store = Store::open(&temp.path().join("db")).expect("store");
    let own = territory(&mut store, "own", draft(temp.path()).repo_path, (0, 0));
    let other = territory(
        &mut store,
        "other",
        draft(&temp.path().join("neighbor")).repo_path,
        (2, -1),
    );
    let task = task_at(&mut store, "task", &own, (-1, 0));
    let beside = task_at(&mut store, "beside", &own, (0, 1));
    task_at(&mut store, "foreign", &other, (3, -1));
    let removed = task_at(&mut store, "removed", &own, (-1, -1));
    store
        .handle(&delete(&removed))
        .expect("delete a stopped task");

    let mut at = (-1, 0);
    for (step, to) in [(-1, 1), (0, 0), (-1, 0)].into_iter().enumerate() {
        let id = format!("move-{step}");
        let ResponseBody::Moved { placement, .. } = store
            .handle(&move_task(&id, &task.id, at, to))
            .expect("move to a free hex of the territory")
        else {
            panic!("moved reply");
        };
        assert_eq!(placement.hex, Some(to));
        assert_eq!(hex_of(&store, &task.id), Some(to));
        at = to;
        if at == (0, 0) {
            let taken = move_task("taken-anchor", &beside.id, (0, 1), (0, 0));
            let refused = store.handle(&taken).expect_err("a task holds the anchor");
            assert_eq!(refused.code, "hex_not_available");
        }
    }
    let anchor = layout::list(&store.connection)
        .expect("saved hexes")
        .into_iter()
        .find(|placement| placement.target == Target::Project { id: own.clone() })
        .and_then(|placement| placement.hex);
    assert_eq!(anchor, Some((0, 0)), "the anchor stays");

    let before = (
        layout::list(&store.connection).expect("saved hexes"),
        counts(&store),
    );
    let shown = task.id.as_str();
    for (id, moved, from, to, code) in [
        ("shared", shown, at, (1, -1), "hex_not_available"),
        ("shared-below", shown, at, (1, 0), "hex_not_available"),
        ("foreign-reserve", shown, at, (2, -2), "hex_not_available"),
        ("foreign-anchor", shown, at, (2, -1), "hex_not_available"),
        ("foreign-task", shown, at, (3, -1), "hex_not_available"),
        ("occupied", shown, at, (0, 1), "hex_not_available"),
        (
            "beside-only-itself",
            shown,
            at,
            (-2, 0),
            "hex_not_available",
        ),
        ("outside", shown, at, (1_000_001, 0), "hex_not_available"),
        ("stale", shown, (-1, 1), (0, -1), "stale_revision"),
        ("unknown", "unknown", at, (0, -1), "not_found"),
        (
            "deleted",
            removed.id.as_str(),
            (-1, -1),
            (0, -1),
            "not_found",
        ),
        ("same", shown, at, at, "validation"),
    ] {
        let refused = store.handle(&move_task(id, moved, from, to)).expect_err(id);
        assert_eq!(refused.code, code, "{id}");
    }
    assert_eq!(
        (
            layout::list(&store.connection).expect("saved hexes"),
            counts(&store)
        ),
        before,
        "a refused move changes nothing"
    );
    store
        .handle(&move_task("free", &task.id, at, (0, -1)))
        .expect("the stale, unknown and deleted moves used a free hex");
}

#[test]
fn a_moved_task_keeps_its_links_revision_and_hex_after_reopen() {
    let temp = tempfile::tempdir().expect("private app");
    let path = temp.path().join("db");
    let mut store = Store::open(&path).expect("store");
    let project = territory(&mut store, "own", draft(temp.path()).repo_path, (0, 0));
    let task = task_at(&mut store, "task", &project, (1, 0));
    let source = task_at(&mut store, "source", &project, (0, 1));
    let linked = task_at(&mut store, "linked", &project, (1, -1));
    store
        .connection
        .execute(
            "INSERT INTO task_links(from_task_id,to_task_id) VALUES(?1,?2),(?3,?1)",
            [&task.id, &linked.id, &source.id],
        )
        .expect("links from and to the task");
    let links = |store: &Store| -> Vec<(String, String)> {
        store
            .connection
            .prepare("SELECT from_task_id,to_task_id FROM task_links ORDER BY rowid")
            .expect("links")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query links")
            .collect::<Result<_, _>>()
            .expect("link rows")
    };
    let saved_links = links(&store);
    let (_, _, events, _) = counts(&store);

    let command = move_task("move", &task.id, (1, 0), (-1, 1));
    let moved = store.handle(&command).expect("move the task");
    let ResponseBody::Moved { placement, .. } = &moved else {
        panic!("moved reply");
    };
    assert_eq!(
        placement.target,
        Target::Task {
            id: task.id.clone()
        }
    );
    assert_eq!((placement.hex, placement.revision), (Some((-1, 1)), 2));
    assert_eq!(links(&store), saved_links);
    let linked_from = |store: &mut Store, id: &str| {
        let ResponseBody::Task { todo } = store
            .handle(&request("read", Operation::GetTodo { id: id.into() }))
            .expect("read the task")
        else {
            panic!("task reply");
        };
        (todo.linked_from, todo.revision)
    };
    assert_eq!(
        linked_from(&mut store, &task.id),
        (vec![source.id.clone()], 1),
        "a move keeps the task revision"
    );
    assert_eq!(linked_from(&mut store, &linked.id).0, vec![task.id.clone()]);
    let placement_events = |store: &Store| -> Vec<(Option<String>, String)> {
        store
            .connection
            .prepare(
                "SELECT workstream_id,json_extract(payload,'$.placement.hex') FROM events
                 WHERE event_type='MapPositionChanged'",
            )
            .expect("placement events")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query placement events")
            .collect::<Result<_, _>>()
            .expect("event rows")
    };
    assert_eq!(placement_events(&store), [(None, "[-1,1]".to_owned())]);
    assert_eq!(counts(&store).2, events + 1);

    assert_eq!(store.handle(&command).expect("repeat the move"), moved);
    assert_eq!(
        placement_events(&store).len(),
        1,
        "a repeat records no event"
    );
    drop(store);

    let store = Store::open(&path).expect("reopen");
    let saved = layout::list(&store.connection).expect("saved hexes");
    assert!(saved.contains(placement), "{saved:?}");
    assert_eq!(links(&store), saved_links);
}
