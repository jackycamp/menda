//! Queue terminal lifecycle writes in order without blocking PTY I/O.
use crate::ipc::mailbox::Mailbox;
use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SHUTDOWN_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub(super) struct ReportTicket {
    errors: mpsc::SyncSender<anyhow::Error>,
    cancelled: Arc<AtomicBool>,
}

impl ReportTicket {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn failed(&self, error: anyhow::Error) {
        eprintln!("menda: terminal report failed: {error:#}");
        let _ = self.errors.try_send(error);
    }
}

/// Each pending launch and reporter holds a sender until it finishes writing.
pub(super) struct ReportDrain {
    ticket: ReportTicket,
    finished: mpsc::Receiver<anyhow::Error>,
}

impl ReportDrain {
    pub(super) fn new() -> Self {
        let (errors, finished) = mpsc::sync_channel(1);
        let ticket = ReportTicket {
            errors,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        Self { ticket, finished }
    }

    pub(super) fn ticket(&self) -> ReportTicket {
        self.ticket.clone()
    }

    pub(super) fn finish(self) -> Result<()> {
        self.finish_within(SHUTDOWN_WAIT)
    }

    fn finish_within(self, wait: Duration) -> Result<()> {
        let cancelled = Arc::clone(&self.ticket.cancelled);
        drop(self.ticket);
        let deadline = Instant::now() + wait;
        let mut first_error = None;
        loop {
            let received = deadline
                .checked_duration_since(Instant::now())
                .map_or(Err(mpsc::RecvTimeoutError::Timeout), |remaining| {
                    self.finished.recv_timeout(remaining)
                });
            match received {
                Ok(error) => {
                    first_error.get_or_insert(error);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return first_error.map_or(Ok(()), Err);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    cancelled.store(true, Ordering::Relaxed);
                    anyhow::bail!("Menda timed out while saving final terminal reports")
                }
            }
        }
    }
}

struct PendingReport {
    operation: Operation,
    mailbox: Option<Mailbox>,
}

pub(super) struct Reporter {
    pending: Arc<Mutex<VecDeque<PendingReport>>>,
    wake: mpsc::SyncSender<()>,
}

// Terminal input conveys the latest submission time. Keep the latest queued
// submission between lifecycle events even if the service is unavailable.
fn enqueue(queue: &mut VecDeque<PendingReport>, report: PendingReport) {
    if matches!(report.operation, Operation::SessionEvent { .. })
        && queue
            .back()
            .is_some_and(|previous| matches!(previous.operation, Operation::SessionEvent { .. }))
    {
        queue.pop_back();
    }
    queue.push_back(report);
}
impl Reporter {
    pub(super) fn start(paths: AppPaths, ticket: ReportTicket) -> Result<Self> {
        let (wake, rx) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(VecDeque::new()));
        let queue = Arc::clone(&pending);
        let runtime = crate::app::runtime()?;
        std::thread::Builder::new()
            .name("menda-terminal-reports".into())
            .spawn(move || {
                for () in rx {
                    process_pending(
                        &queue,
                        &ticket,
                        |request| runtime.block_on(client::exchange_raw(&paths, request)),
                        std::thread::sleep,
                    );
                    if ticket.cancelled() {
                        break;
                    }
                }
            })?;
        Ok(Self { pending, wake })
    }
    pub(super) fn send(&self, op: Operation) {
        self.send_with_mailbox(op, None);
    }

    pub(super) fn send_with_mailbox(&self, operation: Operation, mailbox: Option<Mailbox>) {
        enqueue(
            &mut self.pending.lock().expect("terminal report queue"),
            PendingReport { operation, mailbox },
        );
        let _ = self.wake.try_send(());
    }
}

fn process_pending(
    queue: &Mutex<VecDeque<PendingReport>>,
    ticket: &ReportTicket,
    mut exchange: impl FnMut(&Request) -> Result<ResponseBody>,
    mut wait: impl FnMut(Duration),
) {
    while !ticket.cancelled() {
        let Some(PendingReport { operation, mailbox }) =
            queue.lock().expect("terminal report queue").pop_front()
        else {
            return;
        };
        if let Some(mailbox) = mailbox
            && let Err(error) = mailbox.finish()
        {
            ticket.failed(error);
        }
        if let Err(error) = deliver(
            &client::new_request(operation),
            &mut exchange,
            &mut wait,
            || ticket.cancelled(),
        ) {
            ticket.failed(error);
        }
    }
}

// Keep one request ID across lost replies, including a service reconnect. A terminal
// exit can still correct a provisional interrupted status after reconnection.
fn deliver(
    request: &Request,
    mut exchange: impl FnMut(&Request) -> Result<ResponseBody>,
    mut wait: impl FnMut(Duration),
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let mut delay = Duration::from_millis(200);
    while !cancelled() {
        match exchange(request) {
            Ok(ResponseBody::Error { code, message })
                if code != "storage_error" && code != "registration_pending" =>
            {
                anyhow::bail!("terminal update rejected: {message}");
            }
            Ok(ResponseBody::Error { .. }) | Err(_) => {
                wait(delay);
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            Ok(_) => return Ok(()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_submissions_keep_only_the_latest_time_between_start_and_exit() {
        let mut queue = VecDeque::new();
        let mut push = |operation| {
            enqueue(
                &mut queue,
                PendingReport {
                    operation,
                    mailbox: None,
                },
            )
        };
        push(Operation::InteractiveStarted {
            execution_id: "run".into(),
            pid: 42,
        });
        for time in 1..=1000 {
            push(Operation::SessionEvent {
                execution_id: "run".into(),
                provider_session_id: None,
                state: Some(crate::core::execution::Attention::Working),
                observed_at: Some(time),
            });
        }
        push(Operation::InteractiveExited {
            execution_id: "run".into(),
            exit_code: Some(0),
        });
        assert_eq!(queue.len(), 3);
        assert!(matches!(
            queue[0].operation,
            Operation::InteractiveStarted { .. }
        ));
        assert!(matches!(
            queue[1].operation,
            Operation::SessionEvent {
                observed_at: Some(1000),
                ..
            }
        ));
        assert!(matches!(
            queue[2].operation,
            Operation::InteractiveExited { .. }
        ));
    }

    #[test]
    fn registration_and_exit_survive_extended_outages_with_their_original_request_ids() {
        for operation in [
            Operation::InteractiveStarted {
                execution_id: "run".into(),
                pid: 42,
            },
            Operation::InteractiveExited {
                execution_id: "run".into(),
                exit_code: Some(0),
            },
        ] {
            let request = client::new_request(operation);
            let mut attempts = 0;
            let mut elapsed = Duration::ZERO;
            deliver(
                &request,
                |sent| {
                    assert_eq!(sent.request_id, request.request_id);
                    assert_eq!(sent.operation, request.operation);
                    attempts += 1;
                    match attempts {
                        1..=8 => anyhow::bail!("service offline"),
                        9..=14 => Ok(ResponseBody::Error {
                            code: "storage_error".into(),
                            message: "database busy".into(),
                        }),
                        _ => Ok(ResponseBody::SessionEventIgnored),
                    }
                },
                |delay| elapsed += delay,
                || false,
            )
            .expect("terminal report delivered after retries");
            assert!(elapsed > Duration::from_secs(30));
            assert_eq!(attempts, 15);
        }
    }

    #[test]
    fn shutdown_timeout_cancels_retries_and_does_not_send_the_next_operation() {
        let mut drain = Some(ReportDrain::new());
        let ticket = drain.as_ref().expect("live report drain").ticket();
        let start = Operation::InteractiveStarted {
            execution_id: "run".into(),
            pid: 42,
        };
        let exit = Operation::InteractiveExited {
            execution_id: "run".into(),
            exit_code: Some(0),
        };
        let queue = Mutex::new(VecDeque::from([start.clone(), exit.clone()].map(
            |operation| PendingReport {
                operation,
                mailbox: None,
            },
        )));
        let mut operations = Vec::new();

        process_pending(
            &queue,
            &ticket,
            |request| {
                operations.push(request.operation.clone());
                anyhow::bail!("fixture service unavailable");
            },
            |_| {
                let error = drain
                    .take()
                    .expect("one retry wait before cancellation")
                    .finish_within(Duration::ZERO)
                    .expect_err("a blocked writer must time out");
                assert!(error.to_string().contains("timed out"));
            },
        );

        assert_eq!(operations, [start]);
        assert_eq!(
            queue
                .into_inner()
                .expect("report queue")
                .pop_front()
                .expect("undelivered exit")
                .operation,
            exit
        );
    }
}
