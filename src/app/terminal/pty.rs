//! A native terminal whose lifetime is independent of its egui panel.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, mpsc};

use super::io::{Io, Message};
use super::scroll::{self, ScrollAccumulator};
use super::selection::SelectionInput;
use super::{files, keys};
use alacritty_terminal::event::{self, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term, TermMode, cell::Flags};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use anyhow::{Context, Result};
use eframe::egui::{self, Color32, FontId, Rect, Ui, vec2};

const TEXT: Color32 = Color32::from_rgb(223, 227, 221);
const BG: Color32 = Color32::BLACK;
const SELECTION_BG: Color32 = Color32::from_rgb(49, 73, 98);
const ANSI: [u32; 16] = [
    0x182121, 0xf27875, 0x95c58b, 0xeac784, 0x83a8df, 0xc19bd8, 0x8bc9c3, 0xdfe3dd, 0x617174,
    0xff9a96, 0xb9dea9, 0xffdda3, 0xa2c8fd, 0xe2b6f3, 0xaef1ec, 0xf7faf3,
];

#[cfg(test)]
#[path = "interaction_tests.rs"]
mod interaction_tests;

#[cfg(test)]
#[path = "selection_tests.rs"]
mod selection_tests;

#[derive(Clone)]
struct Listener {
    ctx: egui::Context,
    events: mpsc::Sender<event::Event>,
}

impl EventListener for Listener {
    fn send_event(&self, event: event::Event) {
        if !matches!(event, event::Event::Wakeup | event::Event::MouseCursorDirty) {
            let _ = self.events.send(event);
        }
        self.ctx.request_repaint();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    cols: u16,
    rows: u16,
    width: u16,
    height: u16,
}

impl Size {
    fn point_at(self, pointer: egui::Pos2, rect: Rect, step: egui::Vec2) -> Point {
        let column = ((pointer.x - rect.left()) / step.x)
            .floor()
            .clamp(0.0, f32::from(self.cols - 1)) as usize;
        let row = ((pointer.y - rect.top()) / step.y)
            .floor()
            .clamp(0.0, f32::from(self.rows - 1)) as i32;
        Point::new(Line(row), Column(column))
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        self.rows.into()
    }
    fn columns(&self) -> usize {
        self.cols.into()
    }
}

impl From<Size> for WindowSize {
    fn from(size: Size) -> Self {
        Self {
            num_lines: size.rows,
            num_cols: size.cols,
            cell_width: size.width,
            cell_height: size.height,
        }
    }
}

pub(super) struct Terminal {
    grid: Arc<FairMutex<Term<Listener>>>,
    io: Option<Io>,
    events: mpsc::Receiver<event::Event>,
    size: Size,
    exit_code: Option<i32>,
    ended: bool,
    input_id: Option<egui::Id>,
    scroll: ScrollAccumulator,
    selection_input: SelectionInput,
}

impl Terminal {
    #[cfg(test)]
    pub fn start(
        ctx: &egui::Context,
        program: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Result<Self> {
        Self::start_tracked(ctx, program, args, cwd, None)
    }
    pub fn start_tracked(
        ctx: &egui::Context,
        program: String,
        args: Vec<String>,
        cwd: &Path,
        session: Option<super::launch::InteractiveSession>,
    ) -> Result<Self> {
        let size = Size {
            cols: 90,
            rows: 25,
            width: 8,
            height: 16,
        };
        let cwd = cwd
            .to_str()
            .context("terminal workspace path is not UTF-8")?;
        // Alacritty's own chdir ignores errors. Require chdir to succeed before
        // replacing this shell with the agent. All paths and arguments stay literal.
        let mut shell_args = vec![
            "-c".into(),
            "cd \"$1\" || exit 125; shift; exec \"$@\"".into(),
            "menda-terminal".into(),
            cwd.into(),
            program,
        ];
        shell_args.extend(args);
        let mut options = tty::Options {
            shell: Some(tty::Shell::new("/bin/sh".into(), shell_args)),
            env: HashMap::from([
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
                ("TERM_PROGRAM".into(), "Menda".into()),
            ]),
            ..Default::default()
        };
        if let Some(session) = &session {
            if let Some(mailbox) = &session.mailbox {
                options
                    .env
                    .insert(crate::ipc::mailbox::KEY_ENV.into(), mailbox.key.clone());
                options.env.insert(
                    crate::ipc::mailbox::MAILBOX_ENV.into(),
                    mailbox
                        .path()
                        .to_str()
                        .context("Mailbox path is not UTF-8.")?
                        .into(),
                );
            }
            options.env.insert(
                crate::core::task_report::EXECUTION_ID_ENV.into(),
                session.id.clone(),
            );
            options.env.insert(
                crate::core::task_report::SOCKET_ENV.into(),
                session
                    .paths
                    .socket()
                    .to_str()
                    .context("Socket path is not UTF-8.")?
                    .into(),
            );
        }
        let (send, events) = mpsc::channel();
        let listener = Listener {
            ctx: ctx.clone(),
            events: send,
        };
        let grid = Arc::new(FairMutex::new(Term::new(
            term::Config {
                scrolling_history: 1000,
                ..Default::default()
            },
            &size,
            listener.clone(),
        )));
        let io = Io::start(&options, size.into(), Arc::clone(&grid), listener, session)
            .context("opening the agent terminal")?;
        Ok(Self {
            grid,
            io: Some(io),
            events,
            size,
            exit_code: None,
            ended: false,
            input_id: None,
            scroll: ScrollAccumulator::default(),
            selection_input: SelectionInput::default(),
        })
    }

    pub fn update(&mut self) {
        let finished = self.io.as_ref().is_some_and(Io::finished);
        if finished {
            self.io.take();
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                event::Event::PtyWrite(text) => self.write(text.into_bytes()),
                event::Event::TextAreaSizeRequest(reply) => {
                    self.write(reply(self.size.into()).into_bytes())
                }
                event::Event::ColorRequest(index, reply) => {
                    let color = if index < term::color::COUNT {
                        self.grid.lock().colors()[index].map_or_else(|| indexed(index), from_rgb)
                    } else {
                        TEXT
                    };
                    self.write(
                        reply(Rgb {
                            r: color.r(),
                            g: color.g(),
                            b: color.b(),
                        })
                        .into_bytes(),
                    );
                }
                event::Event::ClipboardLoad(_, reply) => self.write(reply("").into_bytes()),
                event::Event::ChildExit(code) => self.exit_code = Some(code),
                event::Event::Exit => self.ended = true,
                _ => {}
            }
        }
        if finished {
            self.ended = true;
        }
    }

    pub fn release_focus(&self, ctx: &egui::Context) {
        if let Some(id) = self.input_id {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn has_keyboard_focus(&self, ctx: &egui::Context) -> bool {
        !self.ended
            && self
                .input_id
                .is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

    pub fn exit_message(&self) -> String {
        self.exit_code.map_or_else(
            || "Agent exited".into(),
            |code| format!("Agent exited ({code})"),
        )
    }

    pub fn show(&mut self, ui: &mut Ui, take_focus: bool) {
        let font = FontId::monospace(13.0);
        let step = ui.fonts(|fonts| {
            vec2(
                fonts.glyph_width(&font, 'M').ceil(),
                fonts.row_height(&font).ceil(),
            )
        });
        let (area, painter) =
            ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        self.input_id = Some(area.id);
        let rect = area.rect.shrink(6.0);
        let pixels = ui.ctx().pixels_per_point();
        let size = Size {
            cols: (rect.width() / step.x).floor().max(2.0) as u16,
            rows: (rect.height() / step.y).floor().max(2.0) as u16,
            width: (step.x * pixels).round() as u16,
            height: (step.y * pixels).round() as u16,
        };
        if size != self.size && !self.ended {
            self.size = size;
            self.grid.lock().resize(size);
            if let Some(io) = &self.io {
                io.send(Message::Resize(size.into()));
            }
        }
        if take_focus || area.clicked() {
            area.request_focus();
        }
        // Finder can drop into an inactive window without a pointer position.
        // Response::has_focus also requires an active window, so use saved focus.
        let drop_target = area.contains_pointer()
            || (ui.memory(|memory| memory.has_focus(area.id))
                && ui.input(|input| input.pointer.hover_pos().is_none()));
        if drop_target && !self.ended {
            let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
            if let Some(text) = files::paths(&dropped) {
                area.request_focus();
                let mode = *self.grid.lock().mode();
                self.input(keys::paste(&text, mode), false);
            }
        }
        self.scroll_input(ui, &area, rect, step);
        self.selection_input
            .update(ui, &area, rect, step, &mut self.grid.lock());
        if area.has_focus() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    area.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
            let mode = *self.grid.lock().mode();
            let (events, modifiers) = ui.input(|input| (input.events.clone(), input.modifiers));
            for event in &events {
                if keys::is_copy(event, modifiers) {
                    if let Some(text) = self
                        .grid
                        .lock()
                        .selection_to_string()
                        .filter(|text| !text.is_empty())
                    {
                        ui.ctx().copy_text(text);
                    }
                } else if !self.ended
                    && let Some(bytes) = keys::encode(event, mode, modifiers)
                {
                    let submit = bytes == b"\r"
                        && matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        );
                    self.input(bytes, submit);
                }
            }
        }
        area.context_menu(|ui| {
            let text = self
                .grid
                .lock()
                .selection_to_string()
                .filter(|text| !text.is_empty());
            if ui
                .add_enabled(text.is_some(), egui::Button::new("Copy"))
                .clicked()
            {
                if let Some(text) = text {
                    ui.ctx().copy_text(text);
                }
                ui.close_menu();
                area.request_focus();
            }
        });
        painter.rect_filled(area.rect, 6.0, BG);
        let painter = painter.with_clip_rect(rect);
        let (cells, cursor) = self.visible_cells();
        for data in cells {
            let at = rect.min + vec2(data.col as f32 * step.x, data.row as f32 * step.y);
            let width = if data.wide { 2.0 * step.x } else { step.x };
            let fg = if data.dim {
                data.fg.gamma_multiply(0.66)
            } else {
                data.fg
            };
            if data.bg != BG {
                painter.rect_filled(Rect::from_min_size(at, vec2(width, step.y)), 0.0, data.bg);
            }
            if let Some(text) = data.text {
                painter.text(at, egui::Align2::LEFT_TOP, text, font.clone(), fg);
            }
            if data.underline {
                painter.hline(at.x..=at.x + width, at.y + step.y - 1.0, (1.0, fg));
            }
        }
        if let Some((col, row)) = cursor.filter(|_| !self.ended) {
            let at = rect.min + vec2(col as f32 * step.x, row as f32 * step.y);
            if rect.contains(at) {
                painter.vline(at.x + 1.0, at.y..=at.y + step.y, (1.5, TEXT));
            }
        }
    }

    fn scroll_input(&mut self, ui: &Ui, area: &egui::Response, rect: Rect, step: egui::Vec2) {
        if !area.hovered() {
            self.scroll = ScrollAccumulator::default();
            return;
        }
        let delta = ui.input(|input| input.raw_scroll_delta.y);
        let lines = self.scroll.lines(delta, step.y);
        if lines == 0 {
            return;
        }
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.shift || self.ended {
            self.grid.lock().scroll_display(Scroll::Delta(lines));
            return;
        }
        let mode = *self.grid.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let Some(pointer) = area.hover_pos() else {
                return;
            };
            let point = self.size.point_at(pointer, rect, step);
            self.write(scroll::mouse_wheel(lines, point, modifiers, mode));
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 {
                egui::Key::ArrowUp
            } else {
                egui::Key::ArrowDown
            };
            if let Some(bytes) = keys::key_bytes(key, egui::Modifiers::NONE, mode) {
                self.write(bytes.repeat(lines.unsigned_abs().min(64) as usize));
            }
        } else {
            self.grid.lock().scroll_display(Scroll::Delta(lines));
        }
    }

    fn visible_cells(&self) -> (Vec<Cell>, Option<(usize, i32)>) {
        let term = self.grid.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let render_cursor = content.cursor;
        let cursor = (render_cursor.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden
            && offset == 0)
            .then_some((render_cursor.point.column.0, render_cursor.point.line.0));
        let cells = content
            .display_iter
            .filter_map(|item| {
                let flags = item.flags;
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    return None;
                }
                let mut fg = resolve(item.fg, content.colors);
                let mut bg = resolve(item.bg, content.colors);
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let selected = content.selection.is_some_and(|selection| {
                    selection.contains_cell(&item, render_cursor.point, render_cursor.shape)
                });
                if selected {
                    fg = TEXT;
                    bg = SELECTION_BG;
                }
                let text = (!flags.contains(Flags::HIDDEN) && item.c != ' ').then(|| {
                    let mut text = item.c.to_string();
                    text.extend(item.zerowidth().into_iter().flatten());
                    text
                });
                let underline = flags.intersects(Flags::ALL_UNDERLINES);
                if text.is_none() && bg == BG && !underline {
                    return None;
                }
                Some(Cell {
                    col: item.point.column.0,
                    row: item.point.line.0 + offset,
                    text,
                    fg,
                    bg,
                    underline,
                    wide: flags.contains(Flags::WIDE_CHAR),
                    dim: !selected && flags.contains(Flags::DIM),
                })
            })
            .collect();
        (cells, cursor)
    }

    #[cfg(test)]
    pub fn test_text(&self) -> String {
        let term = self.grid.lock();
        let mut text = String::new();
        for data in term.grid().display_iter() {
            if data.point.column.0 == 0 {
                text.push('\n');
            }
            text.push(data.c);
        }
        text
    }

    fn input(&self, bytes: Vec<u8>, submit: bool) {
        if bytes.is_empty() {
            return;
        }
        {
            let mut term = self.grid.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        if let Some(io) = &self.io {
            io.send(if submit {
                Message::Submit(bytes, crate::core::execution::attention_time())
            } else {
                Message::Input(bytes)
            });
        }
    }

    fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty()
            && let Some(io) = &self.io
        {
            io.send(Message::Input(bytes));
        }
    }
}

struct Cell {
    col: usize,
    row: i32,
    text: Option<String>,
    fg: Color32,
    bg: Color32,
    underline: bool,
    wide: bool,
    dim: bool,
}

fn resolve(color: Color, colors: &term::color::Colors) -> Color32 {
    match color {
        Color::Spec(rgb) => from_rgb(rgb),
        Color::Named(NamedColor::DimForeground) => TEXT.gamma_multiply(0.66),
        Color::Named(color) => colors[color].map_or_else(|| indexed(color as usize), from_rgb),
        Color::Indexed(i) => {
            colors[usize::from(i)].map_or_else(|| indexed(usize::from(i)), from_rgb)
        }
    }
}

fn from_rgb(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}

fn indexed(index: usize) -> Color32 {
    match index {
        n @ 0..=15 => {
            let [_, r, g, b] = ANSI[n].to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
        n @ 16..=231 => {
            let n = n - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + 40 * v) as u8 };
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        n @ 232..=255 => Color32::from_gray((8 + 10 * (n - 232)) as u8),
        n if n == NamedColor::Background as usize => BG,
        _ => TEXT,
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use rustix::process::{Pid, getpgid, test_kill_process};

    use super::*;

    #[test]
    fn mouse_points_use_logical_cells_and_stay_inside_the_grid() {
        let size = Size {
            cols: 4,
            rows: 3,
            width: 16,
            height: 32,
        };
        let rect = Rect::from_min_size(egui::Pos2::new(10.0, 20.0), vec2(32.0, 48.0));
        let step = vec2(8.0, 16.0);
        for (pointer, expected) in [
            ((10.0, 20.0), Point::new(Line(0), Column(0))),
            ((17.9, 35.9), Point::new(Line(0), Column(0))),
            ((18.0, 36.0), Point::new(Line(1), Column(1))),
            ((41.9, 67.9), Point::new(Line(2), Column(3))),
            ((-4.0, -2.0), Point::new(Line(0), Column(0))),
            ((1000.0, 1000.0), Point::new(Line(2), Column(3))),
        ] {
            let pointer = egui::Pos2::from(pointer);
            assert_eq!(
                size.point_at(pointer, rect, step),
                expected,
                "pointer {pointer:?}"
            );
        }
    }

    fn shell(ctx: &egui::Context, workspace: &Path, script: &str) -> Terminal {
        Terminal::start(
            ctx,
            "/bin/sh".into(),
            vec!["-c".into(), script.into()],
            workspace,
        )
        .expect("start local PTY fixture")
    }

    fn wait_for(terminal: &mut Terminal, description: &str, done: impl Fn(&Terminal) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            terminal.update();
            if done(terminal) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {description}"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn pid(terminal: &Terminal) -> Pid {
        terminal.io.as_ref().expect("PTY worker").child
    }

    #[test]
    fn a_missing_workspace_never_runs_the_agent_in_the_inherited_directory() {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let marker = directory.path().join("agent-ran");
        let cwd = directory.path().join("removed-workspace");
        std::fs::create_dir(&cwd).expect("make a workspace");
        std::fs::remove_dir(&cwd).expect("remove the workspace before PTY launch");
        let ctx = egui::Context::default();
        let mut terminal = Terminal::start(
            &ctx,
            "/usr/bin/touch".into(),
            vec![marker.to_str().expect("fixture path").into()],
            &cwd,
        )
        .expect("start the checked launcher");
        wait_for(&mut terminal, "the checked launcher exit", Terminal::ended);
        assert_eq!(terminal.exit_code, Some(125));
        assert!(
            !marker.exists(),
            "the agent must not run after a failed chdir"
        );
    }

    #[test]
    fn dropping_the_terminal_reaps_a_child_that_ignores_hangup() {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            "trap '' HUP; printf 'LOCAL FIXTURE READY\n'; while IFS= read -r line; do :; done",
        );
        wait_for(&mut terminal, "local fixture startup", |terminal| {
            terminal.test_text().contains("LOCAL FIXTURE READY")
        });
        let child = pid(&terminal);
        drop(terminal);
        assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn closing_a_pty_drains_output_written_during_hangup() {
        const PROBE: &str = "MENDA_TEST_CLOSE_PTY_DRAIN";
        if std::env::var_os(PROBE).is_none() {
            let mut probe = Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    "app::terminal::pty::tests::closing_a_pty_drains_output_written_during_hangup",
                ])
                .env(PROBE, "1")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("start independent close probe");
            let deadline = Instant::now() + Duration::from_secs(8);
            while probe.try_wait().expect("close probe status").is_none() {
                if Instant::now() >= deadline {
                    probe.kill().expect("stop the test-owned close probe");
                    probe.wait().expect("reap close probe after deadline");
                    panic!("closing the full PTY did not reap its leader");
                }
                thread::sleep(Duration::from_millis(10));
            }
            let result = probe.wait_with_output().expect("read close probe");
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(
                result.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }

        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        // A foreground program can write a final screen during HUP handling.
        // On macOS, even KILL cannot finish until the master drains the full tty queue.
        let mut terminal = Terminal::start(
            &ctx,
            "python3".into(),
            vec![
                "-c".into(),
                "import os,signal; signal.signal(signal.SIGHUP, lambda *_: os.write(1,b'x'*1048576)); print('HANGUP FIXTURE READY',flush=True); signal.pause()".into(),
            ],
            directory.path(),
        )
        .expect("start the full PTY fixture");
        wait_for(&mut terminal, "full PTY fixture startup", |terminal| {
            terminal.test_text().contains("HANGUP FIXTURE READY")
        });
        let child = pid(&terminal);
        drop(terminal);
        assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
    }

    fn helper_is_alive(pid: Pid) -> bool {
        let output = Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.as_raw_nonzero().get().to_string()])
            .output()
            .expect("inspect the fixture helper state");
        let status = String::from_utf8_lossy(&output.stdout);
        let status = status.trim();
        !status.is_empty() && !status.starts_with('Z')
    }

    #[test]
    fn the_pty_stops_its_group_when_the_leader_exits_first() {
        for natural_exit in [false, true] {
            let directory = tempfile::tempdir().expect("private fixture workspace");
            let ctx = egui::Context::default();
            let mut terminal = shell(
                &ctx,
                directory.path(),
                r#"trap 'exit 0' HUP
(
    trap '' HUP
    : > helper-ready
    exec /bin/sleep 15
) &
helper=$!
while [ ! -f helper-ready ]; do /bin/sleep 0.01; done
printf '%s\n' "$helper" > helper-pid
printf 'HELPER READY\n'
while IFS= read -r line; do
    if [ "$line" = exit ]; then
        printf 'FINAL OUTPUT\n'
        exit 23
    fi
done"#,
            );
            wait_for(&mut terminal, "same-group helper startup", |terminal| {
                terminal.test_text().contains("HELPER READY")
            });
            let child = pid(&terminal);
            let helper = std::fs::read_to_string(directory.path().join("helper-pid"))
                .expect("helper PID file");
            let helper = Pid::from_raw(helper.trim().parse().expect("helper PID integer"))
                .expect("positive helper PID");
            assert_eq!(getpgid(Some(helper)).expect("helper group"), child);
            assert!(helper_is_alive(helper), "test helper must still be alive");
            if natural_exit {
                terminal.write(b"exit\r".to_vec());
                wait_for(&mut terminal, "natural exit and final output", |terminal| {
                    terminal.ended()
                        && terminal.exit_code == Some(23)
                        && terminal.test_text().contains("FINAL OUTPUT")
                });
                assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
            }
            drop(terminal);
            let deadline = Instant::now() + Duration::from_secs(2);
            while helper_is_alive(helper) {
                assert!(
                    Instant::now() < deadline,
                    "unreaped group member survived close"
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(test_kill_process(child), Err(rustix::io::Errno::SRCH));
        }
    }

    #[test]
    fn synchronized_output_becomes_visible_without_more_pty_bytes() {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            r"printf '\033[?2026hSYNC TIMEOUT TEXT\n'; while IFS= read -r line; do :; done",
        );
        wait_for(
            &mut terminal,
            "the synchronized output timeout",
            |terminal| terminal.test_text().contains("SYNC TIMEOUT TEXT"),
        );
        assert!(!terminal.ended(), "the process is still waiting for input");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_plain_linux_ctrl_copy_interrupts_the_focused_pty() {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        let mut terminal = shell(
            &ctx,
            directory.path(),
            r#"trap 'printf "LOCAL INTERRUPT\n"; exit 42' INT
stty -echo
printf 'LOCAL FIXTURE READY\n'
while IFS= read -r line; do printf 'REPLY:%s\n' "$line"; done"#,
        );
        wait_for(&mut terminal, "local fixture startup", |terminal| {
            terminal.test_text().contains("LOCAL FIXTURE READY")
        });
        let frame = |terminal: &mut Terminal, modifiers, events| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(680.0, 400.0))),
                    modifiers,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| terminal.show(ui, true));
                },
            );
        };
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        for modifiers in [
            egui::Modifiers::NONE,
            egui::Modifiers {
                shift: true,
                ..ctrl
            },
        ] {
            frame(
                &mut terminal,
                modifiers,
                vec![egui::Event::Copy, egui::Event::Cut],
            );
        }
        frame(
            &mut terminal,
            egui::Modifiers::NONE,
            vec![
                egui::Event::Text("still running".into()),
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        wait_for(
            &mut terminal,
            "input after clipboard commands",
            |terminal| terminal.test_text().contains("REPLY:still running"),
        );
        assert!(
            !terminal.ended(),
            "copy commands must not interrupt the child"
        );

        frame(&mut terminal, ctrl, vec![egui::Event::Copy]);
        wait_for(&mut terminal, "the PTY interrupt", |terminal| {
            terminal.ended()
                && terminal.exit_code == Some(42)
                && terminal.test_text().contains("LOCAL INTERRUPT")
        });
    }
}
