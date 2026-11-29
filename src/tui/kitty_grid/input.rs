use super::atlas::{Camera, MAX_ZOOM, MIN_ZOOM};
use super::focus::Action;
use crate::ipc::Operation;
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
    pub saved: bool,
    pub repo_hint: String,
    form: Option<Form>,
    deletion: Option<Deletion>,
    pub draft: Option<Operation>,
    pub minimap_hidden: bool,
}

enum Deletion {
    Confirm { title: String, request: Operation },
    Pending,
}

struct Form {
    kind: FormKind,
    values: Vec<String>,
    field: usize,
    message: Option<String>,
    pending: bool,
}

enum FormKind {
    Project(super::scene::Cell),
    Task { project: String, project_id: String },
}

impl Form {
    fn new(kind: FormKind, values: Vec<String>) -> Self {
        Self {
            kind,
            values,
            field: 0,
            message: None,
            pending: false,
        }
    }

    fn next(&mut self) {
        self.field = (self.field + 1) % self.values.len();
        self.message = None;
    }

    fn fields(&self) -> [&'static str; 2] {
        match self.kind {
            FormKind::Project(_) => ["Repository", "Name"],
            FormKind::Task { .. } => ["Title", "Summary"],
        }
    }
}

impl Input {
    pub fn editing(&self) -> bool {
        self.form.is_some()
    }

    pub fn confirm_deletion(&mut self, title: String, id: String, revision: i64) {
        self.deletion = Some(Deletion::Confirm {
            title,
            request: Operation::DeleteTodo {
                id,
                expected_revision: revision,
            },
        });
    }

    pub fn finish_deletion(&mut self) -> bool {
        self.deletion.take().is_some()
    }

    pub fn deletion_notice(&self) -> Option<String> {
        Some(match self.deletion.as_ref()? {
            Deletion::Confirm { title, .. } => {
                format!("Delete task? y confirm  Esc cancel | {title}")
            }
            Deletion::Pending => "Deleting task...".into(),
        })
    }

    fn deletion_key(&mut self, key: char) {
        if !matches!(self.deletion, Some(Deletion::Confirm { .. })) {
            return;
        }
        match key {
            'n' | '\x1b' => self.deletion = None,
            'y' => {
                if let Some(Deletion::Confirm { request, .. }) =
                    self.deletion.replace(Deletion::Pending)
                {
                    self.draft = Some(request);
                }
            }
            _ => {}
        }
    }

    pub fn form_notice(&self) -> Option<String> {
        let form = self.form.as_ref()?;
        if form.pending {
            return Some("Saving...".into());
        }
        let heading = match &form.kind {
            FormKind::Project(_) => "New project".to_owned(),
            FormKind::Task { project, .. } => format!("New task in {project}"),
        };
        let label = form.fields()[form.field];
        let value = &form.values[form.field];
        Some(match &form.message {
            Some(message) => format!("{message}  |  {label}: {value}_"),
            None => format!("{heading} / {label}: {value}_  |  Tab next  Ctrl-S save  Esc cancel"),
        })
    }

    pub fn project_form(&mut self, cell: super::scene::Cell) {
        self.form = Some(Form::new(
            FormKind::Project(cell),
            vec![self.repo_hint.clone(), String::new()],
        ));
    }

    pub fn task_form(&mut self, project: String, project_id: String) {
        self.stop_zoom();
        self.form = Some(Form::new(
            FormKind::Task {
                project,
                project_id,
            },
            vec![String::new(); 2],
        ));
    }

    pub fn saved(&mut self) {
        self.form = None;
    }

    pub fn save_failed(&mut self, message: String) {
        if let Some(form) = &mut self.form {
            form.pending = false;
            form.message = Some(message);
        }
    }

    fn submit(&mut self) {
        let Some(form) = self.form.as_mut().filter(|form| !form.pending) else {
            return;
        };
        if let Some(field) = form.values.iter().position(|value| value.trim().is_empty()) {
            form.field = field;
            form.message = Some("Fill in this field".into());
            return;
        }
        let first = form.values[0].trim();
        let second = form.values[1].trim();
        self.draft = Some(match &form.kind {
            FormKind::Project(hex) => {
                if !std::path::Path::new(first).is_absolute() {
                    form.field = 0;
                    form.message = Some("Use an absolute repository path".into());
                    return;
                }
                Operation::RegisterProject {
                    repo_path: first.into(),
                    name: Some(second.into()),
                    hex: Some(*hex),
                }
            }
            FormKind::Task { project_id, .. } => Operation::CreateTerritoryTask {
                project_id: project_id.clone(),
                title: first.into(),
                objective: second.into(),
                hex: None,
            },
        });
        form.pending = true;
    }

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
        if self.deletion.is_some() {
            self.deletion_key(key);
            return;
        }
        if let Some(form) = &mut self.form {
            if key == '\x7f' {
                self.execute(127);
                return;
            }
            if !form.pending && !key.is_control() && form.values[form.field].len() < 4096 {
                form.values[form.field].push(key);
                form.message = None;
            }
            return;
        }
        if self.opening && key != 'q' {
            return;
        }
        match key {
            'q' => self.quit = true,
            'o' | 'O' if key == 'o' || self.saved => {
                self.focus_actions.push(if key == 'o' {
                    Action::Open(self.camera)
                } else {
                    Action::StartSession(self.camera)
                });
                self.opening = true;
                self.stop_zoom();
            }
            'n' if self.saved => {
                self.stop_zoom();
                self.focus_actions.push(Action::NewTask(self.camera));
            }
            'd' if self.saved => {
                self.stop_zoom();
                self.opening = true;
                self.focus_actions.push(Action::DeleteTask(self.camera));
            }
            't' if self.saved => self.focus_actions.push(Action::NextProject),
            'm' if self.saved => self.minimap_hidden = !self.minimap_hidden,
            'p' if self.saved => {
                self.stop_zoom();
                self.focus_actions.push(Action::NewProject(self.camera));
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
        if self.deletion.is_some() {
            if byte == 3 {
                self.quit = true;
            }
            return;
        }
        if let Some(form) = &mut self.form {
            if form.pending && byte != 3 {
                return;
            }
            match byte {
                3 => self.quit = true,
                9 | 13 => form.next(),
                8 | 127 => {
                    form.values[form.field].pop();
                }
                21 => form.values[form.field].clear(),
                19 => self.submit(),
                _ => {}
            }
            return;
        }
        match byte {
            3 => self.quit = true,
            9 if self.saved => self.focus_actions.push(Action::NextTask),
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
            let flags = modifiers.first().copied().unwrap_or(1).saturating_sub(1);
            if self.deletion.is_some() {
                if event == 1 {
                    match (code, flags) {
                        (99, flags) if flags & 4 != 0 => self.quit = true,
                        (27, _) => self.deletion_key('\x1b'),
                        (110, 0) => self.deletion_key('n'),
                        (121, 0) => self.deletion_key('y'),
                        _ => {}
                    }
                }
                return;
            }
            if self.form.is_some() {
                if event == 3 {
                    return;
                }
                match (code, flags & 4) {
                    (27, _) if event == 1 && !self.form.as_ref().is_some_and(|f| f.pending) => {
                        self.form = None
                    }
                    (127, _) => self.execute(127),
                    (9 | 13, _) if event == 1 => self.execute(9),
                    (115, 4) if event == 1 => self.submit(),
                    (117, 4) => self.execute(21),
                    (99, 4) => self.quit = true,
                    // Key reports still in flight from map mode can include
                    // Kitty's private-use codes for Shift and other modifiers.
                    (_, 0) if !matches!(code, 0xe000..=0xf8ff) => {
                        if let Some(ch) = char::from_u32(u32::from(code)) {
                            self.print(if flags & 1 != 0 {
                                ch.to_ascii_uppercase()
                            } else {
                                ch
                            });
                        }
                    }
                    _ => {}
                }
                return;
            }
            if code == 9 && self.saved {
                if event == 1 {
                    self.execute(9);
                }
                return;
            }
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
            let Some(mut key) = char::from_u32(u32::from(code)) else {
                return;
            };
            if key == 'o' && flags & 1 != 0 {
                key = 'O';
            }
            let direction = match key {
                '+' | '=' => Some(1.0),
                '-' => Some(-1.0),
                _ => None,
            };
            if matches!(key, 'o' | 'O' | 'n' | 'p' | 'm' | 't' | 'd') && event != 1 {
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
                if key == 'c' && flags & 4 != 0 {
                    self.quit = true;
                } else {
                    self.print(key);
                }
            }
        } else if event != 3 && self.form.is_none() {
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
    fn deletion_requires_an_unmodified_press_and_keeps_the_confirmed_target() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input::default();
        input.confirm_deletion("A task".into(), "task-id".into(), 2);
        parser.advance(&mut input, b"\r\x1b[121;5:1u\x1b[121;1:2u\x1b[121;1:3u");
        assert!(input.draft.is_none());
        parser.advance(&mut input, b"\x1b[27u");
        assert!(input.deletion_notice().is_none());
        input.confirm_deletion("A task".into(), "task-id".into(), 2);
        parser.advance(&mut input, b"\x1b[121;1:1u");
        assert_eq!(
            input.draft.take(),
            Some(Operation::DeleteTodo {
                id: "task-id".into(),
                expected_revision: 2,
            })
        );
        parser.advance(&mut input, b"y\x1b[27u");
        assert!(input.draft.is_none());
        assert_eq!(input.deletion_notice().as_deref(), Some("Deleting task..."));
    }

    #[test]
    fn form_discards_kitty_modifier_reports_and_keeps_terminal_text() {
        let mut parser = vte::Parser::<64>::new_with_size();
        let mut input = Input {
            saved: true,
            repo_hint: "/tmp/work".into(),
            ..Input::default()
        };
        input.project_form((-2, 1));
        parser.advance(&mut input, b"\t\x1b[57441;2:1u");
        parser.advance(&mut input, "Noli & Café!\x7f".as_bytes());
        parser.advance(
            &mut input,
            b"\x1b[57441;1:3u\x1b[57447;2:1u\x1b[57447;1:3u\x1b[115;5u",
        );
        assert_eq!(
            input.draft,
            Some(Operation::RegisterProject {
                repo_path: "/tmp/work".into(),
                name: Some("Noli & Café".into()),
                hex: Some((-2, 1)),
            })
        );
    }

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
