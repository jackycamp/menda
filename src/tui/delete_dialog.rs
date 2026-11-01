use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Clear, Paragraph, Wrap},
};

#[derive(Debug)]
pub(super) enum Target {
    Demo(usize),
    Persistent { id: String, revision: i64 },
}

#[derive(Debug)]
pub(super) struct DeleteDialog {
    pub(super) title: String,
    pub(super) target: Target,
    pub(super) pending: bool,
    pub(super) error: Option<String>,
}

impl DeleteDialog {
    pub(super) fn render(&self, frame: &mut Frame, area: Rect, demo: bool) {
        let width = area.width.saturating_sub(2).min(70);
        let height = area.height.saturating_sub(2).min(12);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, modal);
        let text = format!(
            "{}\n\n{}\n\n{}",
            self.title,
            if demo {
                "Remove this unstarted Todo from the demo?"
            } else {
                "Delete this unstarted Todo? Repository files and project registration are kept."
            },
            self.error.as_deref().unwrap_or(if self.pending {
                "Deleting through daemon…"
            } else {
                "y / Enter: delete | n / Esc: keep"
            })
        );
        frame.render_widget(
            Paragraph::new(text).wrap(Wrap { trim: false }).block(
                Block::bordered()
                    .title(if demo {
                        "Demo | Delete Todo?"
                    } else {
                        "Delete Todo?"
                    })
                    .border_style(super::view::ACCENT),
            ),
            modal,
        );
    }
}
