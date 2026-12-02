//! Single-owner local daemon for task records and supervised provider runs.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use anyhow::Result;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, Semaphore, broadcast, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::ipc::protocol::MAX_REQUEST;
use crate::ipc::{Fault, Operation, Request, Response, ResponseBody, read_frame, write_response};
use crate::paths::AppPaths;
use crate::storage::Database;

/// Caps per-connection input buffers, database waiters, and subscriber tasks.
const MAX_CLIENTS: usize = 64;
/// Notifications carry no state. Lagging subscribers replay durable database events.
const NOTIFICATION_QUEUE: usize = 16;

pub(crate) async fn run(paths: AppPaths) -> Result<()> {
    // Lock before opening SQLite, removing sockets, or starting runtime services.
    let _owner = paths.lock()?;
    let mode = paths.mode;
    let (database, worker) = Database::start(paths.root.join("menda.db"), mode).await?;
    let listener = UnixListener::bind(paths.socket())?;
    std::fs::set_permissions(paths.socket(), std::fs::Permissions::from_mode(0o600))?;
    let (changes, _) = broadcast::channel(NOTIFICATION_QUEUE);
    let wake = Arc::new(Notify::new());
    let (stop_sender, mut stop_receiver) = watch::channel(false);
    let supervisor = tokio::spawn(crate::supervision::run(
        paths.socket(),
        database.clone(),
        wake.clone(),
        changes.clone(),
        stop_receiver.clone(),
    ));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let capacity = Arc::new(Semaphore::new(MAX_CLIENTS));
    let mut clients = JoinSet::new();
    let mut liveness = tokio::time::interval(std::time::Duration::from_secs(3));
    let result = loop {
        tokio::select! {
            _=liveness.tick()=>{if database.reconcile_interactive().await? {let _=changes.send(());}}
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if let Ok(permit) = capacity.clone().try_acquire_owned() {
                            let database = database.clone();
                            let changes = changes.clone();
                            let stop = stop_sender.clone();
                            let wake = wake.clone();
                            clients.spawn(async move {
                                let _permit = permit;
                                if let Err(error) = connection(stream, database, changes, stop, wake, mode).await {
                                    eprintln!("mendad: connection closed: {error:#}");
                                }
                            });
                        }
                    }
                    Err(error) => break Err(error.into()),
                }
            }
            _ = tokio::signal::ctrl_c() => break Ok(()),
            _ = terminate.recv() => break Ok(()),
            _ = stop_receiver.changed() => break Ok(()),
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                if let Err(error) = result { eprintln!("mendad: connection task failed: {error}"); }
            }
        }
    };
    // Disconnect clients, then drain any already accepted database work before
    // releasing ownership. No work is dispatched on shutdown or subsequent start.
    drop(listener);
    let _ = stop_sender.send(true);
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    // A connection can already have sent a database job when shutdown begins.
    // Enqueue this final job after both producers stop so it observes their writes.
    let queued = match supervisor.await {
        Ok(crate::supervision::Exit::Drained) => database.interrupt_queued_run().await,
        Ok(crate::supervision::Exit::FinalizationFailed) => Ok(()),
        Err(error) => Err(error.into()),
    };
    drop(database);
    worker.await?;
    result.and(queued)
}

async fn connection(
    stream: UnixStream,
    database: Database,
    changes: broadcast::Sender<()>,
    stop: watch::Sender<bool>,
    wake: Arc<Notify>,
    mode: crate::core::models::ExecutionMode,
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
                            mode,
                        },
                    ),
                )
                .await?
            }
            Operation::Shutdown => {
                write_response(
                    &mut writer,
                    &Response::new(request.request_id, ResponseBody::Stopping),
                )
                .await?;
                let _ = stop.send(true);
                return Ok(());
            }
            Operation::ReadPreview {
                ref id,
                ref execution_id,
            } => {
                let read = crate::ipc::Request {
                    version: crate::ipc::VERSION,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    operation: Operation::GetExecution {
                        id: id.clone(),
                        execution_id: execution_id.clone(),
                    },
                };
                let record = database.request(read).await?;
                let body = match record.body {
                    ResponseBody::Execution { execution } if execution.interactive() => {
                        Fault::new("preview", "Interactive output belongs to its terminal.").into()
                    }
                    ResponseBody::Execution { execution } => {
                        match tokio::task::spawn_blocking(move || {
                            crate::runner::preview::read(&execution)
                        })
                        .await
                        {
                            Ok(preview) => ResponseBody::Preview { preview },
                            Err(error) => Fault::new("preview", error.to_string()).into(),
                        }
                    }
                    other => other,
                };
                write_response(&mut writer, &Response::new(request.request_id, body)).await?;
            }
            Operation::ReadLog {
                ref execution_id,
                stream,
                offset,
                limit,
            } => {
                let body = match database
                    .execution(Some(execution_id), crate::core::execution::Update::Inspect)
                    .await
                {
                    Ok(Some(execution)) if execution.interactive() => {
                        Fault::new("log", "Interactive output belongs to its terminal.").into()
                    }
                    Ok(Some(execution)) => match tokio::task::spawn_blocking(move || {
                        crate::runner::log(&execution, stream, offset, limit)
                    })
                    .await
                    {
                        Ok(Ok(body)) => body,
                        other => Fault::new("log", format!("log read failed: {other:?}")).into(),
                    },
                    Ok(None) => Fault::new("not_found", "execution missing").into(),
                    Err(error) => Fault::new("execution", error.to_string()).into(),
                };
                write_response(&mut writer, &Response::new(request.request_id, body)).await?;
            }
            Operation::ResetRun { .. } => {
                let body = reset(&database, request.clone()).await;
                // Replay after a failed Reset is harmless: the cursor does not change.
                let _ = changes.send(());
                if matches!(body, ResponseBody::Mutation { .. }) {
                    wake.notify_one();
                }
                write_response(&mut writer, &Response::new(request.request_id, body)).await?;
            }
            Operation::Subscribe { .. } => {
                // Subscribe before taking a snapshot, so changes committed while
                // sending it cannot fall between the snapshot and event stream.
                let mut notifications = changes.subscribe();
                let mut request = request;
                loop {
                    let response = database.request(request.clone()).await?;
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
                let response = database.request(request).await?;
                // A mutation may commit durable intent before a later transaction fails.
                // Wake replay for errors too; an unchanged cursor is harmless.
                if mutation {
                    let _ = changes.send(());
                }
                if mutation
                    && matches!(
                        response.body,
                        ResponseBody::Mutation { .. }
                            | ResponseBody::Project { .. }
                            | ResponseBody::Deleted { .. }
                    )
                {
                    wake.notify_one();
                }
                write_response(&mut writer, &response).await?;
            }
        }
    }
}

/// Allows one Reset at a time, so two Git cleanups never share a workspace.
static RESETS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Reads the plan, checks the process group, cleans Git, then saves. Only the last step
/// changes the database, so any failure keeps the run fenced. When the save fails after
/// the Git cleanup, the fault says where the changes are.
async fn reset(database: &Database, request: Request) -> ResponseBody {
    let _one_at_a_time = RESETS.lock().await;
    let plan = match database.reset_plan(request.clone()).await {
        Ok(crate::recovery::Step::Replay(body)) => return body,
        Ok(crate::recovery::Step::Check(plan)) => plan,
        Err(fault) => return fault.into(),
    };
    let checked = tokio::task::spawn_blocking(move || {
        crate::recovery::check_and_clean(&plan).map(|cleanup| (plan, cleanup))
    })
    .await;
    match checked {
        Ok(Ok((plan, cleanup))) => {
            let cleaned =
                crate::core::execution::describe_cleanup(cleanup.stash.as_ref(), &cleanup.rewind);
            database
                .reset_commit(request, plan, cleanup)
                .await
                .unwrap_or_else(|mut fault| {
                    fault.message = format!(
                        "{} Menda already cleaned the workspace:{cleaned} Try Reset again.",
                        fault.message
                    );
                    fault.into()
                })
        }
        Ok(Err(fault)) => fault.into(),
        Err(error) => Fault::new("internal_error", error.to_string()).into(),
    }
}
