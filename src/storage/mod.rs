//! Serialized SQLite work, isolated from the async socket runtime.

mod store;

use std::path::PathBuf;

use anyhow::{Context, Result};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::ipc::{Request, Response};
use store::Store;

/// Bounds queued database work even when many clients connect together.
const DATABASE_QUEUE: usize = 32;

enum Job {
    ReconcileInteractive(oneshot::Sender<Result<bool, crate::ipc::Fault>>),
    Dispatch(oneshot::Sender<Result<crate::core::execution::Dispatch, crate::ipc::Fault>>),
    Request(Request, oneshot::Sender<Response>),
    InterruptQueuedRun(oneshot::Sender<Result<(), crate::ipc::Fault>>),
    Execution {
        id: Option<String>,
        update: crate::core::execution::Update,
        response:
            oneshot::Sender<Result<Option<crate::core::execution::Execution>, crate::ipc::Fault>>,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Database {
    sender: mpsc::Sender<Job>,
}

impl Database {
    pub(crate) async fn start(
        path: PathBuf,
        mode: crate::core::models::ExecutionMode,
    ) -> Result<(Self, JoinHandle<()>)> {
        let (sender, mut receiver) = mpsc::channel::<Job>(DATABASE_QUEUE);
        let (ready_sender, ready_receiver) = oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let mut store = match Store::open_with_mode(&path, mode) {
                Ok(store) => {
                    let _ = ready_sender.send(Ok(()));
                    store
                }
                Err(error) => {
                    let _ = ready_sender.send(Err(error));
                    return;
                }
            };
            while let Some(job) = receiver.blocking_recv() {
                match job {
                    Job::ReconcileInteractive(reply) => {
                        let _ = reply.send(store.reconcile_interactive());
                    }
                    Job::Dispatch(response) => {
                        let _ = response.send(store.dispatch());
                    }
                    Job::Request(request, response) => {
                        let body = store.handle(&request).unwrap_or_else(Into::into);
                        let _ = response.send(Response::new(request.request_id, body));
                    }
                    Job::InterruptQueuedRun(response) => {
                        let _ = response.send(store.interrupt_queued_run());
                    }
                    Job::Execution {
                        id,
                        update,
                        response,
                    } => {
                        let _ = response.send(store.execution_job(id.as_deref(), update));
                    }
                }
            }
        });
        ready_receiver
            .await
            .context("database worker stopped during startup")??;
        Ok((Self { sender }, worker))
    }

    pub(crate) async fn reconcile_interactive(&self) -> Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(Job::ReconcileInteractive(tx))
            .await
            .context("database worker unavailable")?;
        rx.await?
            .map_err(|fault| anyhow::anyhow!("{}", fault.message))
    }
    pub(crate) async fn dispatch(&self) -> Result<crate::core::execution::Dispatch> {
        let (sender, receiver) = oneshot::channel();
        self.sender
            .send(Job::Dispatch(sender))
            .await
            .context("database worker unavailable")?;
        receiver
            .await?
            .map_err(|fault| anyhow::anyhow!("{}: {}", fault.code, fault.message))
    }
    pub(crate) async fn execution(
        &self,
        id: Option<&str>,
        update: crate::core::execution::Update,
    ) -> Result<Option<crate::core::execution::Execution>> {
        let (response, receiver) = oneshot::channel();
        self.sender
            .send(Job::Execution {
                id: id.map(str::to_owned),
                update,
                response,
            })
            .await
            .context("database worker unavailable")?;
        receiver
            .await?
            .map_err(|fault| anyhow::anyhow!("{}: {}", fault.code, fault.message))
    }
    pub(crate) async fn interrupt_queued_run(&self) -> Result<()> {
        let (sender, receiver) = oneshot::channel();
        self.sender
            .send(Job::InterruptQueuedRun(sender))
            .await
            .context("database worker unavailable")?;
        receiver
            .await?
            .map_err(|fault| anyhow::anyhow!("{}: {}", fault.code, fault.message))
    }

    pub(crate) async fn request(&self, request: Request) -> Result<Response> {
        let (sender, receiver) = oneshot::channel();
        self.sender
            .send(Job::Request(request, sender))
            .await
            .context("database worker is unavailable")?;
        receiver
            .await
            .context("database worker stopped before replying")
    }
}
