use eframe::egui::{self, Align2, Context, Ui};

use crate::ui::{PANEL_GAP, panel_frame};

pub(crate) fn show(ctx: &Context, contents: impl FnOnce(&mut Ui)) {
    egui::Area::new(egui::Id::new("task-command"))
        .anchor(Align2::RIGHT_BOTTOM, [-PANEL_GAP, -PANEL_GAP])
        .order(egui::Order::Foreground)
        .movable(false)
        .show(ctx, |ui| {
            panel_frame().show(ui, contents);
        });
}
