//! Queue terminal lifecycle writes in order. PTY I/O and teardown never wait for IPC.
use crate::ipc::{Operation, Request, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::Result;
use std::sync::mpsc;
use std::time::Duration;

pub(super) struct Reporter(mpsc::Sender<Operation>);
impl Reporter {
    pub(super) fn start(paths: AppPaths) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let runtime = crate::app::runtime()?;
        std::thread::Builder::new()
            .name("menda-terminal-reports".into())
            .spawn(move || {
                for operation in rx {
                    deliver(
                        &client::new_request(operation),
                        |request| runtime.block_on(client::exchange_existing(&paths, request)),
                        std::thread::sleep,
                    );
                }
            })?;
        Ok(Self(tx))
    }
    pub(super) fn send(&self, op: Operation) {
        let _ = self.0.send(op);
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
