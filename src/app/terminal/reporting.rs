//! Queue terminal lifecycle writes in order. PTY I/O and teardown never wait for IPC.
use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub(super) struct Reporter {
    pending: Arc<Mutex<VecDeque<Operation>>>,
    wake: mpsc::SyncSender<()>,
}

// Terminal input conveys the latest submission time. Keep the latest queued
// submission between lifecycle events even if the daemon stays offline.
fn enqueue(queue: &mut VecDeque<Operation>, operation: Operation) {
    if matches!(operation, Operation::SessionEvent { .. })
        && matches!(queue.back(), Some(Operation::SessionEvent { .. }))
    {
        queue.pop_back();
    }
    queue.push_back(operation);
}
impl Reporter {
    pub(super) fn start(paths: AppPaths) -> Result<Self> {
        let (wake, rx) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(VecDeque::new()));
        let queue = Arc::clone(&pending);
        let runtime = crate::app::runtime()?;
        std::thread::Builder::new()
            .name("menda-terminal-reports".into())
            .spawn(move || {
                for () in rx {
                    loop {
                        let operation = queue.lock().expect("terminal report queue").pop_front();
                        let Some(operation) = operation else { break };
                        deliver(
                            &client::new_request(operation),
                            |request| runtime.block_on(client::exchange_existing(&paths, request)),
                            std::thread::sleep,
                        );
                    }
                }
            })?;
        Ok(Self { pending, wake })
    }
    pub(super) fn send(&self, op: Operation) {
        enqueue(&mut self.pending.lock().expect("terminal report queue"), op);
        let _ = self.wake.try_send(());
    }
}

// Keep one request ID across lost replies, including a daemon restart. A terminal
// exit can still correct a provisional interrupted status after reconnection.
fn deliver(
    request: &Request,
    mut exchange: impl FnMut(&Request) -> Result<ResponseBody>,
    mut wait: impl FnMut(Duration),
) {
    let mut delay = Duration::from_millis(200);
    loop {
        match exchange(request) {
            Ok(ResponseBody::Error { code, message })
                if code != "storage_error" && code != "registration_pending" =>
            {
                eprintln!("menda: terminal update rejected: {message}");
                return;
            }
            Ok(ResponseBody::Error { .. }) | Err(_) => {
                wait(delay);
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            Ok(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_submissions_keep_only_the_latest_time_between_start_and_exit() {
        let mut queue = VecDeque::new();
        enqueue(
            &mut queue,
            Operation::InteractiveStarted {
                execution_id: "run".into(),
                pid: 42,
            },
        );
        for time in 1..=1000 {
            enqueue(&mut queue, serde_json::from_value(serde_json::json!({
                "kind":"session_event", "execution_id":"run", "state":"working", "observed_at":time
            })).unwrap());
        }
        enqueue(
            &mut queue,
            Operation::InteractiveExited {
                execution_id: "run".into(),
                exit_code: Some(0),
            },
        );
        assert_eq!(queue.len(), 3);
        assert!(matches!(queue[0], Operation::InteractiveStarted { .. }));
        assert!(matches!(
            queue[1],
            Operation::SessionEvent {
                observed_at: Some(1000),
                ..
            }
        ));
        assert!(matches!(queue[2], Operation::InteractiveExited { .. }));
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
                        1..=8 => anyhow::bail!("daemon offline"),
                        9..=14 => Ok(ResponseBody::Error {
                            code: "storage_error".into(),
                            message: "database busy".into(),
                        }),
                        _ => Ok(ResponseBody::Stopping),
                    }
                },
                |delay| elapsed += delay,
            );
            assert!(elapsed > Duration::from_secs(30));
            assert_eq!(attempts, 15);
        }
    }
}
