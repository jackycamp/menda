use super::atlas::{Camera, MAX_ZOOM, MIN_ZOOM};
use super::focus::Action;
use std::time::{Duration, Instant};

// Each step is one eighth of an octave at two octaves per second.
const STEP_TIME: Duration = Duration::from_micros(62_500);

#[derive(Clone, Copy)]
struct HeldZoom {
    direction: f64,
    pressed_at: Instant,
}

#[derive(Default)]
pub(super) struct Input {
    pub camera: Camera,
    tap_target: f64,
    held: Option<HeldZoom>,
    pub foreground: Option<[u8; 3]>,
    pub quit: bool,
    pub focus_actions: Vec<Action>,
    opening: bool,
}

impl Input {
    pub fn finish_open(&mut self) {
        self.opening = false;
    }

    fn stop_zoom(&mut self) {
        self.held = None;
        self.tap_target = self.camera.zoom;
    }

    fn destination(&self) -> f64 {
        match self.held {
            Some(key) if key.direction > 0.0 => MAX_ZOOM,
            Some(_) => MIN_ZOOM,
            None => self.tap_target,
        }
    }

    pub fn moving(&self) -> bool {
        self.camera.zoom != self.destination()
    }

    pub fn advance(&mut self, elapsed: Duration) {
        let destination = self.destination();
        // Two octaves per second. A delayed frame must not jump across a band.
        let step = elapsed.as_secs_f64().min(1.0 / 30.0) / STEP_TIME.as_secs_f64();
        self.camera.zoom = destination.clamp(self.camera.zoom - step, self.camera.zoom + step);
    }

    fn press_zoom(&mut self, dir: f64, pressed_at: Option<Instant>) {
        // Distinct Kitty taps accumulate even if the camera is still catching up.
        // Legacy repeats and a reversal during a hold start at the visible zoom.
        let base = if pressed_at.is_some() && self.held.is_none() {
            self.tap_target
        } else {
            self.camera.zoom
        };
        self.tap_target = (base + dir).clamp(MIN_ZOOM, MAX_ZOOM);
        self.held = pressed_at.map(|pressed_at| HeldZoom {
            direction: dir,
            pressed_at,
        });
    }

    fn release_zoom(&mut self, dir: f64, released_at: Instant) {
        if let Some(key) = self.held
            && key.direction == dir
        {
            self.held = None;
            if released_at.duration_since(key.pressed_at) >= STEP_TIME {
                self.tap_target = self.camera.zoom;
            }
        }
    }
}

impl vte::Perform for Input {
    fn print(&mut self, key: char) {
        if self.opening && key != 'q' {
            return;
        }
        match key {
            'q' => self.quit = true,
            'o' => {
                self.focus_actions.push(Action::Open(self.camera));
                self.opening = true;
                self.stop_zoom();
            }
            '+' | '=' => self.press_zoom(1.0, None),
            '-' => self.press_zoom(-1.0, None),
            'h' => self.camera.pan(-1.0, 0.0),
            'l' => self.camera.pan(1.0, 0.0),
            'j' => self.camera.pan(0.0, 1.0),
            'k' => self.camera.pan(0.0, -1.0),
            _ => {}
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            3 => self.quit = true,
            13 => self.focus_actions.push(Action::Enter(self.camera)),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        key: char,
    ) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        let mut fields = params.iter();
        let code = fields
            .next()
            .and_then(|field| field.first())
            .copied()
            .unwrap_or(0);
        let modifiers = fields.next().unwrap_or(&[]);
        let event = modifiers.get(1).copied().unwrap_or(1);
        if key == 'O' {
            // Focus loss can prevent the corresponding key release from arriving.
            self.stop_zoom();
        } else if key == 'u' {
            if matches!(code, 13 | 27) {
                if event == 1 {
                    let action = if code == 13 {
                        Action::Enter(self.camera)
                    } else {
                        Action::Back
                    };
                    self.focus_actions.push(action);
                }
                return;
            }
            let Some(key) = char::from_u32(u32::from(code)) else {
                return;
            };
            let direction = match key {
                '+' | '=' => Some(1.0),
                '-' => Some(-1.0),
                _ => None,
            };
            if key == 'o' && event != 1 {
                return;
            }
            if let Some(dir) = direction {
                if self.opening {
                    return;
                }
                match event {
                    1 => self.press_zoom(dir, Some(Instant::now())),
                    3 => self.release_zoom(dir, Instant::now()),
                    _ => {} // The animation clock drives held movement.
                }
            } else if event != 3 {
                let flags = modifiers.first().copied().unwrap_or(1).saturating_sub(1);
                if key == 'c' && flags & 4 != 0 {
                    self.quit = true;
                } else {
                    self.print(key);
                }
            }
        } else if event != 3 {
            match key {
                'A' => self.print('k'),
                'B' => self.print('j'),
                'C' => self.print('l'),
                'D' => self.print('h'),
                _ => {}
            }
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        if let [b"10", value] = params
            && let Some(rgb) = parse_rgb(value)
        {
            self.foreground = Some(rgb);
        }
    }
}

fn parse_rgb(value: &[u8]) -> Option<[u8; 3]> {
    let rgb = std::str::from_utf8(value).ok()?.strip_prefix("rgb:")?;
    let mut parts = rgb.split('/');
    let mut color = [0; 3];
    for channel in &mut color {
        let part = parts.next()?;
        if !(1..=4).contains(&part.len()) || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(part, 16).ok()?;
        let max = (1 << (4 * part.len())) - 1;
        *channel = ((255 * value + max / 2) / max) as u8;
    }
    parts.next().is_none().then_some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_key_freezes_navigation_until_the_launch_attempt_finishes() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        parser.advance(&mut input, b"l\x1b[111;1:1ul+\x1b[61;1:1u\r\x1b[27;1:1u");
        let [Action::Open(hit), Action::Enter(_), Action::Back] = input.focus_actions.as_slice()
        else {
            panic!("expected open, confirm and back");
        };
        assert_eq!(hit.x, input.camera.x);
        assert_eq!(hit.x, 0.5);
        assert!(!input.moving());
        input.finish_open();
        parser.advance(&mut input, b"l");
        assert_eq!(input.camera.x, 1.0);
    }

    #[test]
    fn combined_focus_keys_keep_event_order_and_enter_camera() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        parser.advance(&mut input, b"\x1b[13;1:1u\x1b[");
        parser.advance(
            &mut input,
            b"D\x1b[13;1:2u\x1b[13;1:3u\r\x1b[27;1:2u\x1b[27;1:3u\x1b[27;1:1u",
        );
        let [Action::Enter(first), Action::Enter(second), Action::Back] =
            input.focus_actions.as_slice()
        else {
            panic!("expected exactly two presses and one back");
        };
        assert_eq!((first.x, second.x, input.camera.x), (0.0, -0.5, -0.5));
    }

    #[test]
    fn color_reply_and_keys_can_share_or_split_reads() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        parser.advance(&mut input, b"+\x1b]10;rgb:f/");
        parser.advance(&mut input, b"80/0000\x1b\\\x1b[D");
        assert_eq!(input.foreground, Some([255, 128, 0]));
        assert_eq!(input.tap_target, 1.0);
        assert!(input.camera.x < 0.0);
        parser.advance(&mut input, b"\x1b]10;qqqq\x07");
        assert!(!input.quit);
    }
    #[test]
    fn tap_finishes_one_step_and_held_release_stops_at_current_scale() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        parser.advance(&mut input, b"\x1b[61;2:1u\x1b[61;1:3u");
        let frame = Duration::from_millis(16);
        input.advance(frame);
        assert!(input.camera.zoom > 0.0 && input.camera.zoom < 1.0);
        for _ in 0..5 {
            input.advance(frame);
        }
        assert_eq!(input.camera.zoom, 1.0);
        assert!(!input.moving());
        parser.advance(&mut input, b"\x1b[43;1:1u");
        for _ in 0..20 {
            input.advance(frame);
        }
        let peak = input.camera.zoom;
        assert!(peak > 2.0);
        parser.advance(&mut input, b"\x1b[45;1:1u\x1b[43;1:3u");
        for _ in 0..8 {
            input.advance(frame);
        }
        assert!(input.camera.zoom < peak);
        let released_at = input.held.unwrap().pressed_at + frame * 8;
        input.release_zoom(-1.0, released_at);
        assert!(!input.moving());
        parser.advance(&mut input, b"\x1b[43u\x1b[O\x1b[1;1:3D");
        assert!(!input.moving());
        assert_eq!(input.camera.x, 0.0);
        parser.advance(&mut input, b"\x1b[99;5u");
        assert!(input.quit);
    }

    #[test]
    fn distinct_taps_preserve_their_destinations_while_animating() {
        let plus = b"\x1b[61;2:1u\x1b[61;1:3u";
        let minus = b"\x1b[45;1:1u\x1b[45;1:3u";
        let frame = Duration::from_millis(16);
        for second_frame in [Duration::ZERO, frame] {
            for (second_tap, expected) in [(plus.as_slice(), 2.0), (minus.as_slice(), 0.0)] {
                let mut input = Input::default();
                let mut parser = vte::Parser::<64>::new_with_size();
                parser.advance(&mut input, plus);
                input.advance(second_frame);
                parser.advance(&mut input, second_tap);
                for _ in 0..10 {
                    input.advance(frame);
                }
                assert_eq!(input.camera.zoom, expected);
                assert!(!input.moving());
            }
        }
    }

    #[test]
    fn outward_hold_at_a_limit_discards_pending_inward_taps_on_release() {
        let now = Instant::now();
        for (limit, outward) in [(MAX_ZOOM, 1.0), (MIN_ZOOM, -1.0)] {
            let mut input = Input {
                camera: Camera {
                    zoom: limit,
                    ..Camera::default()
                },
                tap_target: limit,
                ..Input::default()
            };
            for _ in 0..3 {
                input.press_zoom(-outward, Some(now));
                input.release_zoom(-outward, now);
            }
            assert_eq!(input.tap_target, limit - 3.0 * outward);
            input.press_zoom(outward, Some(now));
            assert!(!input.moving());
            // The event loop does not tick the camera while it is at the limit.
            input.release_zoom(outward, now + Duration::from_secs(1));
            assert!(!input.moving());
            input.advance(STEP_TIME);
            assert_eq!(input.camera.zoom, limit);
        }
    }

    #[test]
    fn repeated_plain_keys_have_at_most_one_step_left_after_release() {
        let mut input = Input::default();
        let mut parser = vte::Parser::<64>::new_with_size();
        parser.advance(&mut input, b"++++++++++++++++");
        assert_eq!(input.tap_target, 1.0);
        input.advance(Duration::from_millis(16));
        parser.advance(&mut input, b"----");
        assert_eq!(input.tap_target, input.camera.zoom - 1.0);
    }
}
