//! A per-execution report channel for shells that cannot connect to Unix sockets.
//!
//! The execution owner holds an open directory descriptor. It accepts only complete
//! UUID-named report files and publishes replies relative to that descriptor.
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rustix::fs::{AtFlags, Mode, OFlags, openat, renameat, unlinkat};
use serde::{Deserialize, Serialize};

use super::Request;
use super::protocol::MAX_REQUEST;

// The receiving side runs only in the desktop, which owns interactive sessions.
#[cfg(any(feature = "desktop", test))]
use {
    super::{Operation, client},
    rustix::fs::Dir,
    std::ffi::CStr,
    std::path::{Path, PathBuf},
    std::sync::mpsc,
};

pub(crate) const MAILBOX_ENV: &str = "MENDA_REPORT_MAILBOX";
pub(crate) const KEY_ENV: &str = "MENDA_REPORT_KEY";
const POLL: Duration = Duration::from_millis(60);
#[derive(Serialize, Deserialize)]
enum Reply {
    Saved,
    Offline,
    Error(String),
}

#[cfg(any(feature = "desktop", test))]
/// Dropping the handle stops the receiver. Finishing it accepts a final batch.
pub(crate) struct Mailbox {
    path: PathBuf,
    pub(crate) key: String,
    owner: mpsc::Sender<()>,
    worker: std::thread::JoinHandle<Result<()>>,
}
#[cfg(any(feature = "desktop", test))]
impl Mailbox {
    pub(crate) fn start(socket: PathBuf, execution_id: String) -> Result<Self> {
        Self::start_polling(socket, execution_id, POLL)
    }

    fn start_polling(socket: PathBuf, execution_id: String, poll: Duration) -> Result<Self> {
        let root = tempfile::Builder::new().prefix("menda-report-").tempdir()?;
        std::fs::set_permissions(
            root.path(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )?;
        let path = root.path().to_owned();
        let directory = File::open(&path)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let receiver_key = key.clone();
        let (owner, stop) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("menda-report-mailbox".into())
            .spawn(move || {
                let _root = root;
                loop {
                    let finished = match stop.recv_timeout(poll) {
                        Ok(()) => true,
                        Err(mpsc::RecvTimeoutError::Timeout) => false,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    };
                    if let Err(error) =
                        drain(&directory, &socket, &execution_id, &receiver_key, &runtime)
                    {
                        eprintln!("menda: report mailbox: {error:#}");
                        return Err(error);
                    }
                    if finished {
                        return Ok(());
                    }
                }
            })?;
        Ok(Self {
            path,
            key,
            owner,
            worker,
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn finish(self) -> Result<()> {
        let _ = self.owner.send(());
        self.worker
            .join()
            .map_err(|_| anyhow::anyhow!("Menda report mailbox worker panicked"))?
    }

    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn finish_only_for_test(socket: PathBuf, execution_id: String) -> Result<Self> {
        Self::start_polling(socket, execution_id, Duration::from_secs(3600))
    }

    #[cfg(all(test, feature = "desktop"))]
    pub(crate) fn queue_for_test(&self, request: &Request) -> Result<()> {
        let dir = File::open(&self.path)?;
        publish_signed(
            &dir,
            &format!("{}.request", request.request_id),
            request,
            &self.key,
        )
    }
}

#[cfg(any(feature = "desktop", test))]
fn request_id(name: &CStr) -> Option<uuid::Uuid> {
    let stem = name.to_str().ok()?.strip_suffix(".request")?;
    let id = uuid::Uuid::parse_str(stem).ok()?;
    (id.to_string() == stem).then_some(id)
}
#[cfg(any(feature = "desktop", test))]
fn drain(
    dir: &File,
    socket: &Path,
    execution_id: &str,
    key: &str,
    runtime: &tokio::runtime::Runtime,
) -> Result<()> {
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let Some(id) = request_id(file) else { continue };
        let result = (|| -> Result<Reply> {
            let request: Request = read_signed(dir, file.to_str()?, key)?;
            ensure!(
                request.request_id == id.to_string(),
                "report request ID mismatch"
            );
            ensure!(
                matches!(&request.operation,Operation::ReportTask{execution_id:id,..}|Operation::SessionEvent{execution_id:id,..} if id==execution_id),
                "request is outside this execution"
            );
            Ok(match runtime.block_on(client::deliver(socket, &request))? {
                client::Delivery::Saved => Reply::Saved,
                client::Delivery::Denied | client::Delivery::Offline => Reply::Offline,
            })
        })();
        let reply = result.unwrap_or_else(|error| Reply::Error(format!("{error:#}")));
        let _ = publish_signed(dir, &format!("{id}.reply"), &reply, key);
        let _ = unlinkat(dir, file, AtFlags::empty());
    }
    Ok(())
}

// The directory can be discovered by another process with the same OS user.
// Authenticate both directions without writing the per-launch key to disk.
#[derive(Serialize, Deserialize)]
struct Signed<T> {
    body: T,
    tag: Vec<u8>,
}

fn signature(name: &str, body: &impl Serialize, key: &str) -> Result<hmac::Hmac<sha2::Sha256>> {
    use hmac::Mac;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes())
        .expect("HMAC accepts arbitrary key lengths");
    mac.update(name.as_bytes());
    mac.update(&serde_json::to_vec(body)?);
    Ok(mac)
}
fn publish_signed(dir: &File, name: &str, body: &impl Serialize, key: &str) -> Result<()> {
    use hmac::Mac;
    let tag = signature(name, body, key)?.finalize().into_bytes().to_vec();
    publish(dir, name, &Signed { body, tag })
}
fn read_signed<T: serde::de::DeserializeOwned + Serialize>(
    dir: &File,
    name: &str,
    key: &str,
) -> Result<T> {
    use hmac::Mac;
    let envelope: Signed<T> = read(dir, name, MAX_REQUEST)?;
    signature(name, &envelope.body, key)?
        .verify_slice(&envelope.tag)
        .map_err(|_| anyhow::anyhow!("report mailbox authentication failed"))?;
    Ok(envelope.body)
}

fn read<T: serde::de::DeserializeOwned>(dir: &File, name: &str, limit: usize) -> Result<T> {
    let fd = openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == rustix::process::geteuid().as_raw()
            && meta.len() <= limit as u64,
        "invalid report file"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "report exceeds size limit");
    Ok(serde_json::from_slice(&bytes)?)
}
fn publish(dir: &File, name: &str, value: &impl Serialize) -> Result<()> {
    let tmp = format!("{}.tmp", uuid::Uuid::new_v4());
    let fd = openat(
        dir,
        tmp.as_str(),
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let result = (|| -> Result<()> {
        File::from(fd).write_all(&serde_json::to_vec(value)?)?;
        renameat(dir, tmp.as_str(), dir, name)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = unlinkat(dir, tmp.as_str(), AtFlags::empty());
    }
    result
}
pub(super) async fn send(path: &OsStr, key: &str, request: &Request) -> Result<bool> {
    let dir = File::open(path).context("opening execution report mailbox")?;
    let name = format!("{}.request", request.request_id);
    let reply = format!("{}.reply", request.request_id);
    publish_signed(&dir, &name, request, key)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        match read_signed::<Reply>(&dir, &reply, key) {
            Ok(response) => {
                let _ = unlinkat(&dir, reply.as_str(), AtFlags::empty());
                return match response {
                    Reply::Saved => Ok(true),
                    Reply::Offline => Ok(false),
                    Reply::Error(message) => anyhow::bail!("{message}"),
                };
            }
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {
            }
            Err(error) => return Err(error),
        }
        ensure!(
            Instant::now() < deadline,
            "report acknowledgement timed out; delivery is uncertain"
        );
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_forwards_published_requests_before_the_mailbox_closes() {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;

        let root = tempfile::tempdir_in("/tmp").expect("short isolated socket path");
        let socket = root.path().join("menda.sock");
        let listener = UnixListener::bind(&socket).expect("bind fixture report receiver");
        // An accepted connection can queue its report while the test finishes the mailbox.
        let peer = std::thread::spawn(move || {
            listener.set_nonblocking(true).expect("bound receiver wait");
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "the last report was not forwarded"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("could not accept the forwarded report: {error}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("bound report read");
            let mut frame = String::new();
            BufReader::new(&stream)
                .read_line(&mut frame)
                .expect("read the report");
            let request: Request = serde_json::from_str(&frame).expect("decode the report");
            let reply = crate::ipc::Response::new(
                request.request_id.clone(),
                crate::ipc::ResponseBody::SessionEventIgnored,
            );
            writeln!(
                stream,
                "{}",
                serde_json::to_string(&reply).expect("encode the reply")
            )
            .expect("acknowledge the report");
            request
        });

        let id = uuid::Uuid::new_v4().to_string();
        let mailbox = Mailbox::start(socket, id.clone()).expect("start the isolated mailbox");
        let request = client::new_request(Operation::ReportTask {
            execution_id: id,
            report: crate::core::task_report::Status::Update("Final report".into()).into(),
        });
        let dir = File::open(mailbox.path()).expect("open the report directory");
        publish_signed(
            &dir,
            &format!("{}.request", request.request_id),
            &request,
            &mailbox.key,
        )
        .expect("publish a complete report before quit");
        mailbox.finish().expect("drain the isolated mailbox");
        let forwarded = peer.join().expect("report receiver finished");
        assert_eq!(forwarded.request_id, request.request_id);
        assert_eq!(forwarded.operation, request.operation);
    }

    #[test]
    fn relay_only_forwards_its_own_reports() {
        let root = tempfile::tempdir().unwrap();
        let socket = root.path().join("offline.sock");
        let id = uuid::Uuid::new_v4().to_string();
        let mailbox = Mailbox::start(socket, id.clone()).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let report = |id: String| Operation::ReportTask {
            execution_id: id,
            report: crate::core::task_report::Status::Update("Result".into()).into(),
        };
        let forged = runtime.block_on(send(
            mailbox.path().as_os_str(),
            "different launch",
            &client::new_request(report(id.clone())),
        ));
        assert!(
            forged
                .unwrap_err()
                .to_string()
                .contains("authentication failed")
        );
        for op in [
            report(uuid::Uuid::new_v4().to_string()),
            Operation::Shutdown,
        ] {
            let result = runtime.block_on(send(
                mailbox.path().as_os_str(),
                &mailbox.key,
                &client::new_request(op),
            ));
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("outside this execution")
            );
        }
        assert!(
            !runtime
                .block_on(send(
                    mailbox.path().as_os_str(),
                    &mailbox.key,
                    &client::new_request(report(id))
                ))
                .unwrap()
        );
        mailbox.finish().expect("finish the isolated mailbox");
    }
}
