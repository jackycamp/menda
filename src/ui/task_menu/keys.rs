//! Task menu key bindings.

use std::time::Duration;

use eframe::egui::{Event, Key, Modifiers};

use crate::core::agent::Provider;
use crate::core::geom::HexCell;
use crate::core::task::ManualStatus;
use crate::ui::keys::AllowedModifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum MenuKeyAction {
    OpenAgent(Provider),
    RenameTask,
    AddTask,
    SetStatus(Option<ManualStatus>),
}

struct SingleKey {
    key: Key,
    action: MenuKeyAction,
}

const SINGLE_KEYS: [SingleKey; 1] = [SingleKey {
    key: Key::A,
    action: MenuKeyAction::AddTask,
}];

struct KeySequence {
    prefix: Key,
    second: Key,
    action: MenuKeyAction,
}

const fn sequence(prefix: Key, second: Key, action: MenuKeyAction) -> KeySequence {
    KeySequence {
        prefix,
        second,
        action,
    }
}

const fn set_status(second: Key, status: Option<ManualStatus>) -> KeySequence {
    sequence(Key::S, second, MenuKeyAction::SetStatus(status))
}

const SEQUENCES: [KeySequence; 11] = [
    sequence(Key::C, Key::C, MenuKeyAction::OpenAgent(Provider::Claude)),
    sequence(Key::C, Key::X, MenuKeyAction::OpenAgent(Provider::Codex)),
    sequence(Key::R, Key::N, MenuKeyAction::RenameTask),
    set_status(Key::A, None),
    set_status(Key::I, Some(ManualStatus::Idle)),
    set_status(Key::R, Some(ManualStatus::Running)),
    set_status(Key::W, Some(ManualStatus::Waiting)),
    set_status(Key::B, Some(ManualStatus::Blocked)),
    set_status(Key::F, Some(ManualStatus::Failed)),
    set_status(Key::C, Some(ManualStatus::Completed)),
    set_status(Key::S, Some(ManualStatus::Stopped)),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum TabStep {
    Next,
    Previous,
}

fn tab_step(event: &Event) -> Option<TabStep> {
    let &Event::Key {
        key: Key::Tab,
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
}

impl MenuKeys {
    pub(in crate::ui) fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            wait: None,
        }
    }

    pub(in crate::ui) fn cancel_wait(&mut self) {
        self.wait = None;
    }

    pub(in crate::ui) fn take_tab_steps(&mut self, events: &mut Vec<Event>) -> Vec<TabStep> {
        let mut steps = Vec::new();
        events.retain(|event| {
            let step = tab_step(event);
            steps.extend(step);
            step.is_none()
        });
        if !steps.is_empty() {
            self.cancel_wait();
        }
        steps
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
    use std::collections::HashSet;

    use super::*;
    use crate::ui::map;

    #[test]
    fn each_key_has_one_binding_in_the_map_and_the_task_menu() {
        let map_keys: HashSet<Key> = map::bound_keys().collect();
        let mut alone = map_keys.clone();
        for key in SINGLE_KEYS
            .iter()
            .map(|single| single.key)
            .chain([Key::Tab])
        {
            assert!(alone.insert(key), "{key:?} is bound twice");
        }
        for KeySequence { prefix, .. } in &SEQUENCES {
            assert!(
                !alone.contains(prefix),
                "{prefix:?} is bound alone and as a prefix"
            );
        }
        let mut sequences = HashSet::new();
        for KeySequence { prefix, second, .. } in &SEQUENCES {
            assert!(
                sequences.insert((prefix, second)),
                "{prefix:?} {second:?} is bound twice"
            );
            assert!(
                !map_keys.contains(second),
                "{second:?} is a map key and follows {prefix:?}"
            );
        }
    }

    #[test]
    fn holding_c_does_not_complete_c_c() {
        let first = Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let held = Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let mut keys = MenuKeys::new(Duration::from_secs(1));
        assert_eq!(keys.take_action((0, 0), &mut vec![first], 1.0), None);
        for time in [1.1, 1.2] {
            assert_eq!(
                keys.take_action((0, 0), &mut vec![held.clone()], time),
                None
            );
        }
    }

    #[test]
    fn s_then_a_letter_sets_a_status_and_a_alone_still_adds_a_task() {
        let press = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut keys = MenuKeys::new(Duration::from_secs(1));
        for (second, status) in [
            (Key::A, None),
            (Key::I, Some(ManualStatus::Idle)),
            (Key::R, Some(ManualStatus::Running)),
            (Key::W, Some(ManualStatus::Waiting)),
            (Key::B, Some(ManualStatus::Blocked)),
            (Key::F, Some(ManualStatus::Failed)),
            (Key::C, Some(ManualStatus::Completed)),
            (Key::S, Some(ManualStatus::Stopped)),
        ] {
            assert_eq!(
                keys.take_action((0, 0), &mut vec![press(Key::S), press(second)], 1.0),
                Some(MenuKeyAction::SetStatus(status)),
                "s {second:?}"
            );
        }
        assert_eq!(
            keys.take_action((0, 0), &mut vec![press(Key::S)], 2.0),
            None
        );
        assert_eq!(
            keys.take_action((0, 0), &mut vec![press(Key::A)], 3.5),
            Some(MenuKeyAction::AddTask),
            "a after the wait ends"
        );
    }
}
