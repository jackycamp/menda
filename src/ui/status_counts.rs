use eframe::egui::{self, Align2, Color32, FontId, Frame, Pos2, Sense, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;

use super::map::{TITLE_TEXT, Tone, World};
use super::minimap::{BORDER, SHADOW};
use super::task_feed::Activity;

const PILL_HEIGHT: f32 = 18.0;
const PILL_GAP: f32 = 3.0;
const PILL_PADDING: f32 = 6.0;
const ICON_GAP: f32 = 4.0;

pub(super) fn area_id() -> egui::Id {
    egui::Id::new("status-counts")
}

pub(super) fn show(ctx: &egui::Context, world: &World) {
    let counts = counts(world.tasks.iter().map(|task| &task.activity));
    egui::Area::new(area_id())
        .anchor(Align2::LEFT_TOP, [0.0, 0.0])
        .order(egui::Order::Foreground)
        .sense(Sense::click() - Sense::FOCUSABLE)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::BLACK)
                .stroke(Stroke::new(1.0, BORDER))
                .inner_margin(5)
                .shadow(SHADOW)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = PILL_GAP;
                        for (tone, count) in counts {
                            pill(ui, tone, count);
                        }
                    });
                });
        });
}

fn counts<'a>(activities: impl Iterator<Item = &'a Activity> + Clone) -> [(Tone, usize); 4] {
    Tone::ALL.map(|tone| {
        let count = activities
            .clone()
            .filter(|activity| Tone::of(activity) == Some(tone))
            .count();
        (tone, count)
    })
}

fn pill(ui: &mut Ui, tone: Tone, count: usize) {
    let glyph = match tone {
        Tone::Running => icon::PLAY,
        Tone::Waiting => icon::HAND_PALM,
        Tone::Blocked => icon::PROHIBIT,
        Tone::Idle => icon::MOON,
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
    painter.rect_filled(rect, 0.0, tone.color());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::map::Status;
    use crate::ui::task_feed::RunAppearance;

    #[test]
    fn counts_tasks_by_the_color_of_their_tile() {
        let activities = [
            (Status::Running, RunAppearance::Running),
            (Status::Idle, RunAppearance::Running),
            (Status::Queued, RunAppearance::Running),
            (Status::Waiting, RunAppearance::Started),
            (Status::Blocked, RunAppearance::Started),
            (Status::Failed, RunAppearance::Started),
            (Status::Idle, RunAppearance::Unstarted),
            (Status::Idle, RunAppearance::Started),
            (Status::Queued, RunAppearance::Unstarted),
            (Status::Completed, RunAppearance::Started),
            (Status::Stopped, RunAppearance::Started),
            (Status::Updated, RunAppearance::Started),
            (Status::Cancelling, RunAppearance::Started),
        ]
        .map(|(kind, run)| Activity {
            kind,
            detail: None,
            run,
        });
        assert_eq!(
            counts(activities.iter()),
            [
                (Tone::Running, 3),
                (Tone::Waiting, 1),
                (Tone::Blocked, 2),
                (Tone::Idle, 3),
            ]
        );
        assert_eq!(counts(std::iter::empty()), Tone::ALL.map(|tone| (tone, 0)));
    }
}
