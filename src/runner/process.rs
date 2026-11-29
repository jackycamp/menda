//! Runtime process-group ownership is anchored by an unreaped Child, never a stored PID.
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn observe_exit(child: &Child) -> Result<Option<WaitIdStatus>, String> {
    let pid = Pid::from_raw(child.id() as i32).ok_or("invalid child ID")?;
    process::waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map_err(|e| e.to_string())
}
pub(super) fn signal(child: &Child, signal: Signal) -> Result<(), String> {
    let _ = observe_exit(child)?; // ECHILD or unknown ownership never authorizes a signal.
    let group = Pid::from_raw(child.id() as i32).ok_or("invalid owned process group")?;
    process::kill_process_group(group, signal)
        .or_else(|e| {
            if e == rustix::io::Errno::SRCH {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(|e| e.to_string())
}
pub(super) fn nonblocking(fd: &impl std::os::fd::AsFd) -> Result<(), String> {
    let flags = rustix::fs::fcntl_getfl(fd).map_err(|e| e.to_string())?;
    rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK).map_err(|e| e.to_string())
}
/// This bounded OS observation is proof of stopped ordinary group members only.
pub(super) fn live_members(group: u32) -> Result<Vec<u32>, String> {
    Ok(table()?
        .into_iter()
        .filter(|record| record.group == group && !record.zombie)
        .map(|record| record.pid)
        .collect())
}
#[derive(Debug)]
struct Record {
    pid: u32,
    parent: u32,
    group: u32,
    zombie: bool,
}
fn table() -> Result<Vec<Record>, String> {
    let mut command = Command::new("/bin/ps");
    command
        .args(["-axo", "pid=,ppid=,pgid=,stat="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().ok_or("ps output missing")?;
    if let Err(e) = nonblocking(&stdout) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    let result = (|| {
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if bytes.len() + n > 1024 * 1024 {
                        return Err("process observation exceeded 1 MiB".into());
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.to_string()),
            }
            if Instant::now() >= deadline {
                return Err("process observation timed out".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("process observation failed".into());
        }
        let output = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let mut members = Vec::new();
        for line in output.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() != 4 {
                return Err("invalid process observation".into());
            }
            members.push(Record {
                pid: fields[0].parse::<u32>().map_err(|e| e.to_string())?,
                parent: fields[1].parse::<u32>().map_err(|e| e.to_string())?,
                group: fields[2].parse::<u32>().map_err(|e| e.to_string())?,
                zombie: fields[3].starts_with('Z'),
            });
        }
        Ok(members)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
/// Native shell tools can create subordinate groups. Runtime observations exclude false
/// stopped results, but never authorize signalling these PIDs or any saved restart identity.
#[derive(Default)]
pub(super) struct Descendants {
    seen: std::collections::BTreeSet<u32>,
    uncertain: bool,
}
impl Descendants {
    pub(super) fn remember_group_members(&mut self, members: Vec<u32>) {
        // A helper can be reparented before its first descendant observation.
        self.seen.extend(members);
    }

    pub(super) fn observe(&mut self, leader: &Child) -> Result<bool, String> {
        let records = match table() {
            Ok(records) => records,
            Err(error) => {
                self.uncertain = true;
                return Err(error);
            }
        };
        let mut parents = self.seen.clone();
        parents.insert(leader.id());
        loop {
            let previous = parents.len();
            for record in &records {
                if parents.contains(&record.parent) {
                    parents.insert(record.pid);
                }
            }
            if parents.len() == previous {
                break;
            }
        }
        parents.remove(&leader.id());
        self.seen.extend(parents);
        Ok(!self.uncertain
            && !records
                .iter()
                .any(|record| self.seen.contains(&record.pid) && !record.zombie))
    }
}

pub(super) fn birth(pid: u32) -> String {
    #[cfg(target_os = "linux")]
    {
        format!(
            "linux /proc stat: {} | boot: {}",
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .unwrap_or_else(|_| "unavailable".into()),
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .unwrap_or_else(|_| "unavailable".into())
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!(
            "runtime-owned unreaped Child pid={pid}; observed UNIX time {:?}; diagnostic only, no restart signalling authority",
            std::time::SystemTime::now()
        )
    }
}
