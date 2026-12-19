//! Map key bindings.

use eframe::egui::{Event, Key, Modifiers};

use crate::ui::keys::AllowedModifiers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Zoom {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskOrder {
    Opened,
    Created,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskStep {
    Older,
    Newer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MapAction {
    Move(Direction),
    Zoom(Zoom),
    Open,
    Step(TaskOrder, TaskStep),
}

struct Binding {
    key: Key,
    allowed: AllowedModifiers,
    action: MapAction,
}

const fn no_modifiers(key: Key, action: MapAction) -> Binding {
    Binding {
        key,
        allowed: AllowedModifiers::None,
        action,
    }
}

const fn shift_or_alt(key: Key, action: MapAction) -> Binding {
    Binding {
        key,
        allowed: AllowedModifiers::ShiftOrAlt,
        action,
    }
}

// Escape is not bound: the host closes the panel or the terminal with it.
const BINDINGS: [Binding; 16] = [
    no_modifiers(Key::H, MapAction::Move(Direction::Left)),
    no_modifiers(Key::J, MapAction::Move(Direction::Down)),
    no_modifiers(Key::K, MapAction::Move(Direction::Up)),
    no_modifiers(Key::L, MapAction::Move(Direction::Right)),
    no_modifiers(Key::ArrowLeft, MapAction::Move(Direction::Left)),
    no_modifiers(Key::ArrowDown, MapAction::Move(Direction::Down)),
    no_modifiers(Key::ArrowUp, MapAction::Move(Direction::Up)),
    no_modifiers(Key::ArrowRight, MapAction::Move(Direction::Right)),
    no_modifiers(Key::Enter, MapAction::Open),
    shift_or_alt(Key::Plus, MapAction::Zoom(Zoom::In)),
    shift_or_alt(Key::Equals, MapAction::Zoom(Zoom::In)),
    shift_or_alt(Key::Minus, MapAction::Zoom(Zoom::Out)),
    shift_or_alt(
        Key::OpenBracket,
        MapAction::Step(TaskOrder::Opened, TaskStep::Older),
    ),
    shift_or_alt(
        Key::CloseBracket,
        MapAction::Step(TaskOrder::Opened, TaskStep::Newer),
    ),
    shift_or_alt(
        Key::OpenCurlyBracket,
        MapAction::Step(TaskOrder::Created, TaskStep::Older),
    ),
    shift_or_alt(
        Key::CloseCurlyBracket,
        MapAction::Step(TaskOrder::Created, TaskStep::Newer),
    ),
];

fn action(key: Key, modifiers: Modifiers) -> Option<MapAction> {
    BINDINGS
        .iter()
        .find(|binding| binding.key == key && binding.allowed.accepts(modifiers))
        .map(|binding| binding.action)
}

pub(super) fn take_actions(events: &mut Vec<Event>) -> Vec<MapAction> {
    let mut actions = Vec::new();
    events.retain(|event| {
        let &Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return true;
        };
        let Some(found) = action(key, modifiers) else {
            return true;
        };
        actions.push(found);
        false
    });
    actions
}

#[cfg(test)]
pub(in crate::ui) fn bound_keys() -> impl Iterator<Item = Key> {
    BINDINGS.iter().map(|binding| binding.key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn letters_arrows_and_enter_need_no_modifiers() {
        let cases = [
            (Key::H, MapAction::Move(Direction::Left)),
            (Key::J, MapAction::Move(Direction::Down)),
            (Key::K, MapAction::Move(Direction::Up)),
            (Key::L, MapAction::Move(Direction::Right)),
            (Key::ArrowLeft, MapAction::Move(Direction::Left)),
            (Key::ArrowDown, MapAction::Move(Direction::Down)),
            (Key::ArrowUp, MapAction::Move(Direction::Up)),
            (Key::ArrowRight, MapAction::Move(Direction::Right)),
            (Key::Enter, MapAction::Open),
        ];
        let mac_command = Modifiers::MAC_CMD | Modifiers::COMMAND;
        for (key, expected) in cases {
            assert_eq!(action(key, Modifiers::NONE), Some(expected), "{key:?}");
            for modifiers in [
                Modifiers::SHIFT,
                Modifiers::ALT,
                Modifiers::CTRL,
                Modifiers::COMMAND,
                mac_command,
            ] {
                assert_eq!(action(key, modifiers), None, "{key:?} with {modifiers:?}");
            }
        }
    }

    #[test]
    fn symbols_allow_shift_and_alt_but_not_ctrl_or_command() {
        let cases = [
            (Key::Plus, MapAction::Zoom(Zoom::In)),
            (Key::Equals, MapAction::Zoom(Zoom::In)),
            (Key::Minus, MapAction::Zoom(Zoom::Out)),
            (
                Key::OpenBracket,
                MapAction::Step(TaskOrder::Opened, TaskStep::Older),
            ),
            (
                Key::CloseBracket,
                MapAction::Step(TaskOrder::Opened, TaskStep::Newer),
            ),
            (
                Key::OpenCurlyBracket,
                MapAction::Step(TaskOrder::Created, TaskStep::Older),
            ),
            (
                Key::CloseCurlyBracket,
                MapAction::Step(TaskOrder::Created, TaskStep::Newer),
            ),
        ];
        for (key, expected) in cases {
            for modifiers in [
                Modifiers::NONE,
                Modifiers::SHIFT,
                Modifiers::ALT,
                Modifiers::SHIFT | Modifiers::ALT,
            ] {
                assert_eq!(
                    action(key, modifiers),
                    Some(expected),
                    "{key:?} with {modifiers:?}"
                );
            }
            for modifiers in [
                Modifiers::CTRL,
                Modifiers::COMMAND,
                Modifiers::MAC_CMD | Modifiers::COMMAND,
                Modifiers::CTRL | Modifiers::SHIFT,
            ] {
                assert_eq!(action(key, modifiers), None, "{key:?} with {modifiers:?}");
            }
        }
    }

    #[test]
    fn take_actions_removes_only_bound_presses_in_order() {
        let repeat = Event::Key {
            key: Key::L,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let release = Event::Key {
            key: Key::J,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut events = vec![
            press(Key::K, Modifiers::NONE),
            Event::Text("k".into()),
            press(Key::Escape, Modifiers::NONE),
            repeat,
            press(Key::A, Modifiers::NONE),
            release.clone(),
            press(Key::L, Modifiers::COMMAND),
            press(Key::Plus, Modifiers::SHIFT),
            press(Key::Minus, Modifiers::COMMAND),
            press(Key::Enter, Modifiers::NONE),
        ];
        let actions = take_actions(&mut events);
        assert_eq!(
            actions,
            [
                MapAction::Move(Direction::Up),
                MapAction::Move(Direction::Right),
                MapAction::Zoom(Zoom::In),
                MapAction::Open,
            ]
        );
        assert_eq!(
            events,
            [
                Event::Text("k".into()),
                press(Key::Escape, Modifiers::NONE),
                press(Key::A, Modifiers::NONE),
                release,
                press(Key::L, Modifiers::COMMAND),
                press(Key::Minus, Modifiers::COMMAND),
            ]
        );
    }

    #[test]
    fn each_key_has_one_binding() {
        for (index, binding) in BINDINGS.iter().enumerate() {
            assert!(
                BINDINGS[index + 1..]
                    .iter()
                    .all(|other| other.key != binding.key),
                "{:?} is bound twice",
                binding.key
            );
        }
    }
}
