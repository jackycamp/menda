//! Pixel-grid checkpoint for the large demo in direct Kitty windows.
mod atlas;
mod detail;
mod detail_text;
mod display;
mod focus;
mod ink;
mod input;
mod island;
mod label;
mod overlay;
mod packing;
mod pulse;
mod scene;
mod sprite;

use display::{CROSSHAIR, Display, GRIDS, PATCHES, Viewport};
use focus::{Action, Focus};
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
        out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[>11u\x1b[?1004h\x1b]10;?\x1b\\")?;
        out.flush()?;
        Ok(session)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[?2026l");
        for id in GRIDS.into_iter().chain(PATCHES).chain([
            CROSSHAIR,
            pulse::ID,
            detail::IMAGE,
            detail_text::IMAGE,
        ]) {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
        let _ = out.write_all(b"\x1b[?1004l\x1b[<u\x1b[?25h\x1b[?1049l");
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
    let mut focus = Focus::None;
    let binding = overlay::Binding::from_env();
    let mut menu: Option<overlay::Menu> = None;
    let started = Instant::now();
    let deadline = started + Duration::from_millis(180);
    const FRAME: Duration = Duration::from_nanos(16_666_667);
    let mut last_frame = Instant::now();
    while !input.quit {
        let now = Instant::now();
        if input.moving() && now.duration_since(last_frame) >= FRAME {
            input.advance(now.duration_since(last_frame));
            last_frame = now;
        }
        if input.foreground.is_some() || Instant::now() >= deadline {
            let color = input.foreground.unwrap_or([150; 3]);
            let view = Viewport::current()?;
            let old_menu = menu;
            for action in input.focus_actions.drain(..) {
                if let Some(open) = &mut menu {
                    match action {
                        Action::Open(_) => {}
                        Action::Enter(_) if !open.confirm(&binding) => {}
                        Action::Enter(_) | Action::Back => {
                            menu = None;
                            break;
                        }
                    }
                } else {
                    match action {
                        Action::Enter(camera) => {
                            focus = focus.enter(display.task_at(view, camera)?)
                        }
                        Action::Back => focus = focus.back(),
                        Action::Open(camera) => {
                            menu = display.task_at(view, camera)?.map(overlay::Menu::new)
                        }
                    }
                }
            }
            input.set_modal(menu.is_some());
            let state = (view, input.camera, color, focus);
            let phase = pulse::phase(now.duration_since(started));
            let map_changed = previous != Some(state) || (old_menu.is_some() && menu.is_none());
            if map_changed {
                display.frame(&mut out, view, input.camera, color, phase, focus)?;
                previous = Some(state);
            } else {
                display.pulse.tick(&mut out, phase)?;
            }
            if let Some(open) = menu
                && (map_changed || old_menu != menu)
            {
                Display::menu(&mut out, view, &open.text(&binding))?;
            }
        }
        let wait = if input.moving() {
            FRAME.saturating_sub(last_frame.elapsed())
        } else {
            pulse::TICK
        };
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: wait.subsec_nanos().into(),
        };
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
        let was_moving = input.moving();
        parser.advance(&mut input, &bytes[..len]);
        if !was_moving && input.moving() {
            last_frame = Instant::now();
        }
    }
    Ok(())
}
