//! Pixel-grid checkpoint for the large demo in direct Kitty windows.
mod atlas;
mod display;
mod input;

use display::{CROSSHAIR, Display, GRIDS, Viewport};
use input::Input;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};
use std::env;
use std::io::{self, BufWriter, Write};
use std::time::{Duration, Instant};

pub(super) fn available() -> bool {
    env::var("TERM").as_deref() == Ok("xterm-kitty")
        && env::var("KITTY_WINDOW_ID")
            .ok()
            .and_then(|s| s.parse::<std::num::NonZeroU32>().ok())
            .is_some()
        && env::var_os("TMUX").is_none()
        && env::var_os("STY").is_none()
}

struct Session(Termios);

impl Session {
    fn enter() -> io::Result<Self> {
        let input = io::stdin();
        let settings = tcgetattr(&input)?;
        let mut raw = settings.clone();
        raw.make_raw();
        tcsetattr(&input, OptionalActions::Now, &raw)?;
        let session = Self(settings);
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b]10;?\x1b\\")?;
        out.flush()?;
        Ok(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[?2026l");
        for id in [GRIDS[0], GRIDS[1], CROSSHAIR] {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
        let _ = out.write_all(b"\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        let _ = tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

pub(super) fn run() -> io::Result<()> {
    let _session = Session::enter()?;
    let mut out = BufWriter::new(io::stdout().lock());
    let stdin = io::stdin();
    let mut parser = vte::Parser::<64>::new_with_size();
    let mut input = Input::default();
    let mut display = Display::default();
    let mut previous = None;
    let deadline = Instant::now() + Duration::from_millis(180);
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 100_000_000,
    };
    while !input.quit {
        if input.foreground.is_some() || Instant::now() >= deadline {
            let color = input.foreground.unwrap_or([150; 3]);
            let view = Viewport::current()?;
            let state = (view, input.camera, color);
            if previous != Some(state) {
                display.frame(&mut out, view, input.camera, color)?;
                previous = Some(state);
            }
        }
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        match poll(&mut fds, Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        let mut bytes = [0; 256];
        let len = rustix::io::read(&stdin, &mut bytes[..])?;
        if len == 0 {
            break;
        }
        parser.advance(&mut input, &bytes[..len]);
    }
    Ok(())
}
