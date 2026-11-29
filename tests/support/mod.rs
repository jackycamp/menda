use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

pub struct Daemon {
    pub directory: tempfile::TempDir,
    children: Vec<Child>,
    pub simulation: bool,
    pub fixture_execution: bool,
}

impl Daemon {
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
            children: vec![],
            simulation: false,
            fixture_execution: false,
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
    pub fn start(&mut self) {
        let log = File::create(
            self.directory
                .path()
                .join(format!("test-daemon-{}.log", self.children.len())),
        )
        .expect("test log");
        let mut command = Command::new(env!("CARGO_BIN_EXE_mendad"));
        if self.simulation {
            command.arg("--simulate");
        }
        if self.fixture_execution {
            command.arg("--fixture-execution");
        }
        self.children.push(
            command
                .arg("--data-dir")
                .arg(self.directory.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .expect("start test daemon"),
        );
    }
    pub fn expect_redundant_start_exit(&mut self) {
        let child = self.children.last_mut().expect("redundant daemon");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(status) = child.try_wait().expect("inspect redundant daemon") {
                assert!(!status.success(), "second daemon must refuse ownership");
                self.children.pop();
                return;
            }
            assert!(
                Instant::now() < deadline,
                "second daemon did not refuse ownership"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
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
        let mut child = self.children.pop().expect("owned daemon process");
        child.kill().expect("kill test-owned daemon");
        child.wait().expect("reap test-owned daemon");
        assert!(
            self.socket().exists(),
            "crash fixture leaves a stale socket"
        );
    }
    pub fn stop(&mut self) {
        let response = self.client().call(&request("shutdown", "stop"));
        assert_eq!(response["kind"], "stopping");
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.socket().exists() {
            assert!(
                Instant::now() < deadline,
                "daemon did not remove socket on clean shutdown"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        for child in &mut self.children {
            let _ = child.wait();
        }
        self.children.clear();
    }
    pub fn cli(&self, value: &Value) -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_menda"));
        if self.simulation {
            command.arg("--simulate");
        }
        if self.fixture_execution {
            command.arg("--fixture-execution");
        }
        let mut child = command
            .arg("--data-dir")
            .arg(self.directory.path())
            .arg("ipc")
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

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(stream) = UnixStream::connect(self.socket()) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            let mut client = Client {
                reader: BufReader::new(stream),
            };
            let mut bytes = request("shutdown", "cleanup").to_string().into_bytes();
            bytes.push(b'\n');
            let _ = client.reader.get_mut().write_all(&bytes);
            let mut line = String::new();
            let _ = client.reader.read_line(&mut line);
        }
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Automatic startup children have their own process group; give them time
        // to release the private socket before the test directory is removed.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.socket().exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub fn request(kind: &str, id: &str) -> Value {
    json!({"version":8,"request_id":id,"kind":kind})
}

pub fn create(daemon: &Daemon, id: &str) -> Value {
    json!({"version":8,"request_id":id,"kind":"create_todo","draft": {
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
