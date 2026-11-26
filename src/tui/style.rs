//! Terminal-default colors with restrained emphasis shared by every TUI screen.
use ratatui::style::{Modifier, Style};

pub(super) const NORMAL: Style = Style::new().remove_modifier(Modifier::all());
pub(super) const MUTED: Style = NORMAL.add_modifier(Modifier::DIM);
pub(super) const EMPHASIS: Style = NORMAL.add_modifier(Modifier::BOLD);
