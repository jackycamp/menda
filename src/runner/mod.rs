//! One concrete subprocess supervisor with bounded raw pipes and runtime-owned process groups.
pub(crate) mod artifacts;
pub(crate) mod preview;
mod process;
#[cfg(any(test, feature = "test-hooks"))]
pub(crate) mod test_hooks;
pub(crate) use artifacts::log;

use crate::adapters::codex::{Event, Events};
use crate::core::execution::{Execution, OBSERVATION_ATTEMPTS, ProcessIdentity, Update};
use crate::core::task_report::EXECUTION_ID_ENV;
use rustix::process::Signal;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

pub(crate) const CANCEL: u8 = 1;
pub(crate) const SHUTDOWN: u8 = 2;
const GRACE: Duration = Duration::from_millis(300);
const STOP_LIMIT: Duration = Duration::from_secs(3);
const NATIVE_EXIT_SETTLE: Duration = Duration::from_secs(1);
/// The first retry delay after a failed process observation. Each later delay doubles.
const OBSERVATION_BASE_DELAY: Duration = Duration::from_secs(1);
/// The interval between routine descendant observations of a native run.
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(100);

/// Process-table access for the supervision loop.
trait Observe {
    /// Takes one bounded snapshot of the process table.
    fn table(&mut self) -> Result<process::Table, String>;

    /// The first retry delay after a failed snapshot.
    fn base_delay(&self) -> Duration {
        OBSERVATION_BASE_DELAY
    }
}

/// The production observer. Test builds can make it fail with a marker file.
struct System<'a> {
    #[cfg_attr(
        not(any(test, feature = "test-hooks")),
        expect(dead_code, reason = "only the test hook reads the run directory")
    )]
    directory: &'a std::path::Path,
}
impl Observe for System<'_> {
    fn table(&mut self) -> Result<process::Table, String> {
        #[cfg(any(test, feature = "test-hooks"))]
        if test_hooks::observation_disabled(self.directory).is_some() {
            return Err(test_hooks::FAILURE.into());
        }
        process::table()
    }

    fn base_delay(&self) -> Duration {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(Some(delay)) = test_hooks::observation_disabled(self.directory) {
            return delay;
        }
        OBSERVATION_BASE_DELAY
    }
}

/// Reads the live members of a recorded process group. This never signals a process.
///
/// # Errors
///
/// Returns an error when the process table cannot be read.
pub(crate) fn group_members(group: u32, directory: &std::path::Path) -> Result<Vec<u32>, String> {
    #[cfg(any(test, feature = "test-hooks"))]
    if test_hooks::observation_disabled(directory).is_some() {
        return Err(test_hooks::FAILURE.into());
    }
    #[cfg(not(any(test, feature = "test-hooks")))]
    let _ = directory;
    process::group_members(group)
}
#[derive(Debug, serde::Serialize)]
pub(crate) struct Outcome {
    pub(crate) success: bool,
    pub(crate) stopped: bool,
    pub(crate) reason: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) interrupted: bool,
}
impl Outcome {
    fn failure(reason: String, stopped: bool) -> Self {
        Self {
            success: false,
            stopped,
            reason,
            exit_code: None,
            interrupted: false,
        }
    }
}

pub(crate) fn run(
    execution: Execution,
    socket: &std::path::Path,
    stop: Arc<AtomicU8>,
    update: impl FnMut(Update) -> Result<Execution, String>,
) -> Outcome {
    let directory = execution.spec.directory.clone();
    run_observed(
        execution,
        socket,
        stop,
        update,
        &mut System {
            directory: &directory,
        },
    )
}
fn run_observed(
    execution: Execution,
    socket: &std::path::Path,
    stop: Arc<AtomicU8>,
    mut update: impl FnMut(Update) -> Result<Execution, String>,
    observer: &mut impl Observe,
) -> Outcome {
    let result = execute(&execution, socket, &stop, &mut update, observer);
    let mut outcome = match result {
        Ok(outcome) => outcome,
        Err(reason) => Outcome::failure(reason, true),
    };
    if let Err(reason) = artifacts::manifest(&execution, &outcome) {
        outcome.success = false;
        outcome.reason = format!(
            "{}; final artifact retention failed: {reason}",
            outcome.reason
        );
    }
    outcome
}
fn execute(
    execution: &Execution,
    socket: &std::path::Path,
    stop: &AtomicU8,
    update: &mut impl FnMut(Update) -> Result<Execution, String>,
    observer: &mut impl Observe,
) -> Result<Outcome, String> {
    let current = update(Update::Inspect)?;
    if current.cancellation_requested || stop.load(Ordering::SeqCst) != 0 {
        let mut outcome =
            Outcome::failure("Stopped before spawn. No process launched.".into(), true);
        outcome.interrupted = stop.load(Ordering::SeqCst) == SHUTDOWN;
        return Ok(outcome);
    }
    if !matches!(current.phase, crate::core::execution::Phase::LaunchIntended) {
        return Err("launch intent no longer permits spawn".into());
    }
    let (mut stdout_log, mut stderr_log) = artifacts::prepare(execution)?;
    if execution.lead.is_some()
        && let Some(start) = crate::recovery::start_point(&execution.spec.directory)
    {
        // Record the position before spawn, so Reset never rewinds past the user's work.
        update(Update::StartPoint(start))?;
    }
    let mailbox = if execution.lead.is_some() {
        Some(
            crate::ipc::mailbox::Mailbox::start(socket.into(), execution.id.clone())
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let mut command = Command::new(&execution.spec.executable);
    command
        .env_remove(crate::ipc::mailbox::MAILBOX_ENV)
        .env_remove(crate::ipc::mailbox::KEY_ENV);
    if let Some(mailbox) = &mailbox {
        command
            .env(crate::ipc::mailbox::MAILBOX_ENV, mailbox.path())
            .env(crate::ipc::mailbox::KEY_ENV, &mailbox.key);
    }
    let mut child = command
        .args(&execution.spec.arguments)
        .current_dir(&execution.spec.directory)
        .env(crate::core::task_report::SOCKET_ENV, socket)
        .env(EXECUTION_ID_ENV, &execution.id)
        .env("MENDA_LAUNCH_TOKEN", &execution.launch_token)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn failed: {e}"))?;
    // Every path after spawn stays inside supervision; setup/storage failures stop the owned group.
    let identity = ProcessIdentity {
        pid: child.id(),
        group: child.id(),
        start_observation: process::birth(child.id()),
    };
    let mut reason = None;
    match update(Update::Started(identity)) {
        Ok(current) if current.cancellation_requested => stop.store(CANCEL, Ordering::SeqCst),
        Ok(_) => {}
        Err(error) => {
            reason = Some(format!(
                "cannot persist process ownership metadata: {error}"
            ))
        }
    }
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let mut pipe_setup_failed = false;
    for result in [
        stdin.as_ref().map(process::nonblocking),
        stdout.as_ref().map(process::nonblocking),
        stderr.as_ref().map(process::nonblocking),
    ]
    .into_iter()
    .flatten()
    {
        if let Err(error) = result {
            reason = Some(format!("pipe setup failed: {error}"));
            pipe_setup_failed = true;
        }
    }
    if pipe_setup_failed {
        stdin = None;
        stdout = None;
        stderr = None;
    }
    let native = execution.lead.is_some();
    let mut events = Events::default();
    let first_signal = if native { Signal::INT } else { Signal::TERM };
    let grace = if native {
        Duration::from_secs(2)
    } else {
        GRACE
    };
    let stop_limit = if native {
        Duration::from_secs(5)
    } else {
        STOP_LIMIT
    };
    let started = Instant::now();
    let deadline = started + Duration::from_secs(u64::from(execution.spec.timeout_seconds));
    let mut prompt_offset = 0;
    let mut total = 0;
    let mut stop_started = None;
    let mut killed = false;
    let mut terminated = !native;
    let mut status = None;
    let mut stopped = false;
    let mut interrupted = false;
    let mut descendants = process::Descendants::default();
    let mut backoff = process::Backoff::default();
    // Later signal failures can replace `reason`; the final outcome still names the loss.
    let mut connection_lost = None;
    let mut next_observation = Instant::now();
    let mut exit_observed = None;
    loop {
        let stop_request = stop.load(Ordering::SeqCst);
        if stop_request != 0 && reason.is_none() {
            interrupted = stop_request == SHUTDOWN;
            reason = Some(
                if interrupted {
                    "Daemon shutdown interrupted the run."
                } else {
                    "Cancellation requested."
                }
                .into(),
            );
        }
        if Instant::now() >= deadline && reason.is_none() {
            reason = Some("execution timeout; partial side effects retained; no retry".into());
        }
        if let Err(error) = drain(
            &mut stdout,
            &mut stdout_log,
            &mut total,
            execution.spec.output_limit,
            |bytes| {
                if native {
                    events.push(bytes, &execution.id, |event| {
                        update(match event {
                            Event::Attention(state) => Update::Attention(state),
                            Event::SessionStarted(id) => Update::SessionStarted(id),
                            Event::TaskReport(report) => Update::TaskReport(report),
                        })
                        .map(|_| ())
                    })?;
                }
                Ok(())
            },
        ) {
            reason.get_or_insert(error);
        }
        if let Err(error) = drain(
            &mut stderr,
            &mut stderr_log,
            &mut total,
            execution.spec.output_limit,
            |_| Ok(()),
        ) {
            reason.get_or_insert(error);
        }
        if reason.is_some() {
            stdin = None;
        }
        if let Some(input) = stdin.as_mut() {
            let remaining = &execution.spec.prompt.as_bytes()[prompt_offset..];
            if remaining.is_empty() {
                stdin = None;
            } else {
                match input.write(&remaining[..remaining.len().min(8192)]) {
                    Ok(0) => {
                        reason.get_or_insert("child stdin closed before prompt completion".into());
                    }
                    Ok(n) => prompt_offset += n,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(error) => {
                        reason.get_or_insert(format!("prompt input failed: {error}"));
                    }
                }
            }
        }
        let exit = match process::observe_exit(&child) {
            Ok(exit) => exit,
            Err(error) => {
                reason.get_or_insert(format!("child ownership observation failed: {error}"));
                None
            }
        };
        // Take at most one process-table snapshot per iteration, and only when a
        // conclusion needs it. A failed snapshot waits for its retry and proves nothing.
        let now = Instant::now();
        let wanted = exit.is_some()
            || (native && (now >= next_observation || stop_request != 0 || stop_started.is_some()));
        let mut snapshot = None;
        if wanted && backoff.ready(now) {
            next_observation = now + OBSERVATION_INTERVAL;
            match observer.table() {
                Ok(table) => {
                    if backoff.succeed() {
                        let _ = update(Update::Observation { failures: 0 });
                    }
                    snapshot = Some(table);
                }
                Err(error) => {
                    let failure = backoff.fail(now, observer.base_delay());
                    // Delivery is best effort. The final outcome carries the result.
                    let _ = update(Update::Observation {
                        failures: failure.count,
                    });
                    if failure.lost {
                        let lost = format!(
                            "Connection to the agent was lost: Menda could not check its processes after {OBSERVATION_ATTEMPTS} attempts (last error: {error})."
                        );
                        reason = Some(match reason.take() {
                            Some(prior) => format!("{prior} {lost}"),
                            None => lost.clone(),
                        });
                        connection_lost = Some(lost);
                    }
                }
            }
        }
        let mut clean_up_completed_turn = false;
        if let Some(exit_status) = &exit {
            let normal_native_exit =
                native && reason.is_none() && exit_status.exit_status() == Some(0);
            // Keep the leader unreaped while native helpers close their pipes and exit.
            let settling = normal_native_exit
                && exit_observed.get_or_insert_with(Instant::now).elapsed() < NATIVE_EXIT_SETTLE;
            if let Some(table) = &snapshot {
                let members = table.live_members(child.id());
                let group_is_live = !members.is_empty();
                if native && group_is_live {
                    descendants.remember_group_members(members);
                }
                let descendants_stopped = !native || descendants.observe_table(table, child.id());
                // Reap only after the group's lifetime and both output streams are settled.
                if !group_is_live && stdout.is_none() && stderr.is_none() && descendants_stopped {
                    stopped = true;
                    status = child.wait().ok();
                    break;
                }
                if !settling {
                    // The result and cleanup are separate. Successful cleanup still requires
                    // closed pipes and proof that all observed descendants have stopped.
                    if normal_native_exit
                        && (group_is_live || stop_started.is_some())
                        && events.finish().is_ok()
                    {
                        clean_up_completed_turn = true;
                    } else {
                        reason.get_or_insert_with(|| {
                            if group_is_live {
                                "leader exited while descendants remained; owned group terminated"
                                    .into()
                            } else {
                                "pipes or native descendants remain after group exit; descendant ownership uncertain".into()
                            }
                        });
                    }
                }
            }
        } else if native && let Some(table) = &snapshot {
            descendants.observe_table(table, child.id());
        }
        if (reason.is_some() || clean_up_completed_turn) && stop_started.is_none() {
            stop_started = Some(Instant::now());
            if let Err(error) = process::signal(&child, first_signal) {
                reason = Some(format!("group initial stop signal failed: {error}"));
            }
        }
        if let Some(stopping) = stop_started {
            if native && stopping.elapsed() >= grace && !terminated {
                terminated = true;
                if let Err(error) = process::signal(&child, Signal::TERM) {
                    reason = Some(format!("group TERM failed: {error}"));
                }
            }
            let kill_after = grace + if native { GRACE } else { Duration::ZERO };
            if stopping.elapsed() >= kill_after && !killed {
                killed = true;
                if let Err(error) = process::signal(&child, Signal::KILL) {
                    reason = Some(format!("group KILL failed: {error}"));
                }
            }
            // A scheduled retry can still prove the stop. Backoff ends after a bounded total.
            if stopping.elapsed() >= stop_limit && !backoff.retry_pending() {
                if exit.is_some() {
                    status = child.wait().ok();
                }
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if stdout_log
        .sync_all()
        .and_then(|()| stderr_log.sync_all())
        .is_err()
    {
        reason = Some("required log retention failed".into());
    }
    if !stopped {
        let mut reason = reason.unwrap_or_else(|| "Owned process cleanup did not complete.".into());
        if let Some(lost) = connection_lost
            && !reason.contains(&lost)
        {
            reason = format!("{lost} {reason}");
        }
        let mut outcome = Outcome::failure(
            format!("{reason} Termination is unproven. Menda kept ownership."),
            false,
        );
        outcome.interrupted = interrupted;
        return Ok(outcome);
    }
    let exit_code = status.as_ref().and_then(|status| status.code());
    if reason.is_none() && !status.as_ref().is_some_and(|status| status.success()) {
        reason = Some(format!("nonzero or signal exit: {status:?}"));
    }
    if reason.is_none() && prompt_offset != execution.spec.prompt.len() {
        reason = Some("child exited before full prompt input".into());
    }
    if reason.is_none() {
        let validation = if native {
            events.finish()
        } else {
            artifacts::validate(execution)
        };
        if let Err(error) = validation {
            reason = Some(error);
        }
    }
    let success_reason = if execution.fixture {
        "fixture process finished; evidence validated; no provider work or production completion"
    } else if stop_started.is_some() {
        "Codex turn finished after process cleanup."
    } else {
        "Codex turn finished."
    };
    Ok(Outcome {
        success: reason.is_none(),
        stopped,
        reason: reason.unwrap_or_else(|| success_reason.into()),
        exit_code,
        interrupted,
    })
}
fn drain<T: Read>(
    pipe: &mut Option<T>,
    log: &mut File,
    total: &mut u64,
    limit: u64,
    mut observe: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let Some(reader) = pipe.as_mut() else {
        return Ok(());
    };
    let mut buffer = [0; 8192];
    let mut failure = None;
    // Bound work per poll so floods cannot starve cancellation or stdin progress.
    for _ in 0..16 {
        match reader.read(&mut buffer) {
            Ok(0) => {
                *pipe = None;
                break;
            }
            Ok(n) => {
                if *total + n as u64 > limit {
                    failure = Some(
                        "log quota exceeded; output stopped and partial evidence retained".into(),
                    );
                } else {
                    log.write_all(&buffer[..n])
                        .map_err(|e| format!("required log write failed: {e}"))?;
                    *total += n as u64;
                    observe(&buffer[..n])?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) => return Err(format!("pipe read failed: {error}")),
        }
    }
    if let Some(failure) = failure {
        return Err(failure);
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
