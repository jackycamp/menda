//! Network worker for the synchronous terminal loop; never writes the database directly.

use std::{path::PathBuf, time::Duration};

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
    MainSession(std::result::Result<OpenedSession, String>),
}

#[derive(Debug)]
pub(super) struct OpenedSession {
    pub id: String,
    pub workspace: PathBuf,
}

#[derive(Debug)]
enum Command {
    Request(Request),
    MainSession { id: String, start: bool },
}

#[derive(Debug)]
pub(super) struct Live {
    commands: mpsc::Sender<Command>,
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
            .try_send(Command::Request(request(operation)))
            .context("connection is busy; try again")
    }

    pub(super) fn main_session(&self, id: String, start: bool) -> Result<()> {
        self.commands
            .try_send(Command::MainSession { id, start })
            .context("connection is busy; try again")
    }
}

fn request(operation: Operation) -> Request {
    Request {
        version: VERSION,
        request_id: uuid::Uuid::new_v4().to_string(),
        operation,
    }
}

async fn worker(
    paths: AppPaths,
    mut commands: mpsc::Receiver<Command>,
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
    commands: &mut mpsc::Receiver<Command>,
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
                    updates.send(Update::Connection {connected:true,message:if paths.mode==crate::core::models::ExecutionMode::Simulation {"Connected to SIMULATION; no real agents or source changes."} else {"Connected."}.into()}).await?;
                    break;
                }
                command=commands.recv()=> {
                    match command {
                        Some(Command::Request(request)) => {
                            *pending=Some(request);
                            complete(paths,pending,updates).await?;
                        }
                        Some(Command::MainSession { id, start }) => {
                            let result=main_session(paths,&id,start).await.map_err(|error|format!("{error:#}"));
                            updates.send(Update::MainSession(result)).await?;
                        }
                        None => return Ok(()),
                    }
                }
            }
        }
    }
}

async fn main_session(paths: &AppPaths, id: &str, start: bool) -> Result<OpenedSession> {
    let lock = if start {
        let task = uuid::Uuid::parse_str(id).context("invalid task ID")?;
        let file = crate::paths::private_file(
            &paths
                .root
                .join("run")
                .join(format!("main-session-{task}.lock")),
        )?;
        fs2::FileExt::try_lock_exclusive(&file)
            .context("Another Menda window is starting this session")?;
        Some(file)
    } else {
        None
    };
    let response = lookup(paths, Operation::GetMainSession { id: id.to_owned() }).await?;
    let ResponseBody::MainSession {
        revision,
        workspace,
        title,
        objective,
        session_id,
        ..
    } = response
    else {
        anyhow::bail!("Unexpected response for main session")
    };
    if let Some(id) = session_id {
        return Ok(OpenedSession {
            id,
            workspace: workspace.path,
        });
    }
    anyhow::ensure!(
        lock.is_some(),
        "No main session yet. Press Shift-O to start one."
    );
    tokio::task::spawn_blocking(super::kitty_grid::session_window::check_remote_control)
        .await?
        .map_err(|message| anyhow::anyhow!("No new session created. {message}"))?;
    let context = format!("Menda task: {title}\nObjective: {objective}");
    let session_id = crate::adapters::codex::interactive::create(&workspace.path, &context).await?;
    let response = lookup(
        paths,
        Operation::BindMainSession {
            id: id.to_owned(),
            expected_revision: revision,
            workspace,
            session_id,
        },
    )
    .await?;
    let ResponseBody::MainSession {
        workspace,
        session_id: Some(id),
        ..
    } = response
    else {
        anyhow::bail!("Menda did not save the new session")
    };
    Ok(OpenedSession {
        id,
        workspace: workspace.path,
    })
}

async fn lookup(paths: &AppPaths, operation: Operation) -> Result<ResponseBody> {
    let response = exchange(paths, &request(operation)).await?;
    if let ResponseBody::Error { message, .. } = response.body {
        anyhow::bail!("{message}")
    }
    Ok(response.body)
}
