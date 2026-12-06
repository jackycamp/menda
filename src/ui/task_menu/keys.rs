//! Task menu key bindings.

use std::time::Duration;

use eframe::egui::{Event, Key, Modifiers};

use crate::core::agent::Provider;
use crate::core::geom::HexCell;
use crate::ui::map::AllowedModifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum MenuKeyAction {
    OpenAgent(Provider),
    RenameTask,
    AddTask,
}

pub(in crate::ui) struct SingleKey {
    pub(in crate::ui) key: Key,
    action: MenuKeyAction,
}

pub(in crate::ui) const SINGLE_KEYS: [SingleKey; 1] = [SingleKey {
    key: Key::A,
    action: MenuKeyAction::AddTask,
}];

pub(in crate::ui) struct KeySequence {
    pub(in crate::ui) prefix: Key,
    pub(in crate::ui) second: Key,
    action: MenuKeyAction,
}

const fn sequence(prefix: Key, second: Key, action: MenuKeyAction) -> KeySequence {
    KeySequence {
        prefix,
        second,
        action,
    }
}

pub(in crate::ui) const SEQUENCES: [KeySequence; 3] = [
    sequence(Key::C, Key::C, MenuKeyAction::OpenAgent(Provider::Claude)),
    sequence(Key::C, Key::X, MenuKeyAction::OpenAgent(Provider::Codex)),
    sequence(Key::R, Key::N, MenuKeyAction::RenameTask),
];

pub(in crate::ui) const TAB_KEY: Key = Key::Tab;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum TabStep {
    Next,
    Previous,
}

fn tab_step(event: &Event) -> Option<TabStep> {
    let &Event::Key {
        key: TAB_KEY,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    // Off macOS, egui sets `command` together with `ctrl`, so only `mac_cmd` marks the Command key.
    let ctrl = modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd;
    ctrl.then_some(if modifiers.shift {
        TabStep::Previous
    } else {
        TabStep::Next
    })
}

struct PrefixWait {
    prefix: Key,
    cell: HexCell,
    started_at: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuPress {
    Ignored,
    Consumed,
    Action(MenuKeyAction),
}

pub(in crate::ui) struct MenuKeys {
    timeout: Duration,
    wait: Option<PrefixWait>,
    tab_steps: Vec<TabStep>,
}

impl MenuKeys {
    pub(in crate::ui) fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            wait: None,
            tab_steps: Vec::new(),
        }
    }

    pub(in crate::ui) fn clear(&mut self) {
        self.wait = None;
        self.tab_steps.clear();
    }

    pub(in crate::ui) fn take_tab_keys(&mut self, events: &mut Vec<Event>) {
        events.retain(|event| {
            let step = tab_step(event);
            self.tab_steps.extend(step);
            step.is_none()
        });
    }

    pub(in crate::ui) fn take_tab_steps(&mut self) -> Vec<TabStep> {
        if !self.tab_steps.is_empty() {
            self.wait = None;
        }
        std::mem::take(&mut self.tab_steps)
    }

    // Events after the action stay in the input, so a form or a terminal that the action opens receives them.
    pub(in crate::ui) fn take_action(
        &mut self,
        cell: HexCell,
        events: &mut Vec<Event>,
        input_time: f64,
    ) -> Option<MenuKeyAction> {
        let timeout = self.timeout.as_secs_f64();
        self.wait = self
            .wait
            .take()
            .filter(|wait| wait.cell == cell && input_time - wait.started_at < timeout);
        let mut index = 0;
        while let Some(event) = events.get(index) {
            let &Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                index += 1;
                continue;
            };
            let press = self.press(key, repeat, modifiers, cell, input_time);
            if press == MenuPress::Ignored {
                // A later menu key must not act before the map or the host handles this press.
                return None;
            }
            events.remove(index);
            if matches!(events.get(index), Some(Event::Text(_))) {
                events.remove(index);
            }
            if let MenuPress::Action(action) = press {
                return Some(action);
            }
        }
        None
    }

    fn press(
        &mut self,
        key: Key,
        repeat: bool,
        modifiers: Modifiers,
        cell: HexCell,
        input_time: f64,
    ) -> MenuPress {
        let unmodified_first_press = !repeat && AllowedModifiers::None.accepts(modifiers);
        if let Some(wait) = self.wait.take() {
            if key == Key::Escape && AllowedModifiers::ShiftOrAlt.accepts(modifiers) {
                return MenuPress::Consumed;
            }
            if unmodified_first_press
                && let Some(sequence) = SEQUENCES
                    .iter()
                    .find(|sequence| sequence.prefix == wait.prefix && sequence.second == key)
            {
                return MenuPress::Action(sequence.action);
            }
        }
        if !unmodified_first_press {
            return MenuPress::Ignored;
        }
        if SEQUENCES.iter().any(|sequence| sequence.prefix == key) {
            self.wait = Some(PrefixWait {
                prefix: key,
                cell,
                started_at: input_time,
            });
            return MenuPress::Consumed;
        }
        SINGLE_KEYS
            .iter()
            .find(|single| single.key == key)
            .map_or(MenuPress::Ignored, |single| {
                MenuPress::Action(single.action)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_millis(1500);
    const CELL: HexCell = (0, 0);

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    fn down(key_pressed: Key) -> Event {
        key(key_pressed, true, Modifiers::NONE)
    }

    fn typed(key_pressed: Key, text: &str) -> [Event; 2] {
        [down(key_pressed), Event::Text(text.into())]
    }

    fn take(
        keys: &mut MenuKeys,
        events: impl Into<Vec<Event>>,
        input_time: f64,
    ) -> (Option<MenuKeyAction>, Vec<Event>) {
        let mut events = events.into();
        let action = keys.take_action(CELL, &mut events, input_time);
        (action, events)
    }

    #[test]
    fn each_binding_returns_its_action_and_removes_its_presses_and_text() {
        for single in &SINGLE_KEYS {
            let mut keys = MenuKeys::new(TIMEOUT);
            let later = [down(Key::Enter)];
            let events = [typed(single.key, "k").as_slice(), &later].concat();
            assert_eq!(
                take(&mut keys, events, 1.0),
                (Some(single.action), later.to_vec()),
                "{:?}",
                single.key
            );
        }
        for sequence in &SEQUENCES {
            let mut keys = MenuKeys::new(TIMEOUT);
            let later = [down(Key::Enter), Event::Text("x".into())];
            let events = [
                typed(sequence.prefix, "p").as_slice(),
                &typed(sequence.second, "s"),
                &later,
            ]
            .concat();
            assert_eq!(
                take(&mut keys, events, 1.0),
                (Some(sequence.action), later.to_vec()),
                "{:?} {:?}",
                sequence.prefix,
                sequence.second
            );
        }

        let mut keys = MenuKeys::new(TIMEOUT);
        let seconds = [typed(Key::X, "x"), typed(Key::N, "n")].concat();
        assert_eq!(take(&mut keys, seconds.clone(), 1.0), (None, seconds));
    }

    #[test]
    fn a_wait_lasts_until_the_timeout() {
        let mut keys = MenuKeys::new(TIMEOUT);
        assert_eq!(
            take(&mut keys, typed(Key::C, "c"), 10.0),
            (None, Vec::new())
        );
        assert_eq!(
            take(&mut keys, [down(Key::X)], 11.499),
            (Some(MenuKeyAction::OpenAgent(Provider::Codex)), Vec::new())
        );

        take(&mut keys, [down(Key::C)], 20.0);
        assert_eq!(
            take(&mut keys, [down(Key::C)], 21.5),
            (None, Vec::new()),
            "the late c starts a new wait"
        );
        assert_eq!(
            take(&mut keys, [down(Key::C)], 21.6).0,
            Some(MenuKeyAction::OpenAgent(Provider::Claude))
        );
    }

    #[test]
    fn modified_or_repeated_presses_neither_start_nor_complete_a_sequence() {
        let repeat = Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        for second in [
            repeat,
            key(Key::C, true, Modifiers::SHIFT),
            key(Key::C, true, Modifiers::ALT),
            key(Key::C, true, Modifiers::CTRL),
            key(Key::C, true, mac_cmd),
        ] {
            let mut keys = MenuKeys::new(TIMEOUT);
            take(&mut keys, [down(Key::C)], 1.0);
            assert_eq!(
                take(&mut keys, [second.clone()], 1.1),
                (None, vec![second.clone()])
            );
            assert_eq!(
                take(&mut keys, [down(Key::X)], 1.2),
                (None, vec![down(Key::X)]),
                "{second:?} cancels the wait"
            );

            assert_eq!(take(&mut keys, [second.clone()], 2.0).0, None);
            assert_eq!(
                take(&mut keys, [down(Key::C)], 2.1),
                (None, Vec::new()),
                "{second:?} does not start a wait"
            );
        }
    }

    #[test]
    fn another_press_cancels_the_wait_and_is_then_handled() {
        let mut keys = MenuKeys::new(TIMEOUT);
        let events = [typed(Key::C, "c"), typed(Key::L, "l")].concat();
        assert_eq!(
            take(&mut keys, events, 1.0),
            (None, typed(Key::L, "l").to_vec())
        );
        assert_eq!(take(&mut keys, [down(Key::C)], 1.1), (None, Vec::new()));

        let mut keys = MenuKeys::new(TIMEOUT);
        let events = [down(Key::C), down(Key::R), down(Key::N)];
        assert_eq!(
            take(&mut keys, events, 1.0),
            (Some(MenuKeyAction::RenameTask), Vec::new())
        );
        let events = [down(Key::C), down(Key::A)];
        assert_eq!(
            take(&mut keys, events, 2.0),
            (Some(MenuKeyAction::AddTask), Vec::new())
        );
    }

    #[test]
    fn the_first_press_that_is_not_a_menu_key_ends_the_scan() {
        let mut keys = MenuKeys::new(TIMEOUT);
        let events = [[down(Key::L)].as_slice(), &typed(Key::A, "a")].concat();
        assert_eq!(take(&mut keys, events.clone(), 1.0), (None, events));

        let release = key(Key::L, false, Modifiers::NONE);
        let events = [[release].as_slice(), &typed(Key::A, "a")].concat();
        assert_eq!(
            take(&mut keys, events, 2.0).0,
            Some(MenuKeyAction::AddTask),
            "a release does not end the scan"
        );
    }

    #[test]
    fn escape_cancels_only_a_live_wait() {
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT] {
            let escape = key(Key::Escape, true, modifiers);
            let mut keys = MenuKeys::new(TIMEOUT);
            take(&mut keys, [down(Key::C)], 1.0);
            assert_eq!(take(&mut keys, [escape.clone()], 1.1), (None, Vec::new()));
            assert_eq!(
                take(&mut keys, [down(Key::X)], 1.2),
                (None, vec![down(Key::X)])
            );
            assert_eq!(
                take(&mut keys, [escape.clone()], 1.3),
                (None, vec![escape]),
                "Escape without a wait closes the menu"
            );
        }
    }

    #[test]
    fn a_new_cell_or_a_tab_step_cancels_the_wait() {
        let mut keys = MenuKeys::new(TIMEOUT);
        take(&mut keys, [down(Key::C)], 1.0);
        let mut events = vec![down(Key::C)];
        assert_eq!(keys.take_action((1, 0), &mut events, 1.1), None);
        assert!(events.is_empty(), "the c starts a wait on the new cell");

        let mut keys = MenuKeys::new(TIMEOUT);
        take(&mut keys, [down(Key::C)], 1.0);
        assert!(keys.take_tab_steps().is_empty());
        assert_eq!(
            take(&mut keys, [down(Key::C)], 1.1).0,
            Some(MenuKeyAction::OpenAgent(Provider::Claude)),
            "no tab step keeps the wait"
        );
        take(&mut keys, [down(Key::C)], 2.0);
        keys.take_tab_keys(&mut vec![key(Key::Tab, true, Modifiers::CTRL)]);
        assert_eq!(keys.take_tab_steps(), [TabStep::Next]);
        assert_eq!(
            take(&mut keys, [down(Key::X)], 2.1),
            (None, vec![down(Key::X)])
        );
    }

    #[test]
    fn only_ctrl_tab_presses_step_the_tabs() {
        let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        let linux_ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        for (modifiers, expected) in [
            (Modifiers::CTRL, Some(TabStep::Next)),
            (linux_ctrl, Some(TabStep::Next)),
            (Modifiers::CTRL | Modifiers::SHIFT, Some(TabStep::Previous)),
            (linux_ctrl | Modifiers::SHIFT, Some(TabStep::Previous)),
            (Modifiers::NONE, None),
            (Modifiers::SHIFT, None),
            (mac_cmd, None),
            (mac_cmd | Modifiers::SHIFT, None),
            (mac_cmd | Modifiers::CTRL, None),
            (Modifiers::CTRL | Modifiers::ALT, None),
        ] {
            assert_eq!(
                tab_step(&key(Key::Tab, true, modifiers)),
                expected,
                "{modifiers:?}"
            );
        }
        assert_eq!(tab_step(&key(Key::Tab, false, Modifiers::CTRL)), None);
        assert_eq!(tab_step(&key(Key::Q, true, Modifiers::CTRL)), None);
    }

    #[test]
    fn take_tab_keys_removes_only_ctrl_tab_presses() {
        let mut keys = MenuKeys::new(TIMEOUT);
        let release = key(Key::Tab, false, Modifiers::CTRL);
        let plain_tab = key(Key::Tab, true, Modifiers::NONE);
        let mut events = vec![
            key(Key::Tab, true, Modifiers::CTRL),
            release.clone(),
            plain_tab.clone(),
            key(Key::Tab, true, Modifiers::CTRL | Modifiers::SHIFT),
        ];
        keys.take_tab_keys(&mut events);
        assert_eq!(events, [release, plain_tab]);
        assert_eq!(keys.take_tab_steps(), [TabStep::Next, TabStep::Previous]);
        assert!(keys.take_tab_steps().is_empty());
    }
}
