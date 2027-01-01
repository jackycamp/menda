//! Keyboard modes for a focused agent. Editors handle their own shortcuts.

use std::time::Duration;

use eframe::egui::{Event, Key, Modifiers};

/// A lone j must reach the prompt even if the user stops typing.
const JK_WINDOW: Duration = Duration::from_millis(200);

enum Mode {
    Insert,
    WaitingForK { deadline: f64 },
    Normal,
    WaitingForD { deadline: f64 },
}

pub(super) struct AgentKeys {
    mode: Mode,
    command_timeout: Duration,
}

impl AgentKeys {
    pub(super) fn new(command_timeout: Duration) -> Self {
        Self {
            mode: Mode::Insert,
            command_timeout,
        }
    }

    pub(super) fn normal(&self) -> bool {
        matches!(self.mode, Mode::Normal | Mode::WaitingForD { .. })
    }

    pub(super) fn remaining(&self, now: f64) -> Option<Duration> {
        match self.mode {
            Mode::WaitingForK { deadline } => Some(Duration::from_secs_f64(deadline - now)),
            _ => None,
        }
    }

    /// Return any text owed to the original terminal before focus changes.
    pub(super) fn cancel_prefix(&mut self) -> Option<String> {
        match self.mode {
            Mode::WaitingForK { .. } => {
                self.mode = Mode::Insert;
                Some("j".into())
            }
            Mode::WaitingForD { .. } => {
                self.mode = Mode::Normal;
                None
            }
            _ => None,
        }
    }

    /// Keep events for the agent in order. Return true when wd dismisses the panel.
    pub(super) fn filter(&mut self, events: &mut Vec<Event>, now: f64) -> bool {
        let mut input = std::mem::take(events).into_iter().peekable();
        if matches!(self.mode, Mode::WaitingForK { deadline } | Mode::WaitingForD { deadline } if now >= deadline)
        {
            events.extend(self.cancel_prefix().map(Event::Text));
        }
        while let Some(event) = input.next() {
            if !matches!(
                event,
                Event::Key { pressed: true, .. }
                    | Event::Text(_)
                    | Event::Paste(_)
                    | Event::Ime(_)
                    | Event::Copy
                    | Event::Cut
                    | Event::WindowFocused(false)
            ) {
                events.push(event);
                continue;
            }

            let letter = plain_letter(&event, input.peek());
            match (&self.mode, letter) {
                (Mode::WaitingForK { .. }, Some(Key::K)) => {
                    self.mode = Mode::Normal;
                    input.next();
                    continue;
                }
                (Mode::WaitingForD { .. }, Some(Key::D)) => return true,
                _ => events.extend(self.cancel_prefix().map(Event::Text)),
            }
            match (&self.mode, letter) {
                (Mode::Insert, Some(Key::J)) => {
                    self.mode = Mode::WaitingForK {
                        deadline: now + JK_WINDOW.as_secs_f64(),
                    };
                    input.next();
                }
                (Mode::Normal, Some(Key::W)) => {
                    self.mode = Mode::WaitingForD {
                        deadline: now + self.command_timeout.as_secs_f64(),
                    };
                    input.next();
                }
                (Mode::Normal, Some(Key::I)) => {
                    self.mode = Mode::Insert;
                    input.next();
                }
                (Mode::Normal, _) if blocked_in_normal(&event) => {}
                _ => events.push(event),
            }
        }
        false
    }
}

// egui-winit sends the character immediately after the key. Require both so that
// paste, input methods, held keys and uppercase letters cannot enter a command.
fn plain_letter(event: &Event, next: Option<&Event>) -> Option<Key> {
    let Event::Key {
        key,
        modifiers,
        repeat: false,
        ..
    } = event
    else {
        return None;
    };
    let Some(Event::Text(text)) = next else {
        return None;
    };
    (modifiers.matches_exact(Modifiers::NONE)
        && text.len() == 1
        && text.as_bytes()[0].is_ascii_lowercase()
        && Key::from_name(text) == Some(*key))
    .then_some(*key)
}

// Esc and modified shortcuts still reach the agent. Plain keys are commands.
fn blocked_in_normal(event: &Event) -> bool {
    match event {
        Event::Text(_) => true,
        Event::Key { key, modifiers, .. } => {
            *key != Key::Escape && !modifiers.ctrl && !modifiers.mac_cmd && !modifiers.alt
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tests::support::typed;

    #[test]
    fn repeated_and_modified_keys_and_ime_commits_cannot_complete_jk() {
        let mut held = typed("k");
        let mut modified = typed("k");
        if let Event::Key { repeat, .. } = &mut held[0] {
            *repeat = true;
        }
        if let Event::Key { modifiers, .. } = &mut modified[0] {
            *modifiers = Modifiers::ALT;
        }
        let commit = vec![Event::Ime(eframe::egui::ImeEvent::Commit("k".into()))];
        for mut events in [held, modified, commit] {
            let mut keys = AgentKeys::new(Duration::from_secs(1));
            keys.filter(&mut typed("j"), 0.0);
            let mut expected = vec![Event::Text("j".into())];
            expected.extend(events.clone());
            assert!(!keys.filter(&mut events, 0.1));
            assert_eq!(events, expected);
            assert!(!keys.normal());
        }
    }
}
