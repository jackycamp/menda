//! The native window: its size and position at startup, and the window state to save on Quit.

use anyhow::Result;
use eframe::egui::{
    self, Pos2, RawInput, Vec2, ViewportBuilder, ViewportCommand, ViewportId, pos2, vec2,
};

use super::install_icon_font;
use crate::core::geom::WindowState;

const DEFAULT_SIZE: Vec2 = vec2(1280.0, 825.0);
const MIN_SIZE: Vec2 = vec2(700.0, 520.0);
// macOS measures global positions from the top-left corner of the main display.
// This point is below the menu bar.
const ON_MAIN_DISPLAY: Pos2 = pos2(64.0, 64.0);

/// # Errors
///
/// Returns an error if the application or native renderer cannot start.
pub fn run_window(create: eframe::AppCreator<'_>) -> Result<()> {
    run_saved_window(None, create)
}

pub(super) fn run_saved_window(
    saved: Option<WindowState>,
    create: eframe::AppCreator<'_>,
) -> Result<()> {
    eframe::run_native(
        "Menda",
        eframe::NativeOptions {
            viewport: viewport(saved),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            install_icon_font(&cc.egui_ctx);
            create(cc)
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the native map: {error}"))
}

pub(super) fn viewport(saved: Option<WindowState>) -> ViewportBuilder {
    let builder = ViewportBuilder::default().with_min_inner_size(MIN_SIZE);
    let Some(saved) = saved.filter(WindowState::is_valid) else {
        return builder.with_inner_size(DEFAULT_SIZE);
    };
    let (width, height) = saved.size;
    let mut builder = builder.with_inner_size([width, height]);
    if let Some((x, y)) = saved.position {
        builder = builder.with_position([x, y]);
    }
    // macOS treats a window that fills the screen as zoomed, so `with_maximized(false)`
    // would zoom it out.
    if saved.maximized {
        builder = builder.with_maximized(true);
    }
    builder
}

pub(super) struct WindowTracker {
    window: Option<WindowState>,
    // egui-winit reads `maximized` on macOS only when it creates the window (egui#3494).
    maximize_reported: bool,
    placement: PlacementCheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlacementCheck {
    // eframe shows a new window only after it paints the first frame.
    BeforeFirstFrame,
    Due,
    Done,
}

impl WindowTracker {
    pub(super) fn new(saved: Option<WindowState>) -> Self {
        let window = saved.filter(WindowState::is_valid);
        let placement = if window.is_some_and(|window| window.position.is_some()) {
            PlacementCheck::BeforeFirstFrame
        } else {
            PlacementCheck::Done
        };
        Self {
            window,
            maximize_reported: !cfg!(target_os = "macos"),
            placement,
        }
    }

    pub(super) fn window(&self) -> Option<WindowState> {
        self.window
    }

    // `zoom` is the egui zoom factor that the backend used for the rects in `input`.
    pub(super) fn observe(&mut self, input: &RawInput, zoom: f32) -> Option<ViewportCommand> {
        let info = input.viewports.get(&ViewportId::ROOT)?;
        match self.placement {
            PlacementCheck::BeforeFirstFrame => self.placement = PlacementCheck::Due,
            PlacementCheck::Due => {
                self.placement = PlacementCheck::Done;
                // macOS reports no monitor for a window that is on no display.
                if info.outer_rect.is_some() && info.monitor_size.is_none() {
                    return Some(ViewportCommand::OuterPosition(ON_MAIN_DISPLAY));
                }
            }
            PlacementCheck::Done => {}
        }
        if info.fullscreen == Some(true) || info.minimized == Some(true) {
            return None;
        }
        if self.maximize_reported && info.maximized == Some(true) {
            self.window
                .get_or_insert(WindowState {
                    size: (DEFAULT_SIZE.x, DEFAULT_SIZE.y),
                    position: None,
                    maximized: true,
                })
                .maximized = true;
            return None;
        }
        let size = input.screen_rect?.size() * zoom;
        let position = info
            .outer_rect
            .map(|rect| (rect.min.x * zoom, rect.min.y * zoom))
            .or(self.window.and_then(|window| window.position));
        let window = WindowState {
            size: (size.x, size.y),
            position,
            maximized: false,
        };
        if window.is_valid() {
            self.window = Some(window);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Rect, ViewportInfo};

    use super::*;

    const MONITOR: Vec2 = vec2(1920.0, 1080.0);
    const TITLE_BAR: f32 = 28.0;

    fn input(screen: Option<Vec2>, info: ViewportInfo) -> RawInput {
        RawInput {
            screen_rect: screen.map(|size| Rect::from_min_size(Pos2::ZERO, size)),
            viewports: std::iter::once((ViewportId::ROOT, info)).collect(),
            ..Default::default()
        }
    }

    fn normal(corner: Pos2, size: Vec2) -> ViewportInfo {
        ViewportInfo {
            monitor_size: Some(MONITOR),
            inner_rect: Some(Rect::from_min_size(corner + vec2(0.0, TITLE_BAR), size)),
            outer_rect: Some(Rect::from_min_size(corner, size + vec2(0.0, TITLE_BAR))),
            minimized: Some(false),
            maximized: Some(false),
            fullscreen: Some(false),
            ..Default::default()
        }
    }

    fn shown(corner: Pos2, size: Vec2) -> RawInput {
        input(Some(size), normal(corner, size))
    }

    fn linux(saved: Option<WindowState>) -> WindowTracker {
        WindowTracker {
            maximize_reported: true,
            ..WindowTracker::new(saved)
        }
    }

    const SAVED: WindowState = WindowState {
        size: (1000.0, 700.0),
        position: Some((100.0, 50.0)),
        maximized: false,
    };

    #[test]
    fn a_normal_frame_records_the_inner_size_and_the_outer_corner() {
        let mut tracker = WindowTracker::new(None);
        assert_eq!(tracker.window(), None);
        assert_eq!(
            tracker.observe(&shown(pos2(100.0, 50.0), vec2(1000.0, 700.0)), 1.0),
            None
        );
        assert_eq!(tracker.window(), Some(SAVED));
    }

    #[test]
    fn the_saved_size_and_position_do_not_change_with_the_egui_zoom() {
        let mut tracker = WindowTracker::new(None);
        tracker.observe(&shown(pos2(80.0, 40.0), vec2(800.0, 560.0)), 1.25);
        assert_eq!(tracker.window(), Some(SAVED));
    }

    #[test]
    fn fullscreen_and_minimized_frames_keep_the_last_normal_window() {
        let mut tracker = linux(None);
        tracker.observe(&shown(pos2(100.0, 50.0), vec2(1000.0, 700.0)), 1.0);
        let fullscreen = input(
            Some(MONITOR),
            ViewportInfo {
                fullscreen: Some(true),
                ..normal(Pos2::ZERO, MONITOR)
            },
        );
        let minimized = input(
            Some(vec2(160.0, 28.0)),
            ViewportInfo {
                minimized: Some(true),
                inner_rect: None,
                outer_rect: None,
                ..normal(Pos2::ZERO, MONITOR)
            },
        );
        for frame in [fullscreen, minimized] {
            tracker.observe(&frame, 1.0);
            assert_eq!(tracker.window(), Some(SAVED));
        }
    }

    #[test]
    fn a_frame_without_a_window_position_keeps_the_last_position() {
        let mut tracker = WindowTracker::new(Some(SAVED));
        tracker.observe(
            &input(
                Some(vec2(900.0, 600.0)),
                ViewportInfo {
                    inner_rect: None,
                    outer_rect: None,
                    ..normal(Pos2::ZERO, vec2(900.0, 600.0))
                },
            ),
            1.0,
        );
        assert_eq!(
            tracker.window(),
            Some(WindowState {
                size: (900.0, 600.0),
                ..SAVED
            })
        );
    }

    #[test]
    fn a_reported_maximized_frame_keeps_the_normal_size_and_sets_the_flag() {
        let maximized = input(
            Some(vec2(1920.0, 1050.0)),
            ViewportInfo {
                maximized: Some(true),
                ..normal(Pos2::ZERO, vec2(1920.0, 1050.0))
            },
        );
        let mut tracker = linux(Some(SAVED));
        tracker.observe(&maximized, 1.0);
        assert_eq!(
            tracker.window(),
            Some(WindowState {
                maximized: true,
                ..SAVED
            })
        );
        tracker.observe(&shown(pos2(30.0, 60.0), vec2(800.0, 600.0)), 1.0);
        assert_eq!(
            tracker.window(),
            Some(WindowState {
                size: (800.0, 600.0),
                position: Some((30.0, 60.0)),
                maximized: false,
            })
        );

        let mut unsaved = linux(None);
        unsaved.observe(&maximized, 1.0);
        assert_eq!(
            unsaved.window(),
            Some(WindowState {
                size: (DEFAULT_SIZE.x, DEFAULT_SIZE.y),
                position: None,
                maximized: true,
            })
        );

        let mut zoomed = WindowTracker {
            maximize_reported: false,
            ..WindowTracker::new(Some(SAVED))
        };
        zoomed.observe(&maximized, 1.0);
        assert_eq!(
            zoomed.window(),
            Some(WindowState {
                size: (1920.0, 1050.0),
                position: Some((0.0, 0.0)),
                maximized: false,
            }),
            "an unreported maximized frame is an ordinary frame"
        );
    }

    #[test]
    fn a_frame_without_a_screen_size_records_nothing() {
        let mut tracker = WindowTracker::new(None);
        tracker.observe(&input(None, normal(Pos2::ZERO, MONITOR)), 1.0);
        assert_eq!(tracker.window(), None);
    }

    #[test]
    fn a_frame_outside_the_saved_bounds_is_not_recorded() {
        let mut tracker = WindowTracker::new(Some(SAVED));
        tracker.observe(&shown(pos2(200_000.0, 0.0), vec2(1000.0, 700.0)), 1.0);
        tracker.observe(&shown(Pos2::ZERO, vec2(1000.0, 200_000.0)), 1.0);
        assert_eq!(tracker.window(), Some(SAVED));
    }

    #[test]
    fn a_restored_window_on_no_display_moves_once_onto_the_main_display() {
        let off_screen = input(
            Some(vec2(1000.0, 700.0)),
            ViewportInfo {
                monitor_size: None,
                ..normal(pos2(5000.0, 5000.0), vec2(1000.0, 700.0))
            },
        );
        let mut tracker = WindowTracker::new(Some(SAVED));
        assert_eq!(tracker.observe(&off_screen, 1.0), None, "the first frame");
        assert_eq!(
            tracker.observe(&off_screen, 1.0),
            Some(ViewportCommand::OuterPosition(ON_MAIN_DISPLAY))
        );
        assert_eq!(tracker.observe(&off_screen, 1.0), None, "a later frame");
        tracker.observe(&shown(ON_MAIN_DISPLAY, vec2(1000.0, 700.0)), 1.0);
        assert_eq!(
            tracker.window(),
            Some(WindowState {
                position: Some((ON_MAIN_DISPLAY.x, ON_MAIN_DISPLAY.y)),
                ..SAVED
            })
        );

        let mut on_screen = WindowTracker::new(Some(SAVED));
        for _ in 0..3 {
            assert_eq!(
                on_screen.observe(&shown(pos2(100.0, 50.0), vec2(1000.0, 700.0)), 1.0),
                None
            );
        }
    }

    #[test]
    fn only_a_restored_position_is_checked_for_a_display() {
        let off_screen = input(
            Some(vec2(1000.0, 700.0)),
            ViewportInfo {
                monitor_size: None,
                ..normal(pos2(5000.0, 5000.0), vec2(1000.0, 700.0))
            },
        );
        for saved in [
            None,
            Some(WindowState {
                position: None,
                ..SAVED
            }),
        ] {
            let mut tracker = WindowTracker::new(saved);
            for _ in 0..3 {
                assert_eq!(tracker.observe(&off_screen, 1.0), None, "after {saved:?}");
            }
        }
    }

    #[test]
    fn without_a_saved_window_the_viewport_has_the_default_size() {
        let builder = viewport(None);
        assert_eq!(builder.inner_size, Some(DEFAULT_SIZE));
        assert_eq!(builder.min_inner_size, Some(MIN_SIZE));
        assert_eq!(builder.position, None);
        assert_eq!(builder.maximized, None);
    }

    #[test]
    fn a_saved_window_sets_the_viewport_size_position_and_maximized_state() {
        let builder = viewport(Some(WindowState {
            maximized: true,
            ..SAVED
        }));
        assert_eq!(builder.inner_size, Some(vec2(1000.0, 700.0)));
        assert_eq!(builder.min_inner_size, Some(MIN_SIZE));
        assert_eq!(builder.position, Some(pos2(100.0, 50.0)));
        assert_eq!(builder.maximized, Some(true));

        let builder = viewport(Some(WindowState {
            position: None,
            ..SAVED
        }));
        assert_eq!(builder.inner_size, Some(vec2(1000.0, 700.0)));
        assert_eq!(builder.position, None);
        assert_eq!(builder.maximized, None);
    }

    #[test]
    fn an_unusable_saved_window_opens_the_default_viewport_and_is_not_kept() {
        for saved in [
            WindowState {
                size: (f32::NAN, 700.0),
                ..SAVED
            },
            WindowState {
                size: (1000.0, 0.0),
                ..SAVED
            },
            WindowState {
                size: (1e9, 700.0),
                ..SAVED
            },
            WindowState {
                position: Some((100.0, 1e9)),
                ..SAVED
            },
            WindowState {
                position: Some((f32::INFINITY, 50.0)),
                ..SAVED
            },
        ] {
            assert_eq!(viewport(Some(saved)), viewport(None), "{saved:?}");
            assert_eq!(WindowTracker::new(Some(saved)).window(), None, "{saved:?}");
        }
    }
}
