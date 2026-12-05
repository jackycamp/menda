//! Keep the terminal pane anchored independently of the task menu.

use eframe::egui::{self, Align2, Context, Ui};

use crate::app::panel_style::{GAP, frame};

pub(in crate::app) fn show(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(egui::Id::new("task-command"))
        .anchor(Align2::RIGHT_BOTTOM, [-GAP, -GAP])
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            frame().show(ui, contents);
        });
}
