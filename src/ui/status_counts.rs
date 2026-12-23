use eframe::egui::{self, Align2, FontId, Pos2, Sense, Ui, vec2};
use egui_phosphor::regular as icon;

use super::map::{StatusGroup, TITLE_TEXT, World};
use super::minimap::overlay_frame;

const PILL_HEIGHT: f32 = 18.0;
const PILL_GAP: f32 = 3.0;
const PILL_PADDING: f32 = 6.0;
const ICON_GAP: f32 = 4.0;

pub(super) fn area_id() -> egui::Id {
    egui::Id::new("status-counts")
}

pub(super) fn show(ctx: &egui::Context, world: &World) {
    let counts = StatusGroup::ALL.map(|group| {
        let count = world
            .tasks
            .iter()
            .filter(|task| StatusGroup::of(&task.activity) == Some(group))
            .count();
        (group, count)
    });
    egui::Area::new(area_id())
        .anchor(Align2::LEFT_TOP, [0.0, 0.0])
        .order(egui::Order::Middle)
        .sense(Sense::click_and_drag() - Sense::FOCUSABLE)
        .show(ctx, |ui| {
            overlay_frame().inner_margin(5).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = PILL_GAP;
                    for (group, count) in counts {
                        pill(ui, group, count);
                    }
                });
            });
        });
}

fn pill(ui: &mut Ui, group: StatusGroup, count: usize) {
    let glyph = match group {
        StatusGroup::Running => icon::PLAY,
        StatusGroup::Interrupted => icon::WARNING_CIRCLE,
        StatusGroup::Waiting => icon::HAND_PALM,
        StatusGroup::Blocked => icon::PROHIBIT,
        StatusGroup::Idle => icon::MOON,
    };
    let layout = |text: String, size: f32| {
        ui.painter()
            .layout_no_wrap(text, FontId::proportional(size), TITLE_TEXT)
    };
    let glyph = layout(glyph.to_owned(), 12.0);
    let number = layout(count.to_string(), 12.5);
    let width = PILL_PADDING + glyph.size().x + ICON_GAP + number.size().x + PILL_PADDING;
    let (rect, _) = ui.allocate_exact_size(vec2(width, PILL_HEIGHT), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, group.color());
    let mut left = rect.left() + PILL_PADDING;
    for galley in [glyph, number] {
        let size = galley.size();
        painter.galley(
            Pos2::new(left, rect.center().y - size.y / 2.0),
            galley,
            TITLE_TEXT,
        );
        left += size.x + ICON_GAP;
    }
}
