//! One concrete subprocess supervisor with bounded raw pipes and runtime-owned process groups.
pub(crate) mod artifacts;
pub(crate) mod preview;
mod process;
pub(crate) use artifacts::log;

use crate::adapters::codex::{Activity, Event, Events};
use crate::core::execution::{Execution, ProcessIdentity, Update};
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
    stop: Arc<AtomicU8>,
    mut update: impl FnMut(Update) -> Result<Execution, String>,
) -> Outcome {
    let result = execute(&execution, &stop, &mut update);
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
    stop: &AtomicU8,
    update: &mut impl FnMut(Update) -> Result<Execution, String>,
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
    let mut child = Command::new(&execution.spec.executable)
        .args(&execution.spec.arguments)
        .current_dir(&execution.spec.directory)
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
    let mut activity = None;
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
    let mut next_observation = Instant::now();
    let mut exit_observed = None;
    loop {
        if native
            && (Instant::now() >= next_observation
                || stop.load(Ordering::SeqCst) != 0
                || stop_started.is_some())
        {
            match descendants.observe(&child) {
                Ok(_) => {}
                Err(error) => {
                    reason
                        .get_or_insert(format!("native descendant observation uncertain: {error}"));
                }
            }
            next_observation = Instant::now() + Duration::from_millis(100);
        }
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
                        match event {
                            Event::SessionStarted(id) => {
                                let saved = update(Update::SessionStarted(id))?;
                                if let Some(lead) = saved.lead
                                    && lead.provider == crate::core::settings::Provider::Codex
                                    && let Some(id) = lead.session_id
                                {
                                    activity = Activity::for_lead(&id, &lead.workspace.path);
                                }
                            }
                            Event::TaskReport(report) => {
                                update(Update::TaskReport(report))?;
                            }
                        }
                        Ok(())
                    })?;
                }
                Ok(())
            },
        ) {
            reason.get_or_insert(error);
        }
        if let Some(activity) = &mut activity {
            observe_child_activity(activity.poll(), update);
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
        let mut clean_up_completed_turn = false;
        if let Some(exit_status) = &exit {
            let normal_native_exit =
                native && reason.is_none() && exit_status.exit_status() == Some(0);
            // Keep the leader unreaped while native helpers close their pipes and exit.
            let settling = normal_native_exit
                && exit_observed.get_or_insert_with(Instant::now).elapsed() < NATIVE_EXIT_SETTLE;
            match process::live_members(child.id()) {
                Ok(members) => {
                    let group_is_live = !members.is_empty();
                    if native && group_is_live {
                        descendants.remember_group_members(members);
                    }
                    // Reap only after the group's lifetime and both output streams are settled.
                    if !group_is_live
                        && stdout.is_none()
                        && stderr.is_none()
                        && (!native || descendants.observe(&child).unwrap_or(false))
                    {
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
                                    "leader exited while descendants remained; owned group terminated".into()
                                } else {
                                    "pipes or native descendants remain after group exit; descendant ownership uncertain".into()
                                }
                            });
                        }
                    }
                }
                Err(error) => {
                    reason.get_or_insert(format!("group termination uncertain: {error}"));
                }
            }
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
            if stopping.elapsed() >= stop_limit {
                if exit.is_some() {
                    status = child.wait().ok();
                }
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Some(activity) = &mut activity {
        observe_child_activity(activity.finish(), update);
    }
    if stdout_log
        .sync_all()
        .and_then(|()| stderr_log.sync_all())
        .is_err()
    {
        reason = Some("required log retention failed".into());
    }
    if !stopped {
        let mut outcome = Outcome::failure(
            format!(
                "{} Termination is unproven. Menda kept ownership.",
                reason.unwrap_or_else(|| "Owned process cleanup did not complete.".into())
            ),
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

fn observe_child_activity(
    observations: Vec<crate::core::run_activity::Observation>,
    update: &mut impl FnMut(Update) -> Result<Execution, String>,
) {
    if !observations.is_empty() {
        // Optional graph evidence must not change the outcome of the provider run.
        let _ = update(Update::ChildActivity(observations));
    }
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
