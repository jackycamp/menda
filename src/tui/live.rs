//! Network worker for the synchronous terminal loop; never writes the database directly.

use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::BufReader;
use tokio::sync::mpsc;

use crate::ipc::client::{connect_or_start, exchange, send};
use crate::ipc::protocol::MAX_RESPONSE;
use crate::ipc::{Cursor, Operation, Request, Response, ResponseBody, VERSION, read_frame};
use crate::paths::AppPaths;

#[derive(Debug)]
pub(super) enum Update {
    Data(ResponseBody),
    Result(ResponseBody),
    Connection { connected: bool, message: String },
}

#[derive(Debug)]
pub(super) struct Live {
    commands: mpsc::Sender<Request>,
    pub(super) updates: mpsc::Receiver<Update>,
}

impl Live {
    pub(super) fn start(paths: AppPaths) -> Self {
        let (commands, receiver) = mpsc::channel(8);
        let (updates, sender) = mpsc::channel(8);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(worker(paths, receiver, updates)),
                Err(error) => {
                    let _ = updates.blocking_send(Update::Connection {
                        connected: false,
                        message: error.to_string(),
                    });
                }
            }
        });
        Self {
            commands,
            updates: sender,
        }
    }
    pub(super) fn request(&self, operation: Operation) -> Result<()> {
        self.commands
            .try_send(Request {
                version: VERSION,
                request_id: uuid::Uuid::new_v4().to_string(),
                operation,
            })
            .context("connection is busy; try again")
    }
}

async fn worker(
    paths: AppPaths,
    mut commands: mpsc::Receiver<Request>,
    updates: mpsc::Sender<Update>,
) {
    let mut cursor = None;
    let mut pending = None;
    loop {
        let result = session(&paths, &mut commands, &updates, &mut cursor, &mut pending).await;
        match result {
            Ok(()) => return,
            Err(error) => {
                if updates.send(Update::Connection {connected:false,message:format!("Disconnected: {error:#}. Reconnecting; saved tasks and unsaved input retained.")}).await.is_err() {return;}
                tokio::time::sleep(Duration::from_secs(1)).await;
                if commands.is_closed() {
                    return;
                }
            }
        }
    }
}

async fn complete(
    paths: &AppPaths,
    pending: &mut Option<Request>,
    updates: &mpsc::Sender<Update>,
) -> Result<()> {
    if let Some(request) = pending.as_ref() {
        let response = exchange(paths, request).await?;
        updates.send(Update::Result(response.body)).await?;
        *pending = None;
    }
    Ok(())
}

async fn session(
    paths: &AppPaths,
    commands: &mut mpsc::Receiver<Request>,
    updates: &mpsc::Sender<Update>,
    cursor: &mut Option<Cursor>,
    pending: &mut Option<Request>,
) -> Result<()> {
    let mut stream = connect_or_start(paths).await?;
    let config = exchange(
        paths,
        &Request {
            version: VERSION,
            request_id: uuid::Uuid::new_v4().to_string(),
            operation: Operation::GetConfig,
        },
    )
    .await?;
    if let ResponseBody::Error { message, .. } = &config.body {
        anyhow::bail!("{message}");
    }
    updates.send(Update::Data(config.body)).await?;
    let request = Request {
        version: VERSION,
        request_id: uuid::Uuid::new_v4().to_string(),
        operation: Operation::Subscribe {
            after: cursor.clone(),
        },
    };
    send(&mut stream, &request).await?;
    let mut reader = BufReader::new(stream);
    complete(paths, pending, updates).await?;
    loop {
        // Keep this future alive when handling commands: a partly received frame
        // must not be discarded when select chooses an outgoing mutation.
        let receive = read_frame(&mut reader, MAX_RESPONSE);
        tokio::pin!(receive);
        loop {
            tokio::select! {
                frame=&mut receive=> {
                    let frame=frame?.context("daemon closed its event stream")?;
                    let response:Response=serde_json::from_slice(&frame)?;
                    anyhow::ensure!(response.version==VERSION && response.request_id==request.request_id,"subscription protocol mismatch");
                    let next=match &response.body {
                        ResponseBody::Snapshot {cursor,..}|ResponseBody::Events {cursor,..}=>cursor.clone(),
                        ResponseBody::Error {message,..}=>anyhow::bail!("{message}"),
                        _=>anyhow::bail!("unexpected subscription response"),
                    };
                    updates.send(Update::Data(response.body)).await?;
                    *cursor=Some(next);
                    updates.send(Update::Connection {connected:true,message:if paths.mode==crate::core::models::ExecutionMode::Simulation {"Connected to SIMULATION; no real agents or source changes."} else {"Connected. Todo preparation only; real execution is not implemented."}.into()}).await?;
                    break;
                }
                command=commands.recv()=> {
                    let Some(command)=command else { return Ok(()); };
                    *pending=Some(command);
                    complete(paths,pending,updates).await?;
                }
            }
        }
    }
}
