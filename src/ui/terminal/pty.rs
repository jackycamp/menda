//! Child process and its I/O thread.

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Term};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{self, Rgb};
use anyhow::{Context, Result};
use eframe::egui::{self, Rect};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus, kill_process, kill_process_group, waitid,
};

use super::launch::SessionEnd;
use super::view::{ScrollAccumulator, SelectionInput, TEXT, from_rgb, indexed};

#[derive(Clone)]
pub(super) struct Listener {
    ctx: egui::Context,
    events: mpsc::Sender<Event>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if !matches!(event, Event::Wakeup | Event::MouseCursorDirty) {
            let _ = self.events.send(event);
        }
        self.ctx.request_repaint();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Size {
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) width: u16,
    pub(super) height: u16,
}

impl Size {
    pub(super) fn point_at(self, pointer: egui::Pos2, rect: Rect, step: egui::Vec2) -> Point {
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
    pub(super) grid: Arc<FairMutex<Term<Listener>>>,
    pub(super) io: Option<Io>,
    events: mpsc::Receiver<Event>,
    pub(super) size: Size,
    pub(super) exit_code: Option<i32>,
    pub(super) ended: bool,
    submitted_input: bool,
    pub(super) input_id: Option<egui::Id>,
    pub(super) scroll: ScrollAccumulator,
    pub(super) selection_input: SelectionInput,
    /// Neovim needs Ctrl+J, Ctrl+K, Ctrl+U and Ctrl+D, so only agent terminals
    /// take these keys to scroll the view.
    pub(super) scroll_keys: bool,
}

impl Terminal {
    #[cfg(test)]
    pub(super) fn start(
        ctx: &egui::Context,
        program: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Result<Self> {
        Self::start_tracked(ctx, program, args, cwd, None)
    }
    pub(super) fn start_tracked(
        ctx: &egui::Context,
        program: String,
        args: Vec<String>,
        cwd: &Path,
        session: Option<crate::ui::terminal::launch::InteractiveSession>,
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
            submitted_input: false,
            input_id: None,
            scroll: ScrollAccumulator::default(),
            selection_input: SelectionInput::default(),
            scroll_keys: false,
        })
    }

    pub(super) fn update(&mut self) {
        let finished = self.io.as_ref().is_some_and(Io::finished);
        if finished {
            self.io.take();
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::PtyWrite(text) => self.write(text.into_bytes()),
                Event::TextAreaSizeRequest(reply) => {
                    self.write(reply(self.size.into()).into_bytes())
                }
                Event::ColorRequest(index, reply) => {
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
                Event::ClipboardLoad(_, reply) => self.write(reply("").into_bytes()),
                Event::ChildExit(code) => self.exit_code = Some(code),
                Event::Exit => self.ended = true,
                _ => {}
            }
        }
        if finished {
            self.ended = true;
        }
    }

    pub(super) fn ended(&self) -> bool {
        self.ended
    }

    pub(super) fn exit_message(&self) -> String {
        exit_message(self.exit_code)
    }

    pub(super) fn submitted_input(&self) -> bool {
        self.submitted_input
    }

    #[cfg(test)]
    pub(super) fn test_text(&self) -> String {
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

    pub(super) fn input(&mut self, bytes: Vec<u8>, submit: bool) {
        if bytes.is_empty() {
            return;
        }
        self.submitted_input |= submit;
        {
            let mut term = self.grid.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        if let Some(io) = &self.io {
            io.send(if submit {
                Message::Submit(bytes, crate::core::exec::attention_time())
            } else {
                Message::Input(bytes)
            });
        }
    }

    pub(super) fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty()
            && let Some(io) = &self.io
        {
            io.send(Message::Input(bytes));
        }
    }
}

pub(super) fn exit_message(code: Option<i32>) -> String {
    code.map_or_else(
        || "Agent exited".into(),
        |code| format!("Agent exited ({code})"),
    )
}

const CHILD_CHECK: Duration = Duration::from_millis(40);
const HANGUP_GRACE: Duration = Duration::from_millis(100);
const KILL_DRAIN_GRACE: Duration = Duration::from_millis(200);

pub(super) enum Message {
    Input(Vec<u8>),
    Submit(Vec<u8>, i64),
    Resize(WindowSize),
    Quit,
    Stop,
}

pub(super) struct Io {
    messages: mpsc::Sender<Message>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
    #[cfg(test)]
    pub(super) child: Pid,
}

impl Io {
    fn start<L: EventListener + Send + 'static>(
        options: &tty::Options,
        size: WindowSize,
        grid: Arc<FairMutex<Term<L>>>,
        listener: L,
        mut session: Option<crate::ui::terminal::launch::InteractiveSession>,
    ) -> io::Result<Self> {
        let (messages, receive) = mpsc::channel();
        let (wake, wake_reader) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        wake_reader.set_nonblocking(true)?;
        // This guard also cleans up if the OS cannot start the worker thread.
        let mut pty = OwnedPty(tty::new(options, size, 0)?);
        let child = pty.pid();
        if let Some(session) = &session {
            session.started(child.as_raw_nonzero().get() as u32);
        }
        let thread = thread::Builder::new()
            .name("menda-terminal-io".into())
            .spawn(move || {
                let outcome = drive(
                    &mut pty,
                    wake_reader,
                    receive,
                    &grid,
                    &listener,
                    session.as_ref(),
                );
                drop(pty);
                if let Ok(SessionEnd::Exited(Some(code))) = outcome {
                    listener.send_event(Event::ChildExit(code));
                }
                if let (Some(mut session), Ok(end)) = (session.take(), outcome) {
                    session.end = end;
                }
                grid.lock().exit();
                listener.send_event(Event::Wakeup);
            })?;
        Ok(Self {
            messages,
            wake,
            thread: Some(thread),
            #[cfg(test)]
            child,
        })
    }

    pub(super) fn send(&self, message: Message) {
        if self.messages.send(message).is_ok() {
            // A full wake stream is already readable. The command is in the channel.
            let _ = (&self.wake).write(&[0]);
        }
    }

    fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| thread.is_finished())
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Never call EventedPty::next_child_event. Alacritty reaps there, then its PTY
// destructor sends HUP to the child's numeric PID. The unreaped child anchors
// both that destructor and our group signals. The destructor performs the wait.
struct OwnedPty(tty::Pty);

impl OwnedPty {
    fn pid(&self) -> Pid {
        Pid::from_child(self.0.child())
    }

    fn status(&self) -> rustix::io::Result<Option<WaitIdStatus>> {
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        loop {
            match waitid(WaitId::Pid(self.pid()), options) {
                Err(Errno::INTR) => continue,
                status => return status,
            }
        }
    }

    fn drain_until_exit(&self, grace: Duration) {
        let deadline = Instant::now() + grace;
        let mut master = self.0.file();
        let mut buffer = [0; 8 * 1024];
        while matches!(self.status(), Ok(None)) && Instant::now() < deadline {
            // On macOS, the last slave close can wait for queued output even after KILL.
            // Read the master until the leader can exit and Alacritty can reap it.
            for _ in 0..8 {
                match master.read(&mut buffer) {
                    Ok(count) if count > 0 => {}
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for OwnedPty {
    fn drop(&mut self) {
        let group = self.pid();
        let signal = |signal, leader_alive| {
            if kill_process_group(group, signal).is_err() && leader_alive {
                let _ = kill_process(group, signal);
            }
        };
        if let Ok(status) = self.status() {
            signal(Signal::HUP, status.is_none());
            self.drain_until_exit(HANGUP_GRACE);
            // The leader can exit on HUP while other members ignore it. Its
            // unreaped PID still anchors the group, so stop the remaining members.
            if let Ok(status) = self.status() {
                signal(Signal::KILL, status.is_none());
                self.drain_until_exit(KILL_DRAIN_GRACE);
            }
        }
    }
}

fn drive<L: EventListener>(
    pty: &mut OwnedPty,
    mut wake: UnixStream,
    receive: mpsc::Receiver<Message>,
    grid: &FairMutex<Term<L>>,
    listener: &L,
    session: Option<&crate::ui::terminal::launch::InteractiveSession>,
) -> io::Result<SessionEnd> {
    let mut parser = ansi::Processor::new();
    let mut pending_input = VecDeque::new();
    let mut master_open = true;
    loop {
        loop {
            match receive.try_recv() {
                Ok(Message::Submit(bytes, observed_at)) => {
                    if let Some(session) = session {
                        session.submitted(observed_at);
                    }
                    pending_input.extend(bytes);
                }
                Ok(Message::Input(bytes)) => pending_input.extend(bytes),
                Ok(Message::Resize(size)) => pty.0.on_resize(size),
                Ok(Message::Quit) => {
                    // A process that already exited was not stopped by the desktop.
                    return Ok(match pty.status()? {
                        Some(status) => SessionEnd::Exited(status.exit_status()),
                        None => SessionEnd::Quit,
                    });
                }
                Ok(Message::Stop) | Err(mpsc::TryRecvError::Disconnected) => {
                    return Ok(SessionEnd::Exited(None));
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }

        if let Some(status) = pty.status()? {
            if master_open {
                // Drain a final burst without letting a descendant hold the
                // terminal open indefinitely after the leader exits.
                for _ in 0..16 {
                    if read_output(pty, &mut parser, grid, listener)? != Output::Pending {
                        break;
                    }
                }
            }
            parser.stop_sync(&mut *grid.lock());
            return Ok(SessionEnd::Exited(status.exit_status()));
        }

        if parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|until| until <= Instant::now())
        {
            parser.stop_sync(&mut *grid.lock());
            listener.send_event(Event::Wakeup);
        }

        let mut interest = PollFlags::IN;
        if !pending_input.is_empty() {
            interest |= PollFlags::OUT;
        }
        let mut fds = [
            PollFd::new(&wake, PollFlags::IN),
            PollFd::new(pty.0.file(), interest),
        ];
        let poll_count = if master_open { 2 } else { 1 };
        let timeout = parser
            .sync_timeout()
            .sync_timeout()
            .map_or(CHILD_CHECK, |until| {
                until
                    .saturating_duration_since(Instant::now())
                    .min(CHILD_CHECK)
            });
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: timeout.subsec_nanos() as _,
        };
        match poll(&mut fds[..poll_count], Some(&timeout)) {
            Err(Errno::INTR) => continue,
            result => {
                result?;
            }
        }
        let wake_events = fds[0].revents();
        let pty_events = fds[1].revents();
        if wake_events.intersects(PollFlags::IN | PollFlags::HUP) {
            let mut buffer = [0; 256];
            match wake.read(&mut buffer) {
                Ok(0) => return Ok(SessionEnd::Exited(None)),
                Ok(_) => {}
                Err(error)
                    if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                Err(error) => return Err(error),
            }
        }
        let hangup = pty_events.intersects(PollFlags::HUP | PollFlags::ERR);
        if master_open && (hangup || pty_events.contains(PollFlags::IN)) {
            master_open = match read_output(pty, &mut parser, grid, listener)? {
                Output::Pending => true,
                Output::Empty => !hangup,
                Output::Closed => false,
            };
        }
        if master_open && !hangup && pty_events.contains(PollFlags::OUT) {
            master_open = write_input(pty, &mut pending_input)?;
        }
    }
}

#[derive(PartialEq, Eq)]
enum Output {
    Pending,
    Empty,
    Closed,
}

fn read_output<L: EventListener>(
    pty: &OwnedPty,
    parser: &mut ansi::Processor,
    grid: &FairMutex<Term<L>>,
    listener: &L,
) -> io::Result<Output> {
    let mut file = pty.0.file();
    let mut buffer = [0; 8 * 1024];
    let mut status = Output::Pending;
    let mut changed = false;
    // Return to the command channel even if the child never stops writing.
    for _ in 0..8 {
        match file.read(&mut buffer) {
            Ok(0) => {
                status = Output::Closed;
                break;
            }
            Ok(count) => {
                parser.advance(&mut *grid.lock(), &buffer[..count]);
                changed = true;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                status = Output::Empty;
                break;
            }
            Err(error) if error.raw_os_error() == Some(Errno::IO.raw_os_error()) => {
                status = Output::Closed;
                break;
            }
            Err(error) => return Err(error),
        }
    }
    if changed {
        listener.send_event(Event::Wakeup);
    }
    Ok(status)
}

fn write_input(pty: &OwnedPty, pending: &mut VecDeque<u8>) -> io::Result<bool> {
    let (bytes, _) = pending.as_slices();
    match pty.0.file().write(bytes) {
        Ok(written) => {
            pending.drain(..written);
            Ok(true)
        }
        Err(error) if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {
            Ok(true)
        }
        Err(error) if error.raw_os_error() == Some(Errno::IO.raw_os_error()) => Ok(false),
        Err(error) => Err(error),
    }
}
