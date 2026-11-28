//! The graphical map for direct Kitty windows.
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
mod saved;
mod scene;
pub(super) mod session_window;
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

pub(super) fn run_demo() -> io::Result<()> {
    run(None)
}
pub(super) fn run_saved(paths: crate::paths::AppPaths) -> io::Result<()> {
    run(Some(saved::SavedMap::new(paths)))
}
fn run(mut saved: Option<saved::SavedMap>) -> io::Result<()> {
    let _session = Session::enter()?;
    let mut out = BufWriter::new(io::stdout().lock());
    let stdin = io::stdin();
    let mut parser = vte::Parser::<64>::new_with_size();
    let mut input = Input::default();
    let mut display = Display::default();
    input.saved = saved.is_some();
    if input.saved {
        input.repo_hint = env::current_dir().map_or_else(
            |_| String::new(),
            |path| path.to_string_lossy().into_owned(),
        );
        display.scene = std::sync::Arc::new(scene::Scene::saved(&Default::default()));
    }
    let mut previous = None;
    let mut focus = Focus::None;
    let binding = session_window::Binding::from_env();
    let mut notice = input
        .saved
        .then(|| "Connecting to saved tasks...".to_owned());
    let mut last_footer = None;
    let mut editing = false;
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
            let old_scene = std::sync::Arc::clone(&display.scene);
            let mut update = saved
                .as_mut()
                .and_then(|live| live.poll(&mut display, &mut input, &mut focus, view));
            if !std::sync::Arc::ptr_eq(&old_scene, &display.scene) {
                previous = None;
            }
            if let Some(draft) = input.draft.take()
                && let Some(live) = &mut saved
                && let Err(message) = live.save(draft)
            {
                if input.finish_deletion() {
                    update = Some(message);
                } else {
                    input.save_failed(message);
                }
            }
            let actions = std::mem::take(&mut input.focus_actions);
            let acted = !actions.is_empty();
            for action in actions {
                match action {
                    Action::Enter(camera) => {
                        let hit = display.hit(view, camera)?;
                        if input.saved {
                            if let Some(cell) = hit {
                                focus = if let Some(task) = display.scene.task_at(cell) {
                                    Focus::Task(task)
                                } else if let Some(project) = display.scene.owner(cell) {
                                    Focus::Project(project)
                                } else {
                                    focus
                                };
                            }
                        } else {
                            focus = focus.enter(hit.and_then(|cell| display.scene.task_at(cell)));
                        }
                    }
                    Action::Back => focus = focus.back(),
                    Action::NextTask => {
                        saved::next_task(&mut input.camera, &mut focus, &display.scene)
                    }
                    Action::NextProject => {
                        saved::next_project(&mut input.camera, &mut focus, &display.scene)
                    }
                    Action::NewProject(camera) => {
                        if let Some(cell) = display.hit(view, camera)? {
                            if display.scene.owner(cell).is_some() {
                                update = Some(
                                    "That hex is occupied. Pan to an empty hex and press p.".into(),
                                );
                            } else {
                                input.project_form(cell);
                            }
                        }
                    }
                    Action::NewTask(camera) => {
                        if let Some(live) = &saved {
                            // Focus can remain on a different territory during panning.
                            let project = display
                                .hit(view, camera)?
                                .and_then(|cell| display.scene.owner(cell));
                            update = live.task_form(&mut input, &display.scene, project);
                        }
                    }
                    Action::DeleteTask(camera) => {
                        if let Some(live) = &saved {
                            let task = display
                                .hit(view, camera)?
                                .and_then(|cell| display.scene.task_at(cell));
                            match live.confirm_deletion(&mut input, &display.scene, task) {
                                Ok(task) => focus = Focus::Task(task),
                                Err(message) => update = Some(message),
                            }
                        }
                        break;
                    }
                    Action::Open(camera) | Action::StartSession(camera) => {
                        let hit = display
                            .hit(view, camera)?
                            .and_then(|cell| display.scene.task_at(cell));
                        update = if let Some(live) = &mut saved {
                            let task = match focus {
                                Focus::Task(task) => Some(task),
                                _ => hit,
                            };
                            live.open(
                                &display.scene,
                                task,
                                matches!(action, Action::StartSession(_)),
                            )
                        } else {
                            session_window::open(hit, &binding, view.cells()).err()
                        };
                        break;
                    }
                }
            }
            input.finish_open();
            if editing != input.editing() {
                editing = input.editing();
                // Keep Kitty's event reporting for map controls, but let Kitty
                // deliver composed UTF-8 text directly when editing a form.
                out.write_all(if editing { b"\x1b[=3u" } else { b"\x1b[=11u" })?;
                out.flush()?;
            }
            let state = (view, input.camera, color, focus, input.minimap_hidden);
            display.minimap_hidden = input.minimap_hidden;
            let phase = pulse::phase(now.duration_since(started));
            let map_changed = previous != Some(state);
            if map_changed || acted {
                notice = None;
            }
            if let Some(message) = update {
                notice = Some(message);
            }
            let footer = input
                .deletion_notice()
                .or_else(|| input.form_notice())
                .or_else(|| notice.clone());
            if map_changed || (last_footer.is_some() && footer.is_none()) {
                display.frame(&mut out, view, input.camera, color, phase, focus)?;
                previous = Some(state);
            } else {
                display.pulse.tick(&mut out, phase)?;
            }
            if (map_changed || last_footer != footer)
                && let Some(text) = &footer
            {
                Display::notice(&mut out, view, text)?;
            }
            last_footer = footer;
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
