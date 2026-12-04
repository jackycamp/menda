use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::{Instant, timeout};

use super::framing::{IO_TIMEOUT, read_frame};
use super::protocol::{MAX_REQUEST, MAX_RESPONSE};
use super::{Operation, Request, Response, ResponseBody, VERSION};
use crate::paths::AppPaths;

/// Send one JSON request from stdin, or keep reading a subscription until disconnect.
pub(crate) fn command(root: PathBuf) -> Result<()> {
    // Read outside the async runtime and bound input before opening application data.
    let mut frame = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_REQUEST as u64 + 1)
        .read_until(b'\n', &mut frame)?;
    if frame.len() > MAX_REQUEST || !frame.ends_with(b"\n") {
        bail!("provide one newline-terminated JSON request of at most 64 KiB on stdin");
    }
    let request: Request = serde_json::from_slice(&frame).context("decoding IPC request")?;
    request
        .validate()
        .map_err(|error| anyhow::anyhow!("{}: {}", error.code, error.message))?;
    let paths = AppPaths::client(&root)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut stream = connect(&paths).await?;
        timeout(IO_TIMEOUT, stream.write_all(&frame)).await??;
        let mut reader = BufReader::new(stream);
        loop {
            let frame = if matches!(request.operation, Operation::Subscribe { .. }) {
                read_frame(&mut reader, MAX_RESPONSE).await?
            } else {
                timeout(IO_TIMEOUT, read_frame(&mut reader, MAX_RESPONSE)).await??
            };
            let frame = frame.context("Menda disconnected; reconnect with the last durable cursor and retry mutations with the same request_id")?;
            let response: Response = serde_json::from_slice(&frame)?;
            if response.version != VERSION || response.request_id != request.request_id { bail!("Menda protocol or request ID mismatch"); }
            io::stdout().lock().write_all(&frame)?;
            io::stdout().lock().flush()?;
            if matches!(response.body, ResponseBody::Error { .. }) { bail!("Menda rejected the request; see JSON error response"); }
            if !matches!(request.operation, Operation::Subscribe { .. }) { return Ok(()); }
        }
    })
}

async fn handshake(mut stream: UnixStream) -> Result<UnixStream> {
    let request = Request {
        version: VERSION,
        request_id: uuid::Uuid::new_v4().to_string(),
        operation: Operation::Ping,
    };
    let mut bytes = serde_json::to_vec(&request)?;
    bytes.push(b'\n');
    timeout(IO_TIMEOUT, stream.write_all(&bytes)).await??;
    let mut reader = BufReader::new(stream);
    let frame = timeout(IO_TIMEOUT, read_frame(&mut reader, MAX_RESPONSE))
        .await??
        .context("Menda closed during handshake")?;
    let response: Response = serde_json::from_slice(&frame)?;
    anyhow::ensure!(
        response.version == VERSION,
        "incompatible Menda protocol (client {VERSION}, service {}). Quit the older Menda or mendad process and open the desktop with the same version as this client.",
        response.version
    );
    match response.body {
        ResponseBody::Pong { .. } if response.request_id == request.request_id => {
            Ok(reader.into_inner())
        }
        _ => bail!("unexpected handshake from the Menda service"),
    }
}

async fn connect(paths: &AppPaths) -> Result<UnixStream> {
    match UnixStream::connect(paths.socket()).await {
        Ok(stream) => handshake(stream).await,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            bail!(
                "Menda is not listening at {}. Open the Menda desktop for this data directory.",
                paths.socket().display()
            )
        }
        Err(error) => Err(error).context("connecting to the Menda desktop"),
    }
}

pub(crate) fn data_directory(args: &[String]) -> Result<(PathBuf, &[String])> {
    if args.first().is_some_and(|arg| arg == "--data-dir") {
        let path = args
            .get(1)
            .context("--data-dir requires an absolute path")?;
        if !Path::new(path).is_absolute() {
            bail!("--data-dir requires an absolute path");
        }
        return Ok((PathBuf::from(path), &args[2..]));
    }
    let home = std::env::var_os("HOME").context("HOME is not set; specify --data-dir")?;
    Ok((PathBuf::from(home).join(".menda"), args))
}

async fn exchange_on(mut stream: UnixStream, request: &Request) -> Result<Response> {
    send(&mut stream, request).await?;
    let frame = timeout(
        IO_TIMEOUT,
        read_frame(&mut BufReader::new(stream), MAX_RESPONSE),
    )
    .await??
    .context("Menda disconnected before reply")?;
    let response: Response = serde_json::from_slice(&frame)?;
    anyhow::ensure!(
        response.version == VERSION && response.request_id == request.request_id,
        "Menda response version or request ID mismatch"
    );
    Ok(response)
}

/// Make a request with a unique ID. Keep that ID when a mutation is retried.
pub(crate) fn new_request(operation: Operation) -> Request {
    Request {
        version: VERSION,
        request_id: uuid::Uuid::new_v4().to_string(),
        operation,
    }
}

#[cfg(feature = "desktop")]
pub(crate) async fn request(paths: &AppPaths, operation: Operation) -> Result<ResponseBody> {
    exchange_body(paths, &new_request(operation)).await
}

#[cfg(feature = "desktop")]
pub(crate) async fn exchange_body(paths: &AppPaths, request: &Request) -> Result<ResponseBody> {
    match exchange_raw(paths, request).await? {
        ResponseBody::Error { message, .. } => bail!("{message}"),
        body => Ok(body),
    }
}

#[cfg(feature = "desktop")]
pub(crate) async fn exchange_raw(paths: &AppPaths, request: &Request) -> Result<ResponseBody> {
    Ok(exchange_on(connect(paths).await?, request).await?.body)
}

/// Read the saved snapshot followed by its ordered event stream.
#[cfg(feature = "desktop")]
pub(crate) struct Subscription {
    reader: BufReader<UnixStream>,
    request_id: String,
}

#[cfg(feature = "desktop")]
impl Subscription {
    /// Subscribe to the running desktop service.
    pub(crate) async fn open(paths: &AppPaths) -> Result<Self> {
        let mut stream = connect(paths).await?;
        let request = new_request(Operation::Subscribe { after: None });
        send(&mut stream, &request).await?;
        Ok(Self {
            reader: BufReader::new(stream),
            request_id: request.request_id,
        })
    }

    pub(crate) async fn next(&mut self) -> Result<ResponseBody> {
        let frame = read_frame(&mut self.reader, MAX_RESPONSE)
            .await?
            .context("Menda closed the subscription")?;
        let reply: Response = serde_json::from_slice(&frame)?;
        anyhow::ensure!(
            reply.version == VERSION && reply.request_id == self.request_id,
            "Menda response version or request ID mismatch"
        );
        match reply.body {
            ResponseBody::Error { message, .. } => bail!("{message}"),
            body => Ok(body),
        }
    }
}

async fn send(stream: &mut UnixStream, request: &Request) -> Result<()> {
    let mut bytes = serde_json::to_vec(request)?;
    bytes.push(b'\n');
    anyhow::ensure!(bytes.len() <= MAX_REQUEST, "request exceeds 64 KiB");
    timeout(IO_TIMEOUT, stream.write_all(&bytes)).await??;
    Ok(())
}

/// Send an operation from an agent session and wait for Menda to acknowledge it.
/// Menda can acknowledge a provider event without changing state.
/// Return an error if the Menda desktop is unavailable.
pub(crate) fn send_from_session(socket: &Path, operation: Operation) -> Result<()> {
    let acknowledged = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(send_agent_operation(socket, operation))?;
    if !acknowledged {
        bail!("Menda desktop is unavailable. Open Menda to send reports. Nothing was saved.");
    }
    Ok(())
}

/// Return false only when the Menda socket is unavailable before delivery.
async fn send_agent_operation(socket: &Path, operation: Operation) -> Result<bool> {
    let request = new_request(operation);
    match deliver(socket, &request).await? {
        Delivery::Denied => match std::env::var_os(super::mailbox::MAILBOX_ENV) {
            Some(path) => {
                let key =
                    std::env::var(super::mailbox::KEY_ENV).context("missing report mailbox key")?;
                super::mailbox::send(&path, &key, &request).await
            }
            None => Ok(false),
        },
        Delivery::Offline => Ok(false),
        Delivery::Saved => Ok(true),
    }
}

pub(super) enum Delivery {
    Saved,
    Offline,
    Denied,
}

/// A connect failure is safe to retry through another transport. After connect,
/// any failure can mean that Menda committed the request and lost its reply.
pub(super) async fn deliver(socket: &Path, request: &Request) -> Result<Delivery> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stream = match UnixStream::connect(socket).await {
            Ok(stream) => stream,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(Delivery::Offline);
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(Delivery::Denied);
            }
            Err(error) => return Err(error.into()),
        };
        match exchange_on(stream, request).await?.body {
            ResponseBody::Error { code, .. }
                if code == "registration_pending" && Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(60)).await;
                continue;
            }
            ResponseBody::Error { message, .. } => bail!("{message}"),
            ResponseBody::Mutation { .. } | ResponseBody::SessionEventIgnored => {
                return Ok(Delivery::Saved);
            }
            _ => bail!("unexpected report response"),
        }
    }
}
