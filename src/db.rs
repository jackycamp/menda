//! Database: owns the worker thread and sends each call to the store.

mod events;
pub(crate) mod layout;
pub(crate) mod migrations;
pub(crate) mod project;
mod rows;
pub(crate) mod session;
pub(crate) mod store;
pub(crate) mod task;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use anyhow::{Context, Result};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::ipc::{Fault, Request, Response};
use store::Store;

const DATABASE_QUEUE: usize = 32;

enum Job {
    ReconcileInteractive(oneshot::Sender<Result<bool, Fault>>),
    Request(Request, oneshot::Sender<Response>),
}

#[derive(Clone, Debug)]
pub(crate) struct Database {
    sender: mpsc::Sender<Job>,
}

impl Database {
    pub(crate) async fn start(path: PathBuf) -> Result<(Self, JoinHandle<()>)> {
        let (sender, mut receiver) = mpsc::channel::<Job>(DATABASE_QUEUE);
        let (ready_sender, ready_receiver) = oneshot::channel();
        let worker = tokio::task::spawn_blocking(move || {
            let mut store = match Store::open(&path) {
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
                    Job::Request(request, response) => {
                        let body = store.handle(&request).unwrap_or_else(Into::into);
                        let _ = response.send(Response::new(request.request_id, body));
                    }
                }
            }
        });
        ready_receiver
            .await
            .context("database worker stopped during startup")??;
        Ok((Self { sender }, worker))
    }

    // A job fault can be retried. A channel error means the worker is gone.
    pub(crate) async fn reconcile_interactive(&self) -> Result<Result<bool, Fault>> {
        let (tx, rx) = oneshot::channel();
        self.sender
            .send(Job::ReconcileInteractive(tx))
            .await
            .context("database worker unavailable")?;
        rx.await
            .context("database worker stopped before reconciliation completed")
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
