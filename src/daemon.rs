//! Mendaemon: tokio runtime, socket accept loop, liveness checks, start/stop. Not a true daemon
//! for now.

pub(crate) mod dispatch;
mod events;

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, broadcast, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::app_data::AppData;
use crate::db::Database;
use crate::ipc::{
    Fault, MAX_REQUEST, Operation, Request, Response, ResponseBody, read_frame, write_response,
};

// Caps per-connection input buffers, database waiters, and subscriber tasks.
const MAX_CLIENTS: usize = 64;
// Notifications carry no state. Lagging subscribers replay durable database events.
const NOTIFICATION_QUEUE: usize = 16;
const LIVENESS_INTERVAL: Duration = Duration::from_secs(3);

pub(crate) struct Mendaemon {
    shutdown: oneshot::Sender<()>,
    pause_liveness: Option<oneshot::Sender<mpsc::SyncSender<()>>>,
    thread: JoinHandle<Result<()>>,
}

impl Mendaemon {
    // Return only when the socket and database can accept requests.
    pub(crate) fn start(app_data: AppData) -> Result<Self> {
        let (ready, startup) = mpsc::sync_channel(1);
        let (shutdown, stop) = oneshot::channel();
        let (pause_liveness, pause) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("menda-local-service".into())
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(run(app_data, ready, stop, pause))
            })?;
        if startup.recv().is_err() {
            join_daemon(thread)?;
            bail!("Menda service stopped before startup completed");
        }
        Ok(Self {
            shutdown,
            pause_liveness: Some(pause_liveness),
            thread,
        })
    }

    // Finish an in-flight liveness check and prevent new checks. Keep IPC open.
    pub(crate) fn quiesce_liveness(&mut self) -> Result<()> {
        if let Some(pause) = self.pause_liveness.take() {
            let (ready, paused) = mpsc::sync_channel(1);
            pause.send(ready).map_err(|_| {
                anyhow::anyhow!("Menda service stopped before pausing liveness checks")
            })?;
            paused
                .recv()
                .context("Menda service did not finish its liveness check")?;
        }
        Ok(())
    }

    // Disconnect clients and finish queued database work before releasing the lock.
    pub(crate) fn stop(self) -> Result<()> {
        drop(self.shutdown);
        join_daemon(self.thread)
    }
}

fn join_daemon(thread: JoinHandle<Result<()>>) -> Result<()> {
    thread
        .join()
        .map_err(|_| anyhow::anyhow!("Menda service thread panicked"))?
}

async fn run(
    app_data: AppData,
    ready: mpsc::SyncSender<()>,
    stop: oneshot::Receiver<()>,
    pause: oneshot::Receiver<mpsc::SyncSender<()>>,
) -> Result<()> {
    // Lock before opening SQLite, removing sockets, or starting runtime services.
    let _owner = app_data.lock()?;
    let (database, worker) =
        Database::start(app_data.root.join("menda.db"), dispatch::record_change).await?;
    let result = serve(&app_data, &database, ready, stop, pause).await;
    drop(database);
    worker.await.context("joining the Menda database worker")?;
    result
}

async fn serve(
    app_data: &AppData,
    database: &Database,
    ready: mpsc::SyncSender<()>,
    mut stop: oneshot::Receiver<()>,
    pause: oneshot::Receiver<mpsc::SyncSender<()>>,
) -> Result<()> {
    let listener = UnixListener::bind(app_data.socket()).context("binding the Menda socket")?;
    std::fs::set_permissions(app_data.socket(), std::fs::Permissions::from_mode(0o600))?;
    let (changes, _) = broadcast::channel(NOTIFICATION_QUEUE);
    let capacity = Arc::new(Semaphore::new(MAX_CLIENTS));
    let mut clients = JoinSet::new();
    // Poll the database check alongside socket I/O. Waiting for SQLite must not
    // stop the listener from accepting clients, even during reconciliation.
    let liveness = reconcile_sessions(database, &changes, pause);
    tokio::pin!(liveness);
    ready
        .send(())
        .context("desktop stopped during service startup")?;
    let result = loop {
        tokio::select! {
            result = &mut liveness => break result,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if let Ok(permit) = capacity.clone().try_acquire_owned() {
                            let database = database.clone();
                            let changes = changes.clone();
                            clients.spawn(async move {
                                let _permit = permit;
                                if let Err(error) = connection(stream, database, changes).await {
                                    eprintln!("menda: IPC connection closed: {error:#}");
                                }
                            });
                        }
                    }
                    Err(error) => break Err(error.into()),
                }
            }
            _ = &mut stop => break Ok(()),
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                if let Err(error) = result { eprintln!("menda: IPC connection task failed: {error}"); }
            }
        }
    };
    drop(listener);
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    result
}

async fn reconcile_sessions(
    database: &Database,
    changes: &broadcast::Sender<()>,
    mut pause: oneshot::Receiver<mpsc::SyncSender<()>>,
) -> Result<()> {
    let mut interval = tokio::time::interval(LIVENESS_INTERVAL);
    loop {
        tokio::select! {
            biased;
            paused = &mut pause => {
                // We reach this branch only after the previous database job finishes.
                if let Ok(ready) = paused {
                    let _ = ready.send(());
                }
                return std::future::pending().await;
            }
            _ = interval.tick() => match database.reconcile_interactive().await? {
                Ok(true) => { let _ = changes.send(()); }
                Ok(false) => {}
                Err(error) => eprintln!("menda: session liveness check failed: {error}"),
            },
        }
    }
}

async fn connection(
    stream: UnixStream,
    database: Database,
    changes: broadcast::Sender<()>,
) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    loop {
        let frame = match timeout(
            crate::ipc::framing::IDLE_TIMEOUT,
            read_frame(&mut reader, MAX_REQUEST),
        )
        .await
        {
            Ok(Ok(Some(frame))) => frame,
            Ok(Ok(None)) => return Ok(()),
            other => {
                let response = Response::new(
                    String::new(),
                    Fault::new(
                        "invalid_frame",
                        format!("bounded newline-delimited JSON required: {other:?}"),
                    )
                    .into(),
                );
                write_response(&mut writer, &response).await?;
                return Ok(());
            }
        };
        let request: Request = match serde_json::from_slice(&frame) {
            Ok(request) => request,
            Err(error) => {
                write_response(
                    &mut writer,
                    &Response::new(
                        String::new(),
                        Fault::new("invalid_request", error.to_string()).into(),
                    ),
                )
                .await?;
                continue;
            }
        };
        if let Err(error) = request.validate() {
            write_response(
                &mut writer,
                &Response::new(request.request_id, error.into()),
            )
            .await?;
            continue;
        }
        match request.operation {
            Operation::Ping => {
                write_response(
                    &mut writer,
                    &Response::new(
                        request.request_id,
                        ResponseBody::Pong {
                            pid: std::process::id(),
                        },
                    ),
                )
                .await?
            }
            Operation::Subscribe { .. } => {
                // Subscribe before taking a snapshot, so changes committed while
                // sending it cannot fall between the snapshot and event stream.
                let mut notifications = changes.subscribe();
                let mut request = request;
                loop {
                    let response = dispatch::request(&database, request.clone()).await?;
                    let (cursor, more) = match &response.body {
                        ResponseBody::Snapshot { cursor, .. } => (Some(cursor.clone()), false),
                        ResponseBody::Events { cursor, more, .. } => (Some(cursor.clone()), *more),
                        _ => (None, false),
                    };
                    write_response(&mut writer, &response).await?;
                    let Some(cursor) = cursor else {
                        return Ok(());
                    };
                    request.operation = Operation::Subscribe {
                        after: Some(cursor),
                    };
                    if !more {
                        tokio::select! {
                            notification = notifications.recv() => {
                                if matches!(notification, Err(broadcast::error::RecvError::Closed)) { return Ok(()); }
                            }
                            // Detect abandoned subscribers even while no events arrive.
                            disconnected = reader.fill_buf() => {
                                let _ = disconnected?;
                                return Ok(());
                            }
                        }
                    }
                }
            }
            _ => {
                let mutation = request.operation.is_mutation();
                let response = dispatch::request(&database, request).await?;
                // A mutation may commit durable intent before a later transaction fails.
                // Wake replay for errors too; an unchanged cursor is harmless.
                if mutation {
                    let _ = changes.send(());
                }
                write_response(&mut writer, &response).await?;
            }
        }
    }
}

#[cfg(test)]
mod tests;
