use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(super) use crate::PROTOCOL_VERSION;
use crate::{paths::AppPaths, service::LocalService};
use serde_json::{Value, json};

pub struct Client {
    reader: BufReader<UnixStream>,
}

impl Client {
    pub fn send(&mut self, value: &Value) {
        let mut bytes = serde_json::to_vec(value).expect("encode test request");
        bytes.push(b'\n');
        self.reader
            .get_mut()
            .write_all(&bytes)
            .expect("write test request");
    }
    pub fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.reader
            .read_line(&mut line)
            .expect("read test response");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("invalid response {line:?}: {error}"))
    }
    pub fn call(&mut self, value: &Value) -> Value {
        self.send(value);
        self.receive()
    }
}

pub struct ServiceFixture {
    pub directory: tempfile::TempDir,
    service: Option<LocalService>,
    crash_worker: Option<Child>,
}

impl ServiceFixture {
    pub fn new() -> Self {
        let directory = tempfile::Builder::new()
            .prefix("menda-")
            .tempdir_in("/tmp")
            .expect("isolated data directory");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
            .expect("private test directory");
        let repo = directory.path().join("repo");
        std::fs::create_dir(&repo).expect("fixture repo");
        fixture_git(&repo, &["init", "--quiet", "--initial-branch=main"]);
        fixture_git(
            &repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "Initial",
            ],
        );
        Self {
            directory,
            service: None,
            crash_worker: None,
        }
    }
    pub fn repo_path(&self) -> String {
        self.directory
            .path()
            .join("repo")
            .canonicalize()
            .expect("fixture path")
            .to_string_lossy()
            .into_owned()
    }
    pub fn socket(&self) -> PathBuf {
        self.directory.path().join("run/menda.sock")
    }
    pub fn paths(&self) -> AppPaths {
        AppPaths::prepare(self.directory.path()).expect("fixture data directory")
    }
    pub fn start(&mut self) {
        self.service = Some(LocalService::start(self.paths()).expect("open fixture service"));
    }
    pub fn start_crash_worker(&mut self) {
        self.start_worker_with_stderr(Stdio::inherit());
    }
    pub fn start_worker_with_stderr(&mut self, stderr: Stdio) {
        self.crash_worker = Some(
            service_child(self.directory.path())
                .stderr(stderr)
                .spawn()
                .expect("start test-owned service process"),
        );
    }
    pub fn client(&self) -> Client {
        self.client_with_timeout(Duration::from_secs(3))
    }
    pub fn client_with_timeout(&self, response_timeout: Duration) -> Client {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match UnixStream::connect(self.socket()) {
                Ok(stream) => {
                    stream
                        .set_read_timeout(Some(response_timeout))
                        .expect("read timeout");
                    stream
                        .set_write_timeout(Some(Duration::from_secs(3)))
                        .expect("write timeout");
                    return Client {
                        reader: BufReader::new(stream),
                    };
                }
                Err(error) => {
                    assert!(
                        Instant::now() < deadline,
                        "daemon not ready: {error}; logs: {:?}",
                        fs::read_dir(self.directory.path())
                            .expect("test dir")
                            .map(|entry| entry.expect("entry").path())
                            .collect::<Vec<_>>()
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    pub fn crash(&mut self) {
        let mut child = self.crash_worker.take().expect("owned service process");
        child.kill().expect("kill test-owned service");
        child.wait().expect("reap test-owned service");
        assert!(self.socket().exists(), "crash leaves a stale socket");
    }
    pub fn stop(&mut self) {
        let mut service = self.service.take().expect("running fixture service");
        service
            .quiesce_liveness()
            .expect("pause live fixture service");
        service.stop().expect("clean service shutdown");
        assert!(!self.socket().exists(), "clean shutdown removes the socket");
    }
    pub fn cli(&self, value: &Value) -> Child {
        let path = self.directory.path().to_str().expect("UTF-8 fixture path");
        let mut child = frontend_child(["--data-dir", path, "ipc"])
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start IPC client");
        let mut input = child.stdin.take().expect("client stdin");
        writeln!(input, "{value}").expect("write CLI input");
        child
    }
}

impl Drop for ServiceFixture {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            let _ = service.stop();
        }
        if let Some(mut child) = self.crash_worker.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// Only this test binary can start a service without the desktop. Close its
// stdin for clean shutdown or kill this fixture process to model a crash.
pub(super) fn service_child(root: &Path) -> Command {
    let mut child = fixture_child("service_fixture");
    child
        .env("MENDA_TEST_SERVICE_DIR", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    child
}

#[test]
#[ignore = "subprocess fixture"]
fn service_fixture() {
    let Some(root) = std::env::var_os("MENDA_TEST_SERVICE_DIR") else {
        return;
    };
    let paths = AppPaths::prepare(Path::new(&root)).expect("fixture data directory");
    let service = LocalService::start(paths).expect("start test-owned service");
    std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).expect("wait for fixture parent");
    service.stop().expect("close test-owned service");
}

pub(super) fn frontend_child<'a>(args: impl IntoIterator<Item = &'a str>) -> Command {
    let mut child = fixture_child("frontend_fixture");
    let args = args.into_iter().collect::<Vec<_>>();
    child.env(
        "MENDA_TEST_FRONTEND_ARGS",
        serde_json::to_string(&args).expect("fixture arguments"),
    );
    child
}

fn fixture_child(test: &str) -> Command {
    let mut child = Command::new(std::env::current_exe().expect("fixture test binary"));
    child.args([
        "--exact",
        &format!("service::tests::support::{test}"),
        "--ignored",
        "--nocapture",
    ]);
    child
}

#[test]
#[ignore = "subprocess fixture"]
fn frontend_fixture() {
    let Ok(args) = std::env::var("MENDA_TEST_FRONTEND_ARGS") else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&args).expect("fixture arguments");
    let success = crate::cli::run(std::iter::once("menda".to_owned()).chain(args))
        == std::process::ExitCode::SUCCESS;
    std::process::exit(if success { 0 } else { 1 });
}

pub(super) fn frontend_stdout(stdout: &[u8]) -> &[u8] {
    // The test harness prints one banner before it calls the actual CLI entry point.
    stdout.strip_prefix(b"\nrunning 1 test\n").unwrap_or(stdout)
}

pub fn request(kind: &str, id: &str) -> Value {
    json!({"version":PROTOCOL_VERSION,"request_id":id,"kind":kind})
}

pub fn create(daemon: &ServiceFixture, id: &str) -> Value {
    json!({"version":PROTOCOL_VERSION,"request_id":id,"kind":"create_todo","draft": {
        "repo_path":daemon.repo_path(), "title":"Greeting", "objective":"Add a greeting and a test", "acceptance":"Tests pass"
    }})
}

fn fixture_git(repo: &std::path::Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("fixture Git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
