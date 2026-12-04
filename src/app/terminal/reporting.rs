//! Queue terminal lifecycle writes in order without blocking PTY I/O.
use crate::ipc::mailbox::Mailbox;
use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const SHUTDOWN_WAIT: Duration = Duration::from_secs(15);

pub(super) type ReportTicket = mpsc::SyncSender<anyhow::Error>;

/// Each pending launch and reporter holds a sender until it finishes writing.
pub(super) struct ReportDrain {
    ticket: ReportTicket,
    finished: mpsc::Receiver<anyhow::Error>,
}

impl ReportDrain {
    pub(super) fn new() -> Self {
        let (ticket, finished) = mpsc::sync_channel(1);
        Self { ticket, finished }
    }

    pub(super) fn ticket(&self) -> ReportTicket {
        self.ticket.clone()
    }

    pub(super) fn finish(self) -> Result<()> {
        drop(self.ticket);
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        let mut first_error = None;
        loop {
            match self
                .finished
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(error) => {
                    first_error.get_or_insert(error);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return first_error.map_or(Ok(()), Err);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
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
                let fail = |error| {
                    eprintln!("menda: terminal report failed: {error:#}");
                    let _ = ticket.try_send(error);
                };
                for () in rx {
                    loop {
                        let next = queue.lock().expect("terminal report queue").pop_front();
                        let Some(PendingReport { operation, mailbox }) = next else {
                            break;
                        };
                        if let Some(mailbox) = mailbox
                            && let Err(error) = mailbox.finish()
                        {
                            fail(error);
                        }
                        if let Err(error) = deliver(
                            &client::new_request(operation),
                            |request| runtime.block_on(client::exchange_raw(&paths, request)),
                            std::thread::sleep,
                        ) {
                            fail(error);
                        }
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

// Keep one request ID across lost replies, including a service reconnect. A terminal
// exit can still correct a provisional interrupted status after reconnection.
fn deliver(
    request: &Request,
    mut exchange: impl FnMut(&Request) -> Result<ResponseBody>,
    mut wait: impl FnMut(Duration),
) -> Result<()> {
    let mut delay = Duration::from_millis(200);
    loop {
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
            )
            .expect("terminal report delivered after retries");
            assert!(elapsed > Duration::from_secs(30));
            assert_eq!(attempts, 15);
        }
    }
}
