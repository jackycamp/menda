use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::Draft;

pub(super) const LABELS: [&str; 5] = [
    "Repository path *",
    "Title *",
    "Objective *",
    "Acceptance criteria",
    "Base branch (auto/default/current/name)",
];

#[derive(Debug)]
pub(super) struct TaskForm {
    pub(super) values: Vec<String>,
    pub(super) field: usize,
    pub(super) editing: Option<usize>,
    pub(super) record: Option<(String, i64)>,
    pub(super) repository_only: bool,
    pub(super) saving: bool,
    pub(super) error: Option<String>,
}

impl TaskForm {
    pub(super) fn new(draft: Draft, editing: Option<usize>) -> Self {
        Self {
            values: vec![draft.repo, draft.title, draft.objective, draft.acceptance],
            field: 0,
            editing,
            record: None,
            repository_only: false,
            saving: false,
            error: None,
        }
    }

    pub(super) fn draft(&self) -> Draft {
        let [repo, title, objective, acceptance] = [
            self.values[0].clone(),
            self.values[1].clone(),
            self.values[2].clone(),
            self.values[3].clone(),
        ];
        Draft {
            repo,
            title,
            objective,
            acceptance,
        }
    }

    pub(super) fn input(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab | KeyCode::Down => self.field = (self.field + 1) % self.values.len(),
            KeyCode::BackTab | KeyCode::Up => {
                self.field = (self.field + self.values.len() - 1) % self.values.len()
            }
            KeyCode::Backspace => {
                self.values[self.field].pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.values[self.field].clear()
            }
            KeyCode::Enter if self.field == 2 || self.field == 3 => {
                self.values[self.field].push('\n')
            }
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
    pub(super) fn render(
        &self,
        frame: &mut ratatui::Frame,
        area: ratatui::layout::Rect,
        demo: bool,
        preview: &str,
    ) {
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
            .title(format!(
                "{} | {}",
                if demo { "Demo" } else { "Menda" },
                if self.repository_only {
                    "Register repository"
                } else if self.editing.is_some() {
                    "Edit Todo"
                } else {
                    "New Todo"
                }
            ))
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
        let heights = if self.repository_only {
            vec![3_u16]
        } else if self.values.len() == 4 {
            let objective = (fields.height.saturating_sub(6) / 2).max(5);
            vec![
                3,
                3,
                objective,
                fields.height.saturating_sub(6 + objective).max(5),
            ]
        } else {
            let objective = (fields.height.saturating_sub(9) / 2).max(3);
            vec![
                3,
                3,
                objective,
                fields.height.saturating_sub(9 + objective).max(3),
                3,
            ]
        };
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
            Paragraph::new(self.error.as_deref().unwrap_or(preview)).wrap(Wrap { trim: false }),
            message,
        );
        frame.render_widget(
            Paragraph::new("Tab: next | Shift-Tab: back | Ctrl-S: save | Esc: discard")
                .wrap(Wrap { trim: false }),
            help,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    #[test]
    fn normal_four_field_form_renders_without_a_legacy_base_field() {
        for (width, height) in [(80, 24), (110, 38)] {
            let form = TaskForm::new(Draft::default(), None);
            let mut terminal =
                Terminal::new(TestBackend::new(width, height)).expect("test terminal");
            terminal
                .draw(|frame| {
                    form.render(
                        frame,
                        frame.area(),
                        false,
                        "Current branch is the Start default",
                    )
                })
                .expect("normal form");
            let text: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            for label in [
                "Repository path",
                "Title",
                "Objective",
                "Acceptance criteria",
            ] {
                assert!(text.contains(label), "{width}x{height}: missing {label}");
            }
            assert!(!text.contains("Base branch"));
        }
    }
}
