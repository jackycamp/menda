//! A native terminal whose lifetime is independent of its egui panel.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{self, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, State};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term, TermMode, cell::Flags};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use anyhow::{Context, Result};
use eframe::egui::{self, Color32, FontId, Rect, Ui, vec2};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process, kill_process_group, waitid,
};

use super::keys;

const HANGUP_GRACE: Duration = Duration::from_millis(100);
const TEXT: Color32 = Color32::from_rgb(223, 227, 221);
const BG: Color32 = Color32::BLACK;
const ANSI: [u32; 16] = [
    0x182121, 0xf27875, 0x95c58b, 0xeac784, 0x83a8df, 0xc19bd8, 0x8bc9c3, 0xdfe3dd, 0x617174,
    0xff9a96, 0xb9dea9, 0xffdda3, 0xa2c8fd, 0xe2b6f3, 0xaef1ec, 0xf7faf3,
];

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

type IoThread = JoinHandle<(EventLoop<tty::Pty, Listener>, State)>;

pub(super) struct Terminal {
    grid: Arc<FairMutex<Term<Listener>>>,
    messages: EventLoopSender,
    io_thread: Option<IoThread>,
    child: Pid,
    events: mpsc::Receiver<event::Event>,
    size: Size,
    exit_code: Option<i32>,
    ended: bool,
    input_id: Option<egui::Id>,
}

impl Terminal {
    pub fn start(
        ctx: &egui::Context,
        program: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Result<Self> {
        let size = Size {
            cols: 90,
            rows: 25,
            width: 8,
            height: 16,
        };
        let pty = tty::new(
            &tty::Options {
                shell: Some(tty::Shell::new(program, args)),
                working_directory: Some(cwd.to_owned()),
                env: HashMap::from([
                    ("TERM".into(), "xterm-256color".into()),
                    ("COLORTERM".into(), "truecolor".into()),
                    ("TERM_PROGRAM".into(), "Menda".into()),
                ]),
                ..Default::default()
            },
            size.into(),
            0,
        )
        .context("opening the agent terminal")?;
        let child = Pid::from_raw(pty.child().id() as i32).context("missing PTY child PID")?;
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
        let event_loop = EventLoop::new(Arc::clone(&grid), listener, pty, true, false)
            .context("starting the agent terminal")?;
        let messages = event_loop.channel();
        let io_thread = Some(event_loop.spawn());
        Ok(Self {
            grid,
            messages,
            io_thread,
            child,
            events,
            size,
            exit_code: None,
            ended: false,
            input_id: None,
        })
    }

    pub fn update(&mut self) {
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
        if self
            .io_thread
            .as_ref()
            .is_some_and(|thread| thread.is_finished())
        {
            self.stop();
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
        let (area, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click());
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
            let _ = self.messages.send(Msg::Resize(size.into()));
        }
        if take_focus || area.clicked() {
            area.request_focus();
        }
        if area.has_focus() && !self.ended {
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
            let events = ui.input(|input| input.events.clone());
            for event in &events {
                if let Some(bytes) = keys::encode(event, mode) {
                    self.grid.lock().scroll_display(Scroll::Bottom);
                    self.write(bytes);
                }
            }
        }
        if area.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll.abs() >= 1.0 {
                let lines = (scroll / step.y).round() as i32;
                let mode = *self.grid.lock().mode();
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !self.ended {
                    let arrow = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
                    self.write(arrow.repeat(lines.unsigned_abs().min(12) as usize));
                } else {
                    self.grid.lock().scroll_display(Scroll::Delta(lines));
                }
            }
        }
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

    fn visible_cells(&self) -> (Vec<Cell>, Option<(usize, i32)>) {
        let term = self.grid.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        let cursor = (cursor.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden
            && offset == 0)
            .then_some((cursor.point.column.0, cursor.point.line.0));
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
                    dim: flags.contains(Flags::DIM),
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

    fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.messages.send(Msg::Input(bytes.into()));
        }
    }

    fn stop(&mut self) {
        if let Some(thread) = self.io_thread.take() {
            let _ = self.messages.send(Msg::Shutdown);
            if let Ok(event_loop) = thread.join() {
                stop_child(self.child);
                drop(event_loop);
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.stop();
    }
}

fn stop_child(child: Pid) {
    // The worker has stopped reaping the child. Only signal an owned, live child.
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let child_is_live = || matches!(waitid(WaitId::Pid(child), options), Ok(None));
    let signal = |signal| {
        if kill_process_group(child, signal).is_err() {
            let _ = kill_process(child, signal);
        }
    };
    if child_is_live() {
        signal(Signal::HUP);
        let deadline = Instant::now() + HANGUP_GRACE;
        while child_is_live() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        if child_is_live() {
            signal(Signal::KILL);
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
    use super::*;

    #[test]
    fn dropping_the_terminal_reaps_a_child_that_ignores_hangup() {
        let directory = tempfile::tempdir().expect("private fixture workspace");
        let ctx = egui::Context::default();
        let mut terminal = Terminal::start(
            &ctx,
            "/bin/sh".into(),
            vec![
                "-c".into(),
                "trap '' HUP; printf 'LOCAL FIXTURE READY\n'; while IFS= read -r line; do :; done"
                    .into(),
            ],
            directory.path(),
        )
        .expect("start local PTY fixture");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !terminal.test_text().contains("LOCAL FIXTURE READY") {
            assert!(Instant::now() < deadline, "local fixture did not start");
            terminal.update();
            thread::sleep(Duration::from_millis(5));
        }
        let child = terminal.child;
        drop(terminal);
        assert_eq!(
            rustix::process::test_kill_process(child),
            Err(rustix::io::Errno::SRCH)
        );
    }
}
