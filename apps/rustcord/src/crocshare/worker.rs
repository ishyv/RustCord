//! Sidecar process bridges for bundled `crocshare-ctl.exe` (iroh 1.7 control
//! plane) and `crocshare-worker.exe` (pinned croc v11.7.5 payload transfer).

use crate::crocshare::protocol::ControlMsg;
use serde::Deserialize;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Locates a bundled sidecar binary next to `rustcord.exe`.
pub fn sidecar_path(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let cand = exe.parent()?.join(name);
    cand.is_file().then_some(cand)
}

#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)]
pub struct WorkerEvent {
    pub event: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub tx_id: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub final_path: Option<String>,
    #[serde(default)]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default)]
    pub bps: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

pub struct WorkerHandle {
    stdin: Option<ChildStdin>,
    child: Child,
}

impl WorkerHandle {
    pub fn cancel(&mut self) {
        if let Some(mut s) = self.stdin.take() {
            let _ = s.write_all(b"cancel\n");
            let _ = s.flush();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn is_finished(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

pub fn spawn_worker_send(
    exe: &Path,
    file: &Path,
    tx_id: &str,
    secret: &str,
    expected_sha256: Option<&str>,
    events: Sender<WorkerEvent>,
) -> std::io::Result<WorkerHandle> {
    let mut cmd = Command::new(exe);
    cmd.args(["send", "--file"])
        .arg(file)
        .args(["--tx", tx_id, "--secret", secret, "--no-local"]);
    if let Some(sha) = expected_sha256 {
        cmd.args(["--expected-sha256", sha]);
    }
    spawn_jsonl_worker(cmd, events)
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_worker_receive(
    exe: &Path,
    dir: &Path,
    partial_dir: &Path,
    tx_id: &str,
    secret: &str,
    expected_size: u64,
    expected_sha256: Option<&str>,
    events: Sender<WorkerEvent>,
) -> std::io::Result<WorkerHandle> {
    let mut cmd = Command::new(exe);
    cmd.args(["receive", "--dir"])
        .arg(dir)
        .arg("--partial-dir")
        .arg(partial_dir)
        .args(["--tx", tx_id, "--secret", secret, "--expected-size", &expected_size.to_string(), "--no-local"]);
    if let Some(sha) = expected_sha256 {
        cmd.args(["--expected-sha256", sha]);
    }
    spawn_jsonl_worker(cmd, events)
}

fn spawn_jsonl_worker(mut cmd: Command, events: Sender<WorkerEvent>) -> std::io::Result<WorkerHandle> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(ev) = serde_json::from_str::<WorkerEvent>(&line) {
                    if events.send(ev).is_err() {
                        break;
                    }
                }
            }
        });
    }
    Ok(WorkerHandle { stdin, child })
}

#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)]
pub struct CtlEvent {
    pub event: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub peer: Option<String>,
    #[serde(default)]
    pub msg: Option<ControlMsg>,
    #[serde(default)]
    pub error: Option<String>,
}

pub struct CtlHandle {
    stdin: ChildStdin,
    child: Child,
}

impl CtlHandle {
    pub fn spawn(exe: &Path, key_path: &Path, events: Sender<CtlEvent>) -> std::io::Result<Self> {
        let mut cmd = Command::new(exe);
        cmd.arg("serve").arg("--key").arg(key_path);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| std::io::Error::other("missing stdin"))?;
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(ev) = serde_json::from_str::<CtlEvent>(&line) {
                        if events.send(ev).is_err() {
                            break;
                        }
                    }
                }
            });
        }
        Ok(Self { stdin, child })
    }

    pub fn allow(&mut self, peer: &str) {
        let line = serde_json::json!({"cmd": "allow", "peer": peer}).to_string();
        let _ = writeln!(self.stdin, "{line}");
        let _ = self.stdin.flush();
    }

    pub fn revoke(&mut self, peer: &str) {
        let line = serde_json::json!({"cmd": "revoke", "peer": peer}).to_string();
        let _ = writeln!(self.stdin, "{line}");
        let _ = self.stdin.flush();
    }

    pub fn send(&mut self, id: &str, to: &str, msg: &ControlMsg) {
        let line = serde_json::json!({"cmd": "send", "id": id, "to": to, "msg": msg}).to_string();
        let _ = writeln!(self.stdin, "{line}");
        let _ = self.stdin.flush();
    }
}

impl Drop for CtlHandle {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "{{\"cmd\":\"shutdown\"}}");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
    }
}
