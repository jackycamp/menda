//! Keys -> bytes or scroll lines, dropped files -> pasted paths.

use alacritty_terminal::term::TermMode;
use eframe::egui::{DroppedFile, Event, Key, Modifiers};

pub(super) fn is_copy(event: &Event, modifiers: Modifiers) -> bool {
    match event {
        // Keep plain Ctrl+C available for interruption, including with a selection.
        Event::Copy => !(modifiers.ctrl && !modifiers.shift && !modifiers.mac_cmd),
        Event::Key {
            key: Key::C,
            pressed: true,
            modifiers,
            ..
        } => !modifiers.alt && (modifiers.mac_cmd || (modifiers.ctrl && modifiers.shift)),
        _ => false,
    }
}

/// A positive count moves the view up into the history, as `Scroll::Delta` does.
pub(super) fn scroll_lines(event: &Event, screen_lines: usize) -> Option<i32> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    if !plain_ctrl(*modifiers) {
        return None;
    }
    let half = (screen_lines / 2).max(1) as i32;
    match key {
        Key::K => Some(1),
        Key::J => Some(-1),
        Key::U => Some(half),
        Key::D => Some(-half),
        _ => None,
    }
}

pub(super) fn encode(event: &Event, mode: TermMode, modifiers: Modifiers) -> Option<Vec<u8>> {
    // egui-winit translates Linux Ctrl+C and Ctrl+X into clipboard events
    // without their own modifiers. Do not interrupt for an ordinary copy key.
    let terminal_control = cfg!(target_os = "linux") && plain_ctrl(modifiers);
    match event {
        Event::Copy if terminal_control => Some(vec![0x03]),
        Event::Cut if terminal_control => Some(vec![0x18]),
        Event::Text(text) | Event::Ime(eframe::egui::ImeEvent::Commit(text)) => {
            Some(text.as_bytes().to_vec())
        }
        Event::Paste(text) => Some(paste(text, mode)),
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => key_bytes(*key, *modifiers, mode),
        _ => None,
    }
}

fn plain_ctrl(modifiers: Modifiers) -> bool {
    modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd
}

pub(super) fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Embedded ESC could terminate the paste or turn clipboard text into a command.
        let safe = text.replace(['\x1b', '\0'], "");
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

pub(super) fn key_bytes(key: Key, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    if mods.mac_cmd {
        return None;
    }
    let cursor = match key {
        Key::ArrowUp => Some('A'),
        Key::ArrowDown => Some('B'),
        Key::ArrowRight => Some('C'),
        Key::ArrowLeft => Some('D'),
        Key::Home => Some('H'),
        Key::End => Some('F'),
        _ => None,
    };
    if let Some(code) = cursor {
        let modifier = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
        let sequence = if modifier != 1 {
            format!("\x1b[1;{modifier}{code}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{code}")
        } else {
            format!("\x1b[{code}")
        };
        return Some(sequence.into_bytes());
    }
    let sequence = match key {
        // Native agent composers use Ctrl+J (LF) to insert a newline.
        Key::Enter if (mods.ctrl || mods.shift) && !mods.alt => "\n",
        Key::Enter => "\r",
        Key::Tab if mods.shift => "\x1b[Z",
        Key::Tab => "\t",
        Key::Backspace => "\x7f",
        Key::Escape => "\x1b",
        Key::Insert => "\x1b[2~",
        Key::Delete => "\x1b[3~",
        Key::PageUp => "\x1b[5~",
        Key::PageDown => "\x1b[6~",
        Key::Space if mods.ctrl => "\0",
        key if mods.ctrl => {
            let name = key.name().as_bytes();
            let control = match name {
                [letter @ b'A'..=b'Z'] => letter - b'A' + 1,
                b"[" => 0x1b,
                b"\\" => 0x1c,
                b"]" => 0x1d,
                _ => return None,
            };
            return Some(vec![control]);
        }
        _ => return None,
    };
    let mut bytes = Vec::new();
    if mods.alt {
        bytes.push(0x1b);
    }
    bytes.extend_from_slice(sequence.as_bytes());
    Some(bytes)
}

pub(super) fn dropped_paths(files: &[DroppedFile]) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let mut text = String::new();
    for file in files {
        let path = file.path.as_ref()?;
        let value = path.to_str()?;
        // A control character could submit input when bracketed paste is disabled.
        if !path.is_absolute() || value.chars().any(char::is_control) {
            return None;
        }
        text.push('\'');
        text.push_str(&value.replace('\'', "'\\''"));
        text.push_str("' ");
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_shortcuts_do_not_claim_plain_control_c() {
        let command = Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::NONE
        };
        for modifiers in [Modifiers::NONE, command, Modifiers::CTRL | Modifiers::SHIFT] {
            assert!(is_copy(&Event::Copy, modifiers));
        }
        assert!(!is_copy(&Event::Copy, Modifiers::CTRL));
        for (modifiers, copy) in [
            (Modifiers::CTRL, false),
            (command, true),
            (Modifiers::CTRL | Modifiers::SHIFT, true),
        ] {
            let event = Event::Key {
                key: Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            assert_eq!(is_copy(&event, modifiers), copy);
        }
    }

    #[test]
    fn only_plain_control_scroll_keys_move_the_view() {
        let press = |key, modifiers, repeat| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        };
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        for (modifiers, repeat) in [(Modifiers::CTRL, false), (ctrl, true)] {
            for (key, lines) in [(Key::K, 1), (Key::J, -1), (Key::U, 12), (Key::D, -12)] {
                assert_eq!(
                    scroll_lines(&press(key, modifiers, repeat), 25),
                    Some(lines)
                );
            }
        }
        for (key, modifiers) in [
            (Key::J, Modifiers::CTRL | Modifiers::SHIFT),
            (Key::K, Modifiers::CTRL | Modifiers::ALT),
            (
                Key::U,
                Modifiers {
                    mac_cmd: true,
                    ..ctrl
                },
            ),
            (Key::J, Modifiers::NONE),
            (Key::C, Modifiers::CTRL),
        ] {
            assert_eq!(scroll_lines(&press(key, modifiers, false), 25), None);
        }
    }

    #[test]
    fn only_unmodified_linux_ctrl_clipboard_events_send_control_bytes() {
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };
        for (event, byte) in [(Event::Copy, 0x03), (Event::Cut, 0x18)] {
            let expected = cfg!(target_os = "linux").then_some(vec![byte]);
            assert_eq!(encode(&event, TermMode::empty(), ctrl), expected);
            for modifiers in [
                Modifiers::NONE,
                Modifiers {
                    shift: true,
                    ..ctrl
                },
                Modifiers { alt: true, ..ctrl },
                Modifiers {
                    mac_cmd: true,
                    ..ctrl
                },
                Modifiers {
                    mac_cmd: true,
                    command: true,
                    ..Modifiers::NONE
                },
            ] {
                assert!(encode(&event, TermMode::empty(), modifiers).is_none());
            }
        }
    }

    #[test]
    fn paste_preserves_multiple_lines_without_sending_an_embedded_escape() {
        assert_eq!(
            paste("one\ntwo\x1b[201~", TermMode::BRACKETED_PASTE),
            b"\x1b[200~one\ntwo[201~\x1b[201~"
        );
    }

    #[test]
    fn input_uses_modes_and_keeps_stop_key_for_the_child() {
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR).as_deref(),
            Some(b"\x1bOA".as_slice())
        );
        assert_eq!(
            key_bytes(Key::C, Modifiers::CTRL, TermMode::empty()).as_deref(),
            Some(b"\x03".as_slice())
        );
    }

    #[test]
    fn modified_enter_inserts_a_newline_and_plain_enter_submits() {
        for modifiers in [
            Modifiers::CTRL,
            Modifiers::SHIFT,
            Modifiers::CTRL | Modifiers::SHIFT,
        ] {
            assert_eq!(
                key_bytes(Key::Enter, modifiers, TermMode::empty()).as_deref(),
                Some(b"\n".as_slice())
            );
        }
        assert_eq!(
            key_bytes(Key::Enter, Modifiers::NONE, TermMode::empty()).as_deref(),
            Some(b"\r".as_slice())
        );
        assert_eq!(
            key_bytes(Key::Enter, Modifiers::ALT, TermMode::empty()).as_deref(),
            Some(b"\x1b\r".as_slice())
        );
    }

    #[test]
    fn paths_keep_spaces_quotes_unicode_and_multiple_files_literal() {
        let files: Vec<_> = [
            "/tmp/a b.png",
            "/tmp/Jack's café.txt",
            "/tmp/$(touch marker).txt",
        ]
        .into_iter()
        .map(|path| DroppedFile {
            path: Some(path.into()),
            ..Default::default()
        })
        .collect();
        assert_eq!(
            dropped_paths(&files).as_deref(),
            Some("'/tmp/a b.png' '/tmp/Jack'\\''s café.txt' '/tmp/$(touch marker).txt' ")
        );
    }

    #[test]
    fn unsupported_paths_do_not_produce_partial_or_executable_input() {
        assert_eq!(dropped_paths(&[]), None);
        for path in [
            "relative.txt",
            "/tmp/new\nline",
            "/tmp/escape\x1b",
            "/tmp/return\r",
        ] {
            let files = [
                DroppedFile {
                    path: Some("/tmp/valid".into()),
                    ..Default::default()
                },
                DroppedFile {
                    path: Some(path.into()),
                    ..Default::default()
                },
            ];
            assert_eq!(dropped_paths(&files), None);
        }
        assert_eq!(dropped_paths(&[DroppedFile::default()]), None);
    }
}
