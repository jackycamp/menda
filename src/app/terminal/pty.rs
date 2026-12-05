//! A native terminal whose lifetime is independent of its egui panel.

mod view;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, mpsc};

use super::io::{Io, Message};
use super::scroll::ScrollAccumulator;
use super::selection::SelectionInput;
use alacritty_terminal::event::{self, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::Rgb;
use anyhow::{Context, Result};
use eframe::egui::{self, Rect};

use view::{TEXT, from_rgb, indexed};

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

pub(in crate::app) struct Terminal {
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
        session: Option<crate::app::agents::InteractiveSession>,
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
            options.env.extend(session.environment()?);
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

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn exit_message(&self) -> String {
        self.exit_code.map_or_else(
            || "Agent exited".into(),
            |code| format!("Agent exited ({code})"),
        )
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

#[cfg(test)]
mod tests;
