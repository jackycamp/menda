use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::Draft;

pub(super) const LABELS: [&str; 4] = [
    "Repository path *",
    "Title *",
    "Objective *",
    "Acceptance criteria",
];

#[derive(Debug)]
pub(super) struct TaskForm {
    pub(super) values: [String; 4],
    pub(super) field: usize,
    pub(super) editing: Option<usize>,
    pub(super) error: Option<&'static str>,
}

impl TaskForm {
    pub(super) fn new(draft: Draft, editing: Option<usize>) -> Self {
        Self {
            values: [draft.repo, draft.title, draft.objective, draft.acceptance],
            field: 0,
            editing,
            error: None,
        }
    }

    pub(super) fn draft(&self) -> Draft {
        let [repo, title, objective, acceptance] = self.values.clone();
        Draft {
            repo,
            title,
            objective,
            acceptance,
        }
    }

    pub(super) fn input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % LABELS.len(),
            KeyCode::BackTab | KeyCode::Up => {
                self.field = (self.field + LABELS.len() - 1) % LABELS.len()
            }
            KeyCode::Backspace => {
                self.values[self.field].pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.values[self.field].clear()
            }
            KeyCode::Enter if self.field >= 2 => self.values[self.field].push('\n'),
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.values[self.field].push(c)
            }
            _ => {}
        }
    }
}

impl TaskForm {
    pub(super) fn render(&self, frame: &mut ratatui::Frame, area: ratatui::layout::Rect) {
        use ratatui::{
            layout::{Constraint, Layout, Rect},
            style::{Color, Style},
            widgets::{Block, Clear, Paragraph, Wrap},
        };

        // About 40% larger than the original 80x24 modal, within the viewport.
        let width = area.width.saturating_sub(2).min(112);
        let height = area.height.saturating_sub(2).min(34);
        let modal = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        frame.render_widget(Clear, modal);
        let panel = Block::bordered()
            .title(if self.editing.is_some() {
                "Demo | Edit Todo"
            } else {
                "Demo | New Todo"
            })
            .style(Style::new().bg(Color::Black))
            .border_style(super::view::ACCENT);
        let inner = panel.inner(modal);
        frame.render_widget(panel, modal);
        let [fields, message, help] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(2),
        ])
        .areas(inner);
        let objective_height = (fields.height.saturating_sub(6) / 2).max(5);
        let acceptance_height = fields.height.saturating_sub(6 + objective_height).max(5);
        let heights = [3_u16, 3, objective_height, acceptance_height];
        let focused_end: u16 = heights[..=self.field].iter().sum();
        let offset = focused_end.saturating_sub(fields.height);
        let mut position = 0_u16;
        for (i, height) in heights.into_iter().enumerate() {
            let end = position + height;
            if end > offset && position < offset + fields.height {
                let visible_top = position.saturating_sub(offset);
                let field_area = Rect::new(
                    fields.x,
                    fields.y + visible_top,
                    fields.width,
                    (end - offset - visible_top).min(fields.height - visible_top),
                );
                let focused = i == self.field;
                let block = Block::bordered().title(LABELS[i]).border_style(if focused {
                    super::view::ACCENT
                } else {
                    Style::default()
                });
                let input = block.inner(field_area);
                let content = format!("{}{}", self.values[i], if focused { "█" } else { "" });
                let paragraph = Paragraph::new(content).wrap(Wrap { trim: false });
                let scroll = if focused {
                    paragraph
                        .line_count(input.width)
                        .saturating_sub(usize::from(input.height))
                        .min(usize::from(u16::MAX)) as u16
                } else {
                    0
                };
                frame.render_widget(paragraph.block(block).scroll((scroll, 0)), field_area);
            }
            position = end;
        }
        frame.render_widget(
            Paragraph::new(
                self.error
                    .unwrap_or("* Required. Demo repo path; not opened or validated."),
            )
            .wrap(Wrap { trim: false }),
            message,
        );
        frame.render_widget(
            Paragraph::new("Tab: next | Shift-Tab: back | Ctrl-S: save | Esc: discard")
                .wrap(Wrap { trim: false }),
            help,
        );
    }
}
