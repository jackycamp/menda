//! Task menu key bindings.

use eframe::egui::{Event, Key};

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

#[derive(Default)]
pub(in crate::ui) struct MenuKeys {
    tab_steps: Vec<TabStep>,
}

impl MenuKeys {
    pub(in crate::ui) fn clear(&mut self) {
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
        std::mem::take(&mut self.tab_steps)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Modifiers;

    use super::*;

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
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
        let mut keys = MenuKeys::default();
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
