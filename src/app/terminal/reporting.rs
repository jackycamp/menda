//! Queue terminal lifecycle writes in order. PTY I/O and teardown never wait for IPC.
use crate::ipc::{Operation, ResponseBody, client};
use crate::paths::AppPaths;
use anyhow::Result;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) struct Reporter(mpsc::Sender<Operation>);
impl Reporter {
    pub(super) fn start(paths: AppPaths) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let runtime = crate::app::runtime()?;
        std::thread::Builder::new()
            .name("menda-terminal-reports".into())
            .spawn(move || {
                for operation in rx {
                    let request = client::new_request(operation);
                    let deadline = Instant::now() + Duration::from_secs(30);
                    loop {
                        match runtime.block_on(client::exchange_existing(&paths, &request)) {
                            Ok(ResponseBody::Error { message, .. }) => {
                                eprintln!("menda: terminal update rejected: {message}");
                                break;
                            }
                            Ok(_) => break,
                            Err(error) if Instant::now() >= deadline => {
                                eprintln!("menda: terminal update interrupted: {error:#}");
                                break;
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(200)),
                        }
                    }
                }
            })?;
        Ok(Self(tx))
    }
    pub(super) fn send(&self, op: Operation) {
        let _ = self.0.send(op);
    }
}
