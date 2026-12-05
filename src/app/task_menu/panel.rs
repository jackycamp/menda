//! Place and resize the task menu independently of the map camera.

use eframe::egui::{self, Context, Ui};

use crate::app::panel_style::{GAP, frame};

const TASK_MENU_WIDTH: f32 = 322.0;
const TASK_MENU_MAX_WIDTH: f32 = 760.0;
const TASK_MENU_MIN_SIZE: [f32; 2] = [300.0, 64.0];
const TASK_MENU_FALLBACK_HEIGHT: f32 = 240.0;

#[derive(Clone, Copy, Debug, Default)]
struct TaskMenuFit {
    content: Option<f32>,
    user_height: bool,
}

pub(in crate::app) fn show(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    let id = task_menu_id();
    let fit_id = id.with("fit");
    let screen = ctx.screen_rect();
    let frame = frame();
    let chrome = frame.total_margin().sum();
    let max = (screen.size() - chrome).min(egui::vec2(TASK_MENU_MAX_WIDTH, f32::INFINITY));
    let mut fit: TaskMenuFit = ctx.data(|data| data.get_temp(fit_id)).unwrap_or_default();
    fit.user_height |= height_edge_dragged(ctx, egui::LayerId::new(egui::Order::Foreground, id));
    let height = fit
        .content
        .unwrap_or(TASK_MENU_FALLBACK_HEIGHT)
        .min((max.y - 2.0 * GAP).max(0.0));
    let size = egui::vec2(TASK_MENU_WIDTH, height);
    let mut window = egui::Window::new("Task menu")
        .id(id)
        .title_bar(false)
        .collapsible(false)
        .order(egui::Order::Foreground)
        .frame(frame)
        .movable(true)
        .resizable(true)
        .constrain(true)
        .min_size(TASK_MENU_MIN_SIZE)
        .max_size(max)
        .default_size(size)
        .default_pos(screen.max - size - chrome - egui::Vec2::splat(GAP))
        .vscroll(true)
        .drag_to_scroll(false);
    if !fit.user_height {
        window = window.min_height(height).max_height(height);
        let outer = height + chrome.y;
        if let Some(last) = ctx.memory(|memory| memory.area_rect(id))
            && (last.height() - outer).abs() > 0.5
        {
            // `clamp` would panic when the screen is shorter than the frame.
            let top = (last.bottom() - outer)
                .min(screen.bottom() - outer)
                .max(screen.top());
            // `Area::begin` clamps with the last frame's size. The wider limit keeps a shrinking menu's bottom edge.
            let mut constraint = screen;
            constraint.max.y += last.height();
            window = window
                .current_pos([last.left(), top])
                .constrain_to(constraint);
        }
    }
    window.show(ctx, |ui| {
        let content = ui.vertical(contents).response.rect.height();
        if fit.content.is_none_or(|last| (last - content).abs() > 0.5) {
            fit.content = Some(content);
            ui.ctx().request_repaint();
        }
    });
    ctx.data_mut(|data| data.insert_temp(fit_id, fit));
}

/// Copies the private edge IDs of `resize_interaction` in egui 0.31 `containers/window.rs`.
fn height_edge_dragged(ctx: &Context, layer: egui::LayerId) -> bool {
    let edge = egui::Id::new(layer).with("edge_drag");
    [
        "top",
        "bottom",
        "left_top",
        "right_top",
        "left_bottom",
        "right_bottom",
    ]
    .into_iter()
    .any(|side| ctx.is_being_dragged(edge.with(side)))
}

pub(in crate::app) fn task_menu_id() -> egui::Id {
    egui::Id::new("task-menu")
}
