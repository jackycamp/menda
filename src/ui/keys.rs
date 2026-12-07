//! Key matching that the map and the task menu share.

use eframe::egui::Modifiers;

#[derive(Clone, Copy)]
pub(super) enum AllowedModifiers {
    None,
    ShiftOrAlt,
}

impl AllowedModifiers {
    pub(super) fn accepts(self, modifiers: Modifiers) -> bool {
        match self {
            Self::None => modifiers.matches_exact(Modifiers::NONE),
            Self::ShiftOrAlt => modifiers.matches_logically(Modifiers::NONE),
        }
    }
}
