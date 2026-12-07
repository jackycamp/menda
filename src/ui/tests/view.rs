use std::time::{Duration, Instant};

use eframe::egui::{
    Context as UiContext, FullOutput, Key, Modifiers, Pos2, RawInput, Rect, Vec2, ViewportCommand,
    ViewportId, ViewportInfo, pos2, vec2,
};

use super::support::{
    SCREEN, drag, find_text, fixture_daemon, fixture_repository, frame, map_fixture, new_app, press,
};
use crate::app_data::AppData;
use crate::core::geom::{MapView, WindowState};
use crate::daemon::Mendaemon;
use crate::ipc::{Operation, ResponseBody, client};
use crate::ui::map::{Map, SceneTerritory};
use crate::ui::window::{WindowTracker, viewport};
use crate::ui::{App, NativeApp, SavedMap, VIEW_SAVE_TIMEOUT, load_map, runtime, save_view};

struct Fixture {
    _directory: tempfile::TempDir,
    app_data: AppData,
    rt: tokio::runtime::Runtime,
    daemon: Option<Mendaemon>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("private map view test directory");
        let repo = directory.path().join("Observatory");
        fixture_repository(&repo);
        let app_data =
            AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
        let fixture = Self {
            daemon: Some(fixture_daemon(app_data.clone())),
            _directory: directory,
            app_data,
            rt: runtime().expect("test client runtime"),
        };
        fixture
            .rt
            .block_on(client::request(
                &fixture.app_data,
                Operation::RegisterProject {
                    repo_path: repo.to_string_lossy().into_owned(),
                    name: None,
                    hex: Some((0, 0)),
                },
            ))
            .expect("register the fixture project");
        fixture
    }

    fn app(&self, ctx: &UiContext) -> (App, Option<WindowState>) {
        let (map, window) = self
            .rt
            .block_on(load_map(&self.app_data))
            .expect("load the saved map");
        let saved = SavedMap::new(self.app_data.clone(), ctx).expect("start the status feed");
        (new_app(map, saved), window)
    }

    fn quit(&mut self, app: App, window: WindowTracker) {
        let mut shut_down = Ok(());
        eframe::App::on_exit(&mut NativeApp {
            app,
            window,
            daemon: &mut self.daemon,
            shut_down: &mut shut_down,
        });
        shut_down.expect("quit stops the service cleanly");
        assert!(self.daemon.is_none());
    }

    fn restart(&mut self) {
        self.daemon = Some(fixture_daemon(self.app_data.clone()));
    }

    fn saved(&self) -> (Option<MapView>, Option<WindowState>) {
        let ResponseBody::MapView { view, window } = self
            .rt
            .block_on(client::request(&self.app_data, Operation::GetMapView))
            .expect("read the saved map view")
        else {
            panic!("expected the saved map view");
        };
        (view, window)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.stop();
        }
    }
}

fn large_map() -> Map {
    Map::new(
        (0..10)
            .map(|index| SceneTerritory {
                name: format!("Project {index}"),
                anchor: (index * 8, 0),
                workspace: "/fixture".into(),
                tasks: Vec::new(),
            })
            .collect(),
    )
    .expect("fixture scene")
}

fn drawn(mut map: Map, screen: Rect) -> Map {
    let ctx = UiContext::default();
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ctx| {
            map.draw(ctx, None);
        },
    );
    map
}

const VALID: MapView = MapView {
    center: (4.0, -2.0),
    scale: 75.0,
    cursor: (8, 0),
    cursor_shown: true,
};

const WINDOW: WindowState = WindowState {
    size: (1000.0, 700.0),
    position: Some((100.0, 50.0)),
    maximized: false,
};

fn window_input(corner: Pos2, size: Vec2, monitor_size: Option<Vec2>) -> RawInput {
    RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        viewports: std::iter::once((
            ViewportId::ROOT,
            ViewportInfo {
                monitor_size,
                inner_rect: Some(Rect::from_min_size(corner + vec2(0.0, 28.0), size)),
                outer_rect: Some(Rect::from_min_size(corner, size + vec2(0.0, 28.0))),
                minimized: Some(false),
                maximized: Some(false),
                fullscreen: Some(false),
                ..Default::default()
            },
        ))
        .collect(),
        ..Default::default()
    }
}

fn native_frame(ctx: &UiContext, native: &mut NativeApp<'_>, mut input: RawInput) -> FullOutput {
    eframe::App::raw_input_hook(native, ctx, &mut input);
    ctx.run(input, |ctx| native.app.draw(ctx))
}

#[test]
fn quit_saves_the_zoom_position_and_cursor_and_the_next_start_restores_them() {
    let mut fixture = Fixture::new();
    let ctx = UiContext::default();
    let (mut app, _) = fixture.app(&ctx);
    assert_eq!(app.map.viewpoint(), (Vec2::ZERO, 100.0));
    assert_eq!(app.map.shown_cursor(), None);

    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    drag(
        &ctx,
        &mut app,
        Pos2::new(800.0, 300.0),
        Pos2::new(650.0, 250.0),
    );
    for key in [Key::L, Key::L, Key::J] {
        press(&ctx, &mut app, key, Modifiers::NONE);
    }
    let (center, zoom) = app.map.viewpoint();
    let cursor = app.map.shown_cursor();
    assert!((zoom - 125.0).abs() < 1e-3, "zoom {zoom}");
    assert!(center.length() > 1.0, "the drag moved the center");
    assert!(
        cursor.is_some_and(|cell| cell != (0, 0)),
        "cursor {cursor:?}"
    );
    fixture.quit(app, WindowTracker::new(None));
    assert!(
        !fixture.app_data.socket().exists(),
        "Quit removes the socket"
    );

    fixture.restart();
    let ctx = UiContext::default();
    let (mut app, _) = fixture.app(&ctx);
    frame(&ctx, &mut app, Vec::new());
    // egui hides a new area, such as the minimap, on its first frame.
    let output = frame(&ctx, &mut app, Vec::new());
    let (restored, restored_zoom) = app.map.viewpoint();
    assert!(
        (restored - center).length() < 1e-3,
        "{restored:?} is not {center:?}"
    );
    assert!((restored_zoom - zoom).abs() < 1e-3, "zoom {restored_zoom}");
    assert!(find_text(&output, "Zoom 125%").is_some());
    assert_eq!(app.map.shown_cursor(), cursor);
}

#[test]
fn a_failed_save_does_not_change_the_quit() {
    let mut fixture = Fixture::new();
    let ctx = UiContext::default();
    let (mut app, _) = fixture.app(&ctx);
    frame(&ctx, &mut app, Vec::new());
    press(&ctx, &mut app, Key::Plus, Modifiers::NONE);
    std::fs::remove_file(fixture.app_data.socket()).expect("hide the service from the save");
    fixture.quit(app, WindowTracker::new(None));

    fixture.restart();
    assert_eq!(fixture.saved(), (None, None));
}

#[test]
fn a_service_that_does_not_reply_holds_up_the_save_only_until_the_timeout() {
    let directory = tempfile::tempdir().expect("private map view test directory");
    let app_data = AppData::prepare(&directory.path().join("data")).expect("prepare fixture data");
    let _silent =
        std::os::unix::net::UnixListener::bind(app_data.socket()).expect("bind a silent socket");
    let started = Instant::now();
    let error = save_view(&app_data, VALID, Some(WINDOW)).expect_err("no reply");
    let waited = started.elapsed();
    assert!(
        waited >= VIEW_SAVE_TIMEOUT && waited < VIEW_SAVE_TIMEOUT + Duration::from_secs(1),
        "waited {waited:?}: {error:#}"
    );
}

#[test]
fn a_large_map_has_no_view_to_save_until_a_frame_fits_it() {
    let map = large_map();
    assert_eq!(map.current_view(), None);
    let map = drawn(map, Rect::ZERO);
    assert_eq!(
        map.current_view(),
        None,
        "a frame without area does not fit"
    );
    let map = drawn(map, SCREEN);
    assert!(
        map.current_view().is_some(),
        "the first frame with an area fits the map"
    );
    assert_ne!(map.viewpoint().1, 100.0, "the fit changed the zoom");
}

#[test]
fn a_saved_view_replaces_the_fit_of_a_large_map() {
    for view in [
        VALID,
        MapView {
            cursor_shown: false,
            ..VALID
        },
    ] {
        let mut map = large_map();
        map.restore_view(view);
        assert_eq!(drawn(map, SCREEN).current_view(), Some(view));
    }
}

#[test]
fn an_invalid_saved_view_keeps_the_whole_default_view() {
    let fitted = drawn(large_map(), SCREEN).current_view();
    for view in [
        MapView {
            cursor: (2_000_000, 0),
            ..VALID
        },
        MapView {
            center: (1e10, 0.0),
            ..VALID
        },
        MapView {
            center: (f32::NAN, 0.0),
            ..VALID
        },
        MapView {
            scale: f32::INFINITY,
            ..VALID
        },
        MapView {
            scale: 0.0,
            ..VALID
        },
    ] {
        let mut map = large_map();
        map.restore_view(view);
        let map = drawn(map, SCREEN);
        assert_eq!(map.current_view(), fitted, "after {view:?}");
        assert_eq!(map.shown_cursor(), None);
    }
}

#[test]
fn quit_saves_the_window_with_the_view_and_the_next_start_opens_it() {
    let mut fixture = Fixture::new();
    let ctx = UiContext::default();
    let (app, saved) = fixture.app(&ctx);
    assert_eq!(saved, None);
    ctx.options_mut(|options| options.zoom_factor = 1.25);
    let mut shut_down = Ok(());
    let mut native = NativeApp {
        app,
        window: WindowTracker::new(saved),
        daemon: &mut fixture.daemon,
        shut_down: &mut shut_down,
    };
    native_frame(
        &ctx,
        &mut native,
        window_input(
            pos2(80.0, 40.0),
            vec2(800.0, 560.0),
            Some(vec2(1536.0, 864.0)),
        ),
    );
    eframe::App::on_exit(&mut native);
    shut_down.expect("quit stops the service cleanly");

    fixture.restart();
    let (view, window) = fixture.saved();
    assert!(view.is_some(), "the same save keeps the map view");
    assert_eq!(window, Some(WINDOW));
    let (_, saved) = fixture.app(&UiContext::default());
    assert_eq!(saved, Some(WINDOW));
    let builder = viewport(saved);
    assert_eq!(builder.inner_size, Some(vec2(1000.0, 700.0)));
    assert_eq!(builder.position, Some(pos2(100.0, 50.0)));
    assert_eq!(builder.maximized, None);
}

#[test]
fn quit_before_any_frame_keeps_the_saved_window() {
    let mut fixture = Fixture::new();
    let ctx = UiContext::default();
    let (app, saved) = fixture.app(&ctx);
    fixture.quit(app, WindowTracker::new(saved));
    fixture.restart();
    assert_eq!(fixture.saved().1, None, "no window to save");

    let maximized = WindowState {
        maximized: true,
        ..WINDOW
    };
    fixture
        .rt
        .block_on(client::request(
            &fixture.app_data,
            Operation::SaveMapView {
                view: VALID,
                window: Some(maximized),
            },
        ))
        .expect("save a window");
    let (app, saved) = fixture.app(&ctx);
    assert_eq!(saved, Some(maximized));
    fixture.quit(app, WindowTracker::new(saved));
    fixture.restart();
    assert_eq!(fixture.saved(), (Some(VALID), Some(maximized)));
}

#[test]
fn a_restored_window_on_no_display_is_moved_onto_the_main_display() {
    let directory = tempfile::tempdir().expect("private map view test directory");
    let mut daemon = None;
    let mut shut_down = Ok(());
    let mut native = NativeApp {
        app: map_fixture(&directory),
        window: WindowTracker::new(Some(WINDOW)),
        daemon: &mut daemon,
        shut_down: &mut shut_down,
    };
    let ctx = UiContext::default();
    let off_screen = || window_input(pos2(5000.0, 5000.0), vec2(1000.0, 700.0), None);
    let moved = |output: &FullOutput| {
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::OuterPosition(_)))
    };
    assert!(!moved(&native_frame(&ctx, &mut native, off_screen())));
    assert!(moved(&native_frame(&ctx, &mut native, off_screen())));
    assert!(!moved(&native_frame(&ctx, &mut native, off_screen())));
}
