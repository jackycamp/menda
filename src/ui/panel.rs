//! The task menu and terminal panels: frame, shared place, saved place.

use eframe::egui::{self, Color32, Context as UiContext, Frame, Pos2, Rect, Ui, Vec2, pos2, vec2};

use super::{task_menu, terminal};
use crate::core::geom::TaskMenuState;

const PANEL_GAP: f32 = 18.0;
const PANEL_MARGIN: i8 = 14;
const PANEL_STROKE: f32 = 1.0;

fn panel_frame() -> Frame {
    Frame::new()
        .fill(Color32::BLACK)
        .corner_radius(4)
        .inner_margin(PANEL_MARGIN)
        .stroke((PANEL_STROKE, Color32::from_gray(52)))
        .shadow(egui::Shadow {
            offset: [0, 5],
            blur: 20,
            spread: 2,
            color: Color32::from_black_alpha(130),
        })
}

/// The sizes exclude the panel frame.
pub(super) struct PanelWindow {
    pub(super) id: egui::Id,
    pub(super) title: &'static str,
    pub(super) default_size: Vec2,
    pub(super) min_size: Vec2,
    pub(super) max_width: f32,
}

fn last_panel_id() -> egui::Id {
    egui::Id::new("last-shown-panel")
}

fn saved_task_menu_id() -> egui::Id {
    egui::Id::new("saved-task-menu")
}

pub(super) fn restore_task_menu(ctx: &UiContext, saved: Option<TaskMenuState>) {
    if let Some(saved) = saved.filter(TaskMenuState::is_valid) {
        ctx.data_mut(|data| data.insert_temp(saved_task_menu_id(), saved));
    }
}

fn saved_task_menu(ctx: &UiContext) -> Option<TaskMenuState> {
    ctx.data(|data| data.get_temp(saved_task_menu_id()))
}

fn saved_size_at_zoom_one(saved: &TaskMenuState, id: egui::Id) -> Option<(f32, f32)> {
    if id == task_menu::task_menu_id() {
        saved.menu_size
    } else if id == terminal::panel_id() {
        saved.terminal_size
    } else {
        None
    }
}

fn saved_size(ctx: &UiContext, id: egui::Id) -> Option<Vec2> {
    let size = saved_size_at_zoom_one(&saved_task_menu(ctx)?, id)?;
    Some(Vec2::from(size) / ctx.zoom_factor())
}

fn saved_place(ctx: &UiContext) -> Option<Rect> {
    let saved = saved_task_menu(ctx)?;
    let place = Rect::from_min_size(saved.position.into(), saved.size.into());
    Some(place / ctx.zoom_factor())
}

pub(super) fn task_menu_state(ctx: &UiContext) -> Option<TaskMenuState> {
    let zoom = ctx.zoom_factor();
    let rect_at_zoom_one = |id| {
        ctx.memory(|memory| memory.area_rect(id))
            .map(|area| area * zoom)
    };
    let last = ctx.data(|data| data.get_temp::<egui::Id>(last_panel_id()))?;
    let place = rect_at_zoom_one(last)?;
    let saved = saved_task_menu(ctx);
    let size = |id| {
        rect_at_zoom_one(id)
            .map(|area| area.size().into())
            .or_else(|| saved_size_at_zoom_one(saved.as_ref()?, id))
    };
    let state = TaskMenuState {
        position: place.min.into(),
        size: place.size().into(),
        menu_size: size(task_menu::task_menu_id()),
        terminal_size: size(terminal::panel_id()),
    };
    state.is_valid().then_some(state)
}

/// Returns the left-top position for a panel of `size` that takes the place of `from`.
///
/// On each axis, the panel keeps the edge of `from` that is nearer to the screen edge,
/// and the panel stays on the screen.
pub(super) fn corner_aligned(from: Rect, size: Vec2, screen: Rect) -> Pos2 {
    let x = if from.center().x > screen.center().x {
        from.right() - size.x
    } else {
        from.left()
    };
    let y = if from.center().y > screen.center().y {
        from.bottom() - size.y
    } else {
        from.top()
    };
    // `f32::clamp` panics when the panel is larger than the screen.
    let max = (screen.max - size).max(screen.min);
    pos2(x.clamp(screen.min.x, max.x), y.clamp(screen.min.y, max.y))
}

/// Returns the rect of the other panel when it showed after the panel `id`.
fn replaced_panel_rect(ctx: &UiContext, id: egui::Id) -> Option<Rect> {
    match ctx.data(|data| data.get_temp::<egui::Id>(last_panel_id())) {
        Some(last) if last != id => ctx.memory(|memory| memory.area_rect(last)),
        Some(_) => None,
        None => saved_place(ctx),
    }
}

/// Returns the rect of the panel `id` when it takes the place of the other panel.
/// `unshown_size` includes the panel frame and applies when the panel did not show yet.
fn takeover_rect(ctx: &UiContext, id: egui::Id, unshown_size: Vec2) -> Option<Rect> {
    let from = replaced_panel_rect(ctx, id)?;
    let size = ctx
        .memory(|memory| memory.area_rect(id))
        .map_or(unshown_size, |rect| rect.size());
    Some(Rect::from_min_size(
        corner_aligned(from, size, ctx.screen_rect()),
        size,
    ))
}

pub(super) fn next_rect(ctx: &UiContext, id: egui::Id) -> Option<Rect> {
    let own = ctx.memory(|memory| memory.area_rect(id));
    let size = own
        .map(|rect| rect.size())
        .or_else(|| Some(saved_size(ctx, id)?.min(ctx.screen_rect().size())))?;
    takeover_rect(ctx, id, size).or(own)
}

/// Shows the panel, at the place of the other panel when that panel showed last.
/// This panel then counts as the panel that showed last.
pub(super) fn show(ctx: &UiContext, panel: PanelWindow, contents: impl FnOnce(&mut Ui)) {
    let screen = ctx.screen_rect();
    let frame = panel_frame();
    let chrome = frame.total_margin().sum();
    let max = (screen.size() - chrome)
        .max(Vec2::ZERO)
        .min(vec2(panel.max_width, f32::INFINITY));
    let size = match saved_size(ctx, panel.id) {
        Some(saved) => (saved - chrome).max(panel.min_size).min(max),
        None => panel
            .default_size
            .min(screen.size() - chrome - Vec2::splat(2.0 * PANEL_GAP)),
    };
    let mut window = egui::Window::new(panel.title)
        .id(panel.id)
        .title_bar(false)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .frame(frame)
        .movable(true)
        .resizable(true)
        .constrain(true)
        .min_size(panel.min_size)
        .max_size(max)
        .default_size(size)
        .default_pos(screen.max - size - chrome - Vec2::splat(PANEL_GAP));
    if let Some(rect) = takeover_rect(ctx, panel.id, size + chrome) {
        // egui applies `current_pos` on every frame that passes it, so pass it
        // only on the first frame after the other panel showed.
        window = window.current_pos(rect.min);
    }
    if window.show(ctx, contents).is_some() {
        ctx.data_mut(|data| data.insert_temp(last_panel_id(), panel.id));
    }
}
