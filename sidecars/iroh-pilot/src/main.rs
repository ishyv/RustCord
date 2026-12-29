use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};

const ALPN: &[u8] = b"crocshare/ctl/1";
const MAX_FRAME_BYTES: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
struct ControlMsg {
    v: u8,
    kind: String, // "ping" | "offer" | "attempt" | "resume" | "cancel" | "revoke"
    transfer_id: String,
    attempt_id: u32,
    #[serde(default)]
    dm_id: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
    file_name: Option<String>,
    file_size: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
    croc_code: Option<String>,
    sent_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ControlAck {
    v: u8,
    status: String, // "ok" | "rejected"
    transfer_id: String,
    attempt_id: u32,
    echo_kind: String,
    recv_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_decode(s: &str) -> Result<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        bail!("hex length must be even");
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let b = s.as_bytes();
    for i in (0..b.len()).step_by(2) {
        let pair = std::str::from_utf8(&b[i..i + 2]).context("invalid utf-8 in hex")?;
        out.push(u8::from_str_radix(pair, 16).context("invalid hex byte")?);
    }
    Ok(out)
}

fn load_key(path: &str) -> Result<SecretKey> {
    let raw = fs::read_to_string(path).with_context(|| format!("reading key {path}"))?;
    let bytes = hex_decode(&raw)?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("key must be 32 bytes"))?;
    Ok(SecretKey::from_bytes(&arr))
}

fn generate_key(path: &str) -> Result<EndpointId> {
    if Path::new(path).exists() {
        bail!("refusing to overwrite existing key file: {path}");
    }
    let sk = SecretKey::generate();
    fs::write(path, hex_encode(&sk.to_bytes())).with_context(|| format!("writing key {path}"))?;
    Ok(sk.public())
}

fn describe_paths(conn: &Connection) -> String {
    let paths = conn.paths();
    let mut parts = Vec::new();
    for p in paths.iter() {
        let selected = if p.is_selected() { "*" } else { "" };
        parts.push(format!("{selected}{:?}", p.remote_addr()));
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(", ")
    }
}

fn arg_val(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

async fn cmd_keygen(args: &[String]) -> Result<()> {
    let out = arg_val(args, "--out").context("missing --out <path>")?;
    let id = generate_key(&out)?;
    println!("{id}");
    Ok(())
}

async fn cmd_id(args: &[String]) -> Result<()> {
    let key_path = arg_val(args, "--key").context("missing --key <path>")?;
    let sk = load_key(&key_path)?;
    println!("{}", sk.public());
    Ok(())
}

async fn cmd_listen(args: &[String]) -> Result<()> {
    let key_path = arg_val(args, "--key").context("missing --key <path>")?;
    let allow_str = arg_val(args, "--allow").context("missing --allow <endpoint_id>")?;
    let allow: EndpointId = allow_str.parse().context("invalid --allow EndpointId")?;
    let max_ok: usize = arg_val(args, "--max-ok")
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(0); // 0 = run until Ctrl+C
    let timeout_secs: u64 = arg_val(args, "--timeout-secs")
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(180);
    let secret_out = arg_val(args, "--secret-out");

    let sk = load_key(&key_path)?;
    let ep = Endpoint::builder(presets::N0)
        .secret_key(sk)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;

    let _ = tokio::time::timeout(Duration::from_secs(20), ep.online()).await;
    println!("LISTENING id={} allow={} addr={:?}", ep.id(), allow, ep.addr());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut ok_count = 0usize;

    loop {
        let next = tokio::select! {
            inc = ep.accept() => inc,
            _ = tokio::time::sleep_until(deadline) => {
                println!("TIMEOUT after {timeout_secs}s ok={ok_count}");
                break;
            }
            _ = tokio::signal::ctrl_c() => {
                println!("INTERRUPTED ok={ok_count}");
                break;
            }
        };
        let Some(incoming) = next else {
            break;
        };
        let conn = match incoming.await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("ACCEPT_ERR {e}");
                continue;
            }
        };
        let peer = conn.remote_id();
        let path_desc = describe_paths(&conn);
        if peer != allow {
            println!("REJECTED peer={peer} expected={allow} paths=[{path_desc}]");
            conn.close(403u32.into(), b"unauthorized");
            continue;
        }

        let (mut send, mut recv) = match conn.accept_bi().await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("STREAM_ERR peer={peer} {e}");
                continue;
            }
        };
        let data = match recv.read_to_end(MAX_FRAME_BYTES).await {
            Ok(d) => d,
            Err(e) => {
                eprintln!("READ_ERR peer={peer} {e}");
                continue;
            }
        };
        let msg: ControlMsg = match serde_json::from_slice(&data) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("PARSE_ERR peer={peer} {e}");
                continue;
            }
        };
        let ack = ControlAck {
            v: 1,
            status: "ok".to_string(),
            transfer_id: msg.transfer_id.clone(),
            attempt_id: msg.attempt_id,
            echo_kind: msg.kind.clone(),
            recv_ms: now_ms(),
        };
        let bytes = serde_json::to_vec(&ack)?;
        send.write_all(&bytes).await?;
        send.finish()?;
        let _ = tokio::time::timeout(Duration::from_secs(5), send.stopped()).await;
        if let (Some(out_path), Some(code)) = (&secret_out, &msg.croc_code) {
            fs::write(out_path, code).with_context(|| format!("writing secret to {out_path}"))?;
        }
        // Wait briefly so path upgrade info can be observed cleanly
        let final_paths = describe_paths(&conn);
        println!(
            "ACCEPTED peer={peer} kind={} tx={} attempt={} name={:?} size={:?} code_len={} paths=[{final_paths}]",
            msg.kind,
            msg.transfer_id,
            msg.attempt_id,
            msg.file_name,
            msg.file_size,
            msg.croc_code.as_ref().map(|c| c.len()).unwrap_or(0)
        );
        ok_count += 1;
        if max_ok > 0 && ok_count >= max_ok {
            break;
        }
    }

    ep.close().await;
    Ok(())
}

async fn cmd_send(args: &[String]) -> Result<()> {
    let key_path = arg_val(args, "--key").context("missing --key <path>")?;
    let to_str = arg_val(args, "--to").context("missing --to <endpoint_id>")?;
    let to: EndpointId = to_str.parse().context("invalid --to EndpointId")?;
    let kind = arg_val(args, "--kind").unwrap_or_else(|| "offer".to_string());
    let transfer_id = arg_val(args, "--transfer-id").unwrap_or_else(|| "tx-pilot-1".to_string());
    let attempt_id: u32 = arg_val(args, "--attempt")
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(1);
    let file_name = arg_val(args, "--name");
    let file_size: Option<u64> = arg_val(args, "--size").map(|s| s.parse()).transpose()?;
    let croc_code = arg_val(args, "--code");
    let timeout_secs: u64 = arg_val(args, "--timeout-secs")
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(30);
    let expect_reject = has_flag(args, "--expect-reject");

    let sk = load_key(&key_path)?;
    let ep = Endpoint::builder(presets::N0)
        .secret_key(sk)
        .bind()
        .await?;
    let _ = tokio::time::timeout(Duration::from_secs(15), ep.online()).await;

    let t0 = Instant::now();
    let conn = match tokio::time::timeout(Duration::from_secs(timeout_secs), ep.connect(to, ALPN))
        .await
    {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            ep.close().await;
            if expect_reject {
                println!("EXPECTED_REJECT connect_err={e}");
                return Ok(());
            }
            return Err(e.into());
        }
        Err(_) => {
            ep.close().await;
            bail!("connect timed out after {timeout_secs}s");
        }
    };
    let connect_ms = t0.elapsed().as_millis();
    let msg = ControlMsg {
        v: 1,
        kind,
        transfer_id,
        attempt_id,
        dm_id: None,
        message_id: None,
        file_name,
        file_size,
        sha256: None,
        croc_code,
        sent_ms: now_ms(),
    };
    let body = serde_json::to_vec(&msg)?;
    let res: Result<ControlAck> = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        send.write_all(&body).await?;
        send.finish()?;
        let reply = tokio::time::timeout(
            Duration::from_secs(10),
            recv.read_to_end(MAX_FRAME_BYTES),
        )
        .await
        .context("ack timeout")??;
        Ok(serde_json::from_slice(&reply)?)
    }
    .await;

    let paths = describe_paths(&conn);
    let total_ms = t0.elapsed().as_millis();
    match res {
        Ok(ack) => {
            if expect_reject {
                conn.close(0u32.into(), b"unexpected");
                ep.close().await;
                bail!("expected rejection, but peer accepted: {ack:?}");
            }
            println!(
                "ACK status={} tx={} attempt={} kind={} connect_ms={connect_ms} total_ms={total_ms} paths=[{paths}]",
                ack.status, ack.transfer_id, ack.attempt_id, ack.echo_kind
            );
            conn.close(0u32.into(), b"done");
            ep.close().await;
            Ok(())
        }
        Err(e) => {
            conn.close(0u32.into(), b"err");
            ep.close().await;
            if expect_reject {
                println!("EXPECTED_REJECT stream_err={e} paths=[{paths}]");
                return Ok(());
            }
            Err(e)
        }
    }
}

/// Flat stdin command envelope (avoids serde internally-tagged enum buffering
/// so `ControlMsg` fields are deserialized directly from JSON without restrictions).
#[derive(Debug, Deserialize)]
struct RawDaemonCmd {
    cmd: String,
    #[serde(default)]
    peer: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    msg: Option<ControlMsg>,
}

enum DaemonCmd {
    Allow { peer: String },
    Revoke { peer: String },
    Send { id: String, to: String, msg: ControlMsg },
    Shutdown,
}

fn parse_daemon_cmd(line: &str) -> std::result::Result<DaemonCmd, (Option<String>, String)> {
    let raw: RawDaemonCmd = serde_json::from_str(line).map_err(|e| (None, e.to_string()))?;
    match raw.cmd.as_str() {
        "allow" => match raw.peer {
            Some(peer) => Ok(DaemonCmd::Allow { peer }),
            None => Err((raw.id, "missing peer".into())),
        },
        "revoke" => match raw.peer {
            Some(peer) => Ok(DaemonCmd::Revoke { peer }),
            None => Err((raw.id, "missing peer".into())),
        },
        "send" => {
            let id = raw.id.clone().ok_or_else(|| (None, "missing id".into()))?;
            let to = raw.to.ok_or_else(|| (Some(id.clone()), "missing to".into()))?;
            let msg = raw.msg.ok_or_else(|| (Some(id.clone()), "missing msg".into()))?;
            Ok(DaemonCmd::Send { id, to, msg })
        }
        "shutdown" => Ok(DaemonCmd::Shutdown),
        other => Err((raw.id, format!("unknown cmd: {other}"))),
    }
}

fn emit_json(v: &serde_json::Value) {
    println!("{}", v);
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

async fn cmd_serve(args: &[String]) -> Result<()> {
    let key_path = arg_val(args, "--key").context("missing --key <path>")?;
    let sk = if Path::new(&key_path).exists() {
        load_key(&key_path)?
    } else {
        if let Some(parent) = Path::new(&key_path).parent() {
            let _ = fs::create_dir_all(parent);
        }
        let sk = SecretKey::generate();
        fs::write(&key_path, hex_encode(&sk.to_bytes()))?;
        sk
    };
    let ep = Endpoint::builder(presets::N0)
        .secret_key(sk)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await?;
    let allow: Arc<Mutex<HashSet<EndpointId>>> = Arc::new(Mutex::new(HashSet::new()));
    let _ = tokio::time::timeout(Duration::from_secs(20), ep.online()).await;
    emit_json(&serde_json::json!({
        "event": "ready",
        "id": ep.id().to_string(),
    }));

    // Stdin command reader
    let ep_cmd = ep.clone();
    let allow_cmd = allow.clone();
    let (quit_tx, mut quit_rx) = tokio::sync::mpsc::channel::<()>(1);
    tokio::spawn(async move {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let cmd: DaemonCmd = match parse_daemon_cmd(line) {
                Ok(c) => c,
                Err((id, err)) => {
                    emit_json(&serde_json::json!({"event":"cmd_error","id":id,"error":err}));
                    continue;
                }
            };
            match cmd {
                DaemonCmd::Allow { peer } => match peer.parse::<EndpointId>() {
                    Ok(pid) => {
                        allow_cmd.lock().unwrap().insert(pid);
                        emit_json(&serde_json::json!({"event":"allowed","peer":pid.to_string()}));
                    }
                    Err(e) => emit_json(&serde_json::json!({"event":"cmd_error","error":e.to_string()})),
                },
                DaemonCmd::Revoke { peer } => match peer.parse::<EndpointId>() {
                    Ok(pid) => {
                        allow_cmd.lock().unwrap().remove(&pid);
                        emit_json(&serde_json::json!({"event":"revoked","peer":pid.to_string()}));
                    }
                    Err(e) => emit_json(&serde_json::json!({"event":"cmd_error","error":e.to_string()})),
                },
                DaemonCmd::Send { id, to, msg } => {
                    let ep_s = ep_cmd.clone();
                    tokio::spawn(async move {
                        let peer_id: EndpointId = match to.parse() {
                            Ok(p) => p,
                            Err(e) => {
                                emit_json(&serde_json::json!({"event":"send_error","id":id,"error":e.to_string()}));
                                return;
                            }
                        };
                        let res: Result<(ControlAck, String)> = async {
                            let conn = tokio::time::timeout(Duration::from_secs(25), ep_s.connect(peer_id, ALPN))
                                .await
                                .context("connect timeout")??;
                            let (mut send, mut recv) = conn.open_bi().await?;
                            let body = serde_json::to_vec(&msg)?;
                            send.write_all(&body).await?;
                            send.finish()?;
                            let reply = tokio::time::timeout(Duration::from_secs(10), recv.read_to_end(MAX_FRAME_BYTES))
                                .await
                                .context("ack timeout")??;
                            let ack: ControlAck = serde_json::from_slice(&reply)?;
                            let paths = describe_paths(&conn);
                            conn.close(0u32.into(), b"done");
                            Ok((ack, paths))
                        }
                        .await;
                        match res {
                            Ok((ack, paths)) => emit_json(&serde_json::json!({
                                "event": "ack",
                                "id": id,
                                "peer": to,
                                "ack": ack,
                                "paths": paths,
                            })),
                            Err(e) => emit_json(&serde_json::json!({
                                "event": "send_error",
                                "id": id,
                                "peer": to,
                                "error": e.to_string(),
                            })),
                        }
                    });
                }
                DaemonCmd::Shutdown => {
                    let _ = quit_tx.send(()).await;
                    break;
                }
            }
        }
        let _ = quit_tx.send(()).await;
    });

    loop {
        let next = tokio::select! {
            inc = ep.accept() => inc,
            _ = quit_rx.recv() => None,
            _ = tokio::signal::ctrl_c() => None,
        };
        let Some(incoming) = next else {
            break;
        };
        let allow_in = allow.clone();
        tokio::spawn(async move {
            let Ok(conn) = incoming.await else {
                return;
            };
            let peer = conn.remote_id();
            let paths = describe_paths(&conn);
            if !allow_in.lock().unwrap().contains(&peer) {
                emit_json(&serde_json::json!({
                    "event": "rejected",
                    "peer": peer.to_string(),
                    "paths": paths,
                }));
                conn.close(403u32.into(), b"unauthorized");
                return;
            }
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                return;
            };
            let Ok(data) = recv.read_to_end(MAX_FRAME_BYTES).await else {
                return;
            };
            let Ok(msg) = serde_json::from_slice::<ControlMsg>(&data) else {
                return;
            };
            let ack = ControlAck {
                v: 1,
                status: "ok".to_string(),
                transfer_id: msg.transfer_id.clone(),
                attempt_id: msg.attempt_id,
                echo_kind: msg.kind.clone(),
                recv_ms: now_ms(),
            };
            if let Ok(bytes) = serde_json::to_vec(&ack) {
                let _ = send.write_all(&bytes).await;
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_secs(5), send.stopped()).await;
            }
            emit_json(&serde_json::json!({
                "event": "recv",
                "peer": peer.to_string(),
                "paths": describe_paths(&conn),
                "msg": msg,
            }));
        });
    }
    ep.close().await;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        bail!("usage: iroh-pilot <keygen|id|listen|send|serve> [flags]");
    };
    match cmd {
        "keygen" => cmd_keygen(&args[1..]).await,
        "id" => cmd_id(&args[1..]).await,
        "listen" => cmd_listen(&args[1..]).await,
        "send" => cmd_send(&args[1..]).await,
        "serve" => cmd_serve(&args[1..]).await,
        _ => bail!("unknown command: {cmd}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_daemon_commands_including_send_control_msg() {
        let now = now_ms();
        for kind in ["offer", "attempt", "resume", "bind_msg", "cancel", "revoke"] {
            let line = serde_json::json!({
                "cmd": "send",
                "id": format!("tx-1-{kind}"),
                "to": "784c67751d3281f9c07b038b04ef9ead95af707ab7beb38b02b9b1817b635b50",
                "msg": {
                    "v": 1,
                    "kind": kind,
                    "transfer_id": "tx-1",
                    "attempt_id": 1,
                    "dm_id": "856572575558795305",
                    "message_id": null,
                    "file_name": "arke-0.15.2-setup.exe",
                    "file_size": 21846527,
                    "sha256": null,
                    "croc_code": "cs-secret-1234",
                    "sent_ms": now,
                }
            })
            .to_string();
            match parse_daemon_cmd(&line) {
                Ok(DaemonCmd::Send { id, to, msg }) => {
                    assert_eq!(id, format!("tx-1-{kind}"));
                    assert_eq!(to.len(), 64);
                    assert_eq!(msg.kind, kind);
                    assert_eq!(msg.sent_ms, now);
                }
                _ => panic!("failed to parse {kind} send command"),
            }
        }
        assert!(matches!(parse_daemon_cmd(r#"{"cmd":"allow","peer":"abc"}"#), Ok(DaemonCmd::Allow { .. })));
        assert!(matches!(parse_daemon_cmd(r#"{"cmd":"revoke","peer":"abc"}"#), Ok(DaemonCmd::Revoke { .. })));
        assert!(matches!(parse_daemon_cmd(r#"{"cmd":"shutdown"}"#), Ok(DaemonCmd::Shutdown)));
        // Missing msg preserves correlation id in cmd_error.
        let err = parse_daemon_cmd(r#"{"cmd":"send","id":"tx-bad-a1","to":"abc"}"#).err().unwrap();
        assert_eq!(err.0.as_deref(), Some("tx-bad-a1"));
    }

    #[test]
    fn control_ack_roundtrips_u64_timestamp() {
        let ack = ControlAck {
            v: 1,
            status: "ok".into(),
            transfer_id: "tx-1".into(),
            attempt_id: 2,
            echo_kind: "offer".into(),
            recv_ms: now_ms(),
        };
        let bytes = serde_json::to_vec(&ack).unwrap();
        let back: ControlAck = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.recv_ms, ack.recv_ms);
        assert_eq!(back.attempt_id, 2);
    }
}
