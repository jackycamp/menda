//! Runtime process-group ownership is anchored by an unreaped Child, never a stored PID.
use rustix::process::{self, Pid, Signal, WaitId, WaitIdOptions};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn exited(child: &Child) -> Result<bool, String> {
    let pid = Pid::from_raw(child.id() as i32).ok_or("invalid child ID")?;
    process::waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map(|status| status.is_some())
    .map_err(|e| e.to_string())
}
pub(super) fn signal(child: &Child, signal: Signal) -> Result<(), String> {
    let _ = exited(child)?; // ECHILD or unknown ownership never authorizes a signal.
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
    let mut command = Command::new("/bin/ps");
    command
        .args(["-axo", "pid=,pgid=,stat="])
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
            if fields.len() != 3 {
                return Err("invalid process observation".into());
            }
            let observed_group = fields[1].parse::<u32>().map_err(|e| e.to_string())?;
            if observed_group == group && !fields[2].starts_with('Z') {
                members.push(fields[0].parse::<u32>().map_err(|e| e.to_string())?);
            }
        }
        Ok(members)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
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
