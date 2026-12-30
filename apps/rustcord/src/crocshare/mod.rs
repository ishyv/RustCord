//! CrocShare: native RustCord feature for direct oversized-file transfers in
//! 1-on-1 Windows DMs using croc for file data and iroh for authenticated
//! control messages. Ordinary attachments and regular text keep Discord's
//! normal path.

pub mod protocol;
pub mod preview;
pub mod store;
pub mod ui;
pub mod worker;

use crate::crocshare::protocol::{AcceptPayload, ControlMsg, Envelope, InvitePayload, INVITE_TTL_SECS};
use crate::crocshare::store::{CrocShareStore, JobDirection, JobStatus, PairedPeer, PendingInvite, TransferJob};
use crate::crocshare::worker::{CtlEvent, CtlHandle, WorkerEvent, WorkerHandle};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const CTL_EXE: &str = "crocshare-ctl.exe";
pub const WORKER_EXE: &str = "crocshare-worker.exe";
/// hyv-share feature version, independent of RustCord's upstream client
/// version and of the internal signed-build number used by the updater.
pub const VERSION: &str = "1.3.7";

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn fresh_token(prefix: &str) -> String {
    let n: u128 = rand::random();
    format!("{prefix}-{n:024x}")
}

fn sanitize_filename(name: &str) -> String {
    let base = Path::new(name).file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let clean: String = base
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "file".into()
    } else {
        clean
    }
}

/// File queued locally while waiting for the friend to accept a pairing invite.
/// Sent automatically the moment their validated Accept arrives.
#[derive(Clone, Debug)]
pub struct QueuedAfterPair {
    pub dm_id: u64,
    pub source_path: PathBuf,
    pub file_name: String,
    pub file_size: u64,
}

/// Prompt shown when trying to send an oversized file in an unpaired 1-on-1 DM.
#[derive(Clone, Debug)]
pub struct UnpairedPrompt {
    pub channel: u64,
    pub peer_user_id: u64,
    pub file_name: String,
    pub file_size: u64,
    pub can_compress: bool,
    pub pending_files: Vec<QueuedAfterPair>,
}

#[derive(Default)]
pub struct CrocShareState {
    pub store: CrocShareStore,
    pub unpaired_prompt: Option<UnpairedPrompt>,
    pub queued_after_pair: Vec<QueuedAfterPair>,
    account_id: Option<u64>,
    store_path: Option<PathBuf>,
    key_path: Option<PathBuf>,
    managed_override: Option<PathBuf>,
    ctl: Option<CtlHandle>,
    ctl_rx: Option<Receiver<CtlEvent>>,
    workers: HashMap<String, WorkerHandle>,
    pending_secrets: HashMap<String, String>,
    worker_tx: Option<Sender<WorkerEvent>>,
    worker_rx: Option<Receiver<WorkerEvent>>,
    last_usage_check: Option<Instant>,
    last_resume_scan: Option<Instant>,
    pub cached_usage_bytes: u64,
    pub status_line: String,
    /// Local-only players for completed transfer cards (never persisted).
    pub audio_previews: preview::SharedAudioPreviews,
    pub video_previews: preview::SharedVideoPreviews,
    /// Per-message native player key -> verified local video path.
    pub video_sources: std::sync::Arc<std::sync::Mutex<HashMap<String, String>>>,
}

impl CrocShareState {
    pub fn load_default() -> Self {
        let mut s = Self::default();
        if let Some(cfg) = crate::paths::config_dir() {
            s.init_paths(cfg.join("crocshare.json"), cfg.join("crocshare-device.key"));
        }
        s
    }

    /// Isolates trust store, jobs, and device identity per logged-in Discord account.
    pub fn switch_account(&mut self, account_id: u64) {
        if self.account_id == Some(account_id) {
            return;
        }
        self.account_id = Some(account_id);
        for (_, mut h) in self.workers.drain() {
            h.cancel();
        }
        self.pending_secrets.clear();
        self.ctl = None;
        self.ctl_rx = None;
        if let Some(cfg) = crate::paths::config_dir() {
            let dir = cfg.join("accounts").join(account_id.to_string());
            self.init_paths(dir.join("crocshare.json"), dir.join("crocshare-device.key"));
        }
        self.ensure_ctl();
    }

    fn init_paths(&mut self, store_path: PathBuf, key_path: PathBuf) {
        let mut st = CrocShareStore::load(&store_path);
        if let Ok(eid) = protocol::load_or_create_device_key(&key_path) {
            st.own_endpoint_id = Some(eid);
        }
        st.prepare_restart_recovery(now_unix());
        self.store = st;
        self.store_path = Some(store_path);
        self.key_path = Some(key_path);
        self.persist();
    }

    pub fn managed_dir(&self) -> Option<PathBuf> {
        if let Some(p) = &self.managed_override {
            return Some(p.clone());
        }
        crate::paths::cache_dir().map(|c| c.join("CrocShare"))
    }

    pub fn partial_dir(&self) -> Option<PathBuf> {
        self.managed_dir().map(|d| d.join(".crocshare-partial"))
    }

    pub fn outbox_dir(&self) -> Option<PathBuf> {
        self.managed_dir().map(|d| d.join(".crocshare-outbox"))
    }

    pub fn set_managed_override(&mut self, custom: &str) {
        let trimmed = custom.trim();
        self.managed_override = (!trimmed.is_empty()).then(|| PathBuf::from(trimmed));
    }

    pub fn persist(&self) {
        if let Some(p) = &self.store_path {
            let _ = self.store.save(p);
        }
    }

    /// Pumps the completed-media video preview once per app frame, exactly like
    /// RustCord's native attachment player (not only while the card repaints).
    pub fn pump_video_preview(&mut self, ctx: &eframe::egui::Context) {
        if let Ok(mut players) = self.video_previews.lock() {
            for preview in players.values_mut() {
                let preview::LocalVideoPreview { player, audio, .. } = preview;
                if let Some(p) = player.as_mut() {
                    let _ = p.pump(ctx, audio);
                }
            }
        }
    }

    pub fn ensure_ctl(&mut self) {
        if self.ctl.is_some() {
            return;
        }
        let (Some(exe), Some(key_path)) = (worker::sidecar_path(CTL_EXE), self.key_path.clone()) else {
            self.status_line = "Control helper missing".into();
            return;
        };
        if self.store.own_endpoint_id.is_none() {
            if let Ok(eid) = protocol::load_or_create_device_key(&key_path) {
                self.store.own_endpoint_id = Some(eid);
                self.persist();
            }
        }
        let (tx, rx) = mpsc::channel();
        match CtlHandle::spawn(&exe, &key_path, tx) {
            Ok(mut h) => {
                for peer in self.store.paired.values().filter(|p| !p.revoked) {
                    h.allow(&peer.endpoint_id);
                }
                self.ctl = Some(h);
                self.ctl_rx = Some(rx);
                self.status_line = "Ready".into();
            }
            Err(e) => {
                self.status_line = format!("Control start failed: {e}");
            }
        }
    }

    pub fn begin_outgoing_invite(&mut self, dm_id: u64, peer_user_id: u64) -> Option<String> {
        self.ensure_ctl();
        let own_id = self.store.own_endpoint_id.clone()?;
        let invite_id = fresh_token("inv");
        let expires_unix = now_unix() + INVITE_TTL_SECS;
        let payload = InvitePayload {
            invite_id: invite_id.clone(),
            target_user_id: peer_user_id,
            endpoint_id: own_id,
            expires_unix,
        };
        self.store.pending_invites.insert(
            invite_id.clone(),
            PendingInvite {
                invite_id,
                dm_id,
                peer_user_id,
                message_id: 0,
                expires_unix,
                incoming: false,
                peer_endpoint_id: None,
                used: false,
            },
        );
        self.persist();
        Some(protocol::format_invite(&payload))
    }

    pub fn accept_incoming_invite(&mut self, invite_id: &str) -> Option<String> {
        self.ensure_ctl();
        let own_id = self.store.own_endpoint_id.clone()?;
        let now = now_unix();
        let inv = self.store.pending_invites.get_mut(invite_id)?;
        if !inv.incoming || inv.used || now >= inv.expires_unix {
            return None;
        }
        let peer_ep = inv.peer_endpoint_id.clone()?;
        if peer_ep.eq_ignore_ascii_case(&own_id) {
            return None;
        }
        inv.used = true;
        let dm_id = inv.dm_id;
        let peer_user_id = inv.peer_user_id;
        self.store.paired.insert(
            dm_id,
            PairedPeer {
                dm_id,
                peer_user_id,
                endpoint_id: peer_ep.clone(),
                paired_at_unix: now,
                revoked: false,
                auto_download: false,
            },
        );
        if let Some(ctl) = &mut self.ctl {
            ctl.allow(&peer_ep);
        }
        self.persist();
        Some(protocol::format_accept(&AcceptPayload { invite_id: invite_id.to_string(), endpoint_id: own_id }))
    }

    pub fn deny_incoming_invite(&mut self, invite_id: &str) {
        if let Some(inv) = self.store.pending_invites.get_mut(invite_id) {
            inv.used = true;
        }
        self.persist();
    }

    /// Changes the receiver's per-pair download consent setting. Turning it on
    /// also accepts offers already waiting in this chat; turning it off only
    /// affects future offers and never interrupts an approved download.
    pub fn set_auto_download(&mut self, dm_id: u64, enabled: bool) -> bool {
        let Some(peer) = self.store.paired.get_mut(&dm_id).filter(|p| !p.revoked) else {
            return false;
        };
        let changed = peer.auto_download != enabled;
        peer.auto_download = enabled;
        if changed {
            self.persist();
        }
        if enabled {
            let waiting: Vec<String> = self
                .store
                .jobs
                .iter()
                .filter(|j| j.dm_id == dm_id && j.direction == JobDirection::Receive && j.status == JobStatus::AwaitingAcceptance && !j.download_approved)
                .map(|j| j.tx_id.clone())
                .collect();
            for tx_id in waiting {
                self.accept_download(&tx_id);
            }
        }
        true
    }

    /// Receiver explicitly accepts an offered file. The sender is asked for a
    /// fresh croc attempt (existing `resume` control), so the offer secret does
    /// not need to be persisted while the user decides.
    pub fn accept_download(&mut self, tx_id: &str) -> bool {
        let Some((dm_id, attempt_id, message_id, file_name, file_size, sha256)) = self
            .store
            .jobs
            .iter()
            .find(|j| j.tx_id == tx_id && j.direction == JobDirection::Receive && j.status == JobStatus::AwaitingAcceptance && !j.download_approved)
            .map(|j| (j.dm_id, j.attempt_id, j.message_id, j.file_name.clone(), j.file_size, j.sha256.clone()))
        else {
            return false;
        };
        let Some(peer) = self.store.active_peer(dm_id).cloned() else {
            return false;
        };
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
            j.download_approved = true;
            j.last_error = None;
            j.bps = 0;
            j.attempt_started_unix = now_unix();
            j.next_retry_unix = 0;
        }
        self.persist();
        self.ensure_ctl();
        if let Some(ctl) = &mut self.ctl {
            ctl.send(
                &format!("resume-{tx_id}"),
                &peer.endpoint_id,
                &ControlMsg {
                    v: 1,
                    kind: "resume".into(),
                    transfer_id: tx_id.to_string(),
                    attempt_id,
                    dm_id: Some(dm_id.to_string()),
                    message_id: message_id.map(|m| m.to_string()),
                    file_name: Some(file_name),
                    file_size: Some(file_size),
                    sha256,
                    croc_code: None,
                    sent_ms: now_ms(),
                },
            );
        }
        true
    }

    /// Receiver refuses an offered file before any payload transfer starts.
    pub fn decline_download(&mut self, tx_id: &str) -> bool {
        let Some((dm_id, attempt_id, message_id, file_name, file_size, sha256)) = self
            .store
            .jobs
            .iter()
            .find(|j| j.tx_id == tx_id && j.direction == JobDirection::Receive && j.status == JobStatus::AwaitingAcceptance && !j.download_approved)
            .map(|j| (j.dm_id, j.attempt_id, j.message_id, j.file_name.clone(), j.file_size, j.sha256.clone()))
        else {
            return false;
        };
        let peer = self.store.active_peer(dm_id).cloned();
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
            j.status = JobStatus::Declined;
            j.bps = 0;
            j.last_error = None;
            j.next_retry_unix = 0;
        }
        self.persist();
        if let Some(ctl) = &mut self.ctl {
            if let Some(peer) = peer {
                ctl.send(
                    &format!("cancel-{tx_id}"),
                    &peer.endpoint_id,
                    &ControlMsg {
                        v: 1,
                        kind: "cancel".into(),
                        transfer_id: tx_id.to_string(),
                        attempt_id,
                        dm_id: Some(dm_id.to_string()),
                        message_id: message_id.map(|m| m.to_string()),
                        file_name: Some(file_name),
                        file_size: Some(file_size),
                        sha256,
                        croc_code: None,
                        sent_ms: now_ms(),
                    },
                );
            }
        }
        true
    }

    /// The receiver removed a completed file locally. Ask the sender for a
    /// fresh attempt under the same `tx_id`, so this timeline card moves from
    /// "missing" back to progress and then completed without a new message.
    pub fn request_retransfer(&mut self, tx_id: &str) -> bool {
        let Some((dm_id, attempt_id, message_id, file_name, file_size, sha256)) = self
            .store
            .jobs
            .iter()
            .find(|j| {
                j.tx_id == tx_id
                    && j.direction == JobDirection::Receive
                    && j.status == JobStatus::Completed
                    && j.final_path.as_ref().is_none_or(|p| !p.exists())
            })
            .map(|j| (j.dm_id, j.attempt_id, j.message_id, j.file_name.clone(), j.file_size, j.sha256.clone()))
        else {
            return false;
        };
        let Some(peer) = self.store.active_peer(dm_id).cloned() else {
            return false;
        };
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id && j.direction == JobDirection::Receive) {
            j.last_error = Some("Re-transfer requested — waiting for your friend…".into());
        }
        self.persist();
        self.ensure_ctl();
        if let Some(ctl) = &mut self.ctl {
            ctl.send(
                &format!("retransfer-{tx_id}-{}", now_ms()),
                &peer.endpoint_id,
                &ControlMsg {
                    v: 1,
                    kind: "retransfer".into(),
                    transfer_id: tx_id.to_string(),
                    attempt_id,
                    dm_id: Some(dm_id.to_string()),
                    message_id: message_id.map(|m| m.to_string()),
                    file_name: Some(file_name),
                    file_size: Some(file_size),
                    sha256,
                    croc_code: None,
                    sent_ms: now_ms(),
                },
            );
        }
        true
    }

    /// Receiver already has this exact content (same SHA-256) in the managed
    /// folder. Confirm the new timeline message without transferring payload
    /// bytes again. The sender stops its croc worker on this receipt.
    #[allow(clippy::too_many_arguments)]
    fn notify_already_have(&mut self, peer: &PairedPeer, tx_id: &str, attempt_id: u32, message_id: Option<u64>, file_name: &str, file_size: u64, sha256: Option<&str>) {
        self.ensure_ctl();
        if let Some(ctl) = &mut self.ctl {
            ctl.send(
                &format!("reuse-{tx_id}"),
                &peer.endpoint_id,
                &ControlMsg {
                    v: 1,
                    kind: "already_have".into(),
                    transfer_id: tx_id.to_string(),
                    attempt_id,
                    dm_id: Some(peer.dm_id.to_string()),
                    message_id: message_id.map(|m| m.to_string()),
                    file_name: Some(file_name.to_string()),
                    file_size: Some(file_size),
                    sha256: sha256.map(str::to_string),
                    croc_code: None,
                    sent_ms: now_ms(),
                },
            );
        }
    }

    /// Binds a confirmed Discord message ID to any CrocShare job that was sent
    /// alongside that message's caption, and notifies the paired peer over iroh.
    pub fn on_confirmed_nonce(&mut self, dm_id: u64, nonce: &str, confirmed_msg_id: u64) {
        let mut bound = Vec::new();
        for j in &mut self.store.jobs {
            if j.dm_id == dm_id && j.pending_nonce.as_deref() == Some(nonce) && j.message_id.is_none() {
                j.message_id = Some(confirmed_msg_id);
                j.pending_nonce = None;
                bound.push((j.tx_id.clone(), j.attempt_id));
            }
        }
        if bound.is_empty() {
            return;
        }
        self.persist();
        if let Some(peer) = self.store.active_peer(dm_id).cloned() {
            self.ensure_ctl();
            if let Some(ctl) = &mut self.ctl {
                for (tx_id, att) in bound {
                    ctl.send(
                        &format!("bind-{tx_id}"),
                        &peer.endpoint_id,
                        &ControlMsg {
                            v: 1,
                            kind: "bind_msg".into(),
                            transfer_id: tx_id,
                            attempt_id: att,
                            dm_id: Some(dm_id.to_string()),
                            message_id: Some(confirmed_msg_id.to_string()),
                            file_name: None,
                            file_size: None,
                            sha256: None,
                            croc_code: None,
                            sent_ms: now_ms(),
                        },
                    );
                }
            }
        }
    }

    /// Intercepts confirmed Discord message envelopes BEFORE channel store trimming.
    pub fn on_confirmed_message(&mut self, env: &Envelope, content: &str, my_user_id: u64) -> Vec<QueuedAfterPair> {
        let now = now_unix();
        if env.author_id == my_user_id {
            if let Some(p) = protocol::parse_invite(content) {
                if let Some(inv) = self.store.pending_invites.get_mut(&p.invite_id) {
                    if inv.message_id == 0 {
                        inv.message_id = env.message_id;
                        self.persist();
                    }
                }
            }
            return Vec::new();
        }
        if let Some(p) = protocol::validate_invite(env, content, env.dm_id, my_user_id, now) {
            if !self.store.pending_invites.contains_key(&p.invite_id) {
                self.store.pending_invites.insert(
                    p.invite_id.clone(),
                    PendingInvite {
                        invite_id: p.invite_id,
                        dm_id: env.dm_id,
                        peer_user_id: env.author_id,
                        message_id: env.message_id,
                        expires_unix: p.expires_unix,
                        incoming: true,
                        peer_endpoint_id: Some(p.endpoint_id),
                        used: false,
                    },
                );
                self.persist();
            }
            return Vec::new();
        }
        if let Some(own_id) = self.store.own_endpoint_id.clone() {
            let mut matched: Option<(String, u64, u64, String)> = None;
            for (id, inv) in &self.store.pending_invites {
                if !inv.incoming && !inv.used {
                    if let Some(acc) = protocol::validate_accept(
                        env,
                        content,
                        inv.dm_id,
                        inv.peer_user_id,
                        &inv.invite_id,
                        inv.message_id,
                        &own_id,
                        inv.expires_unix,
                        now,
                    ) {
                        matched = Some((id.clone(), inv.dm_id, inv.peer_user_id, acc.endpoint_id));
                        break;
                    }
                }
            }
            if let Some((id, dm_id, peer_user_id, peer_ep)) = matched {
                if let Some(inv) = self.store.pending_invites.get_mut(&id) {
                    inv.used = true;
                }
                self.store.paired.insert(
                    dm_id,
                    PairedPeer { dm_id, peer_user_id, endpoint_id: peer_ep.clone(), paired_at_unix: now, revoked: false, auto_download: false },
                );
                if let Some(ctl) = &mut self.ctl {
                    ctl.allow(&peer_ep);
                }
                self.persist();
                // Auto-send any oversized files queued when the user sent this pairing invite.
                let ready: Vec<QueuedAfterPair> = {
                    let mut stay = Vec::new();
                    let mut go = Vec::new();
                    for q in self.queued_after_pair.drain(..) {
                        if q.dm_id == dm_id {
                            go.push(q);
                        } else {
                            stay.push(q);
                        }
                    }
                    self.queued_after_pair = stay;
                    go
                };
                // The app anchors these queued files to one invisible Discord
                // placeholder message using a fresh nonce, then starts them.
                return ready;
            }
        }
        Vec::new()
    }

    /// Materializes an in-memory oversized image upload to a private local file so
    /// croc can send and resume it cleanly across restarts.
    pub fn materialize_memory_upload(&self, tx_id: &str, name: &str, bytes: &[u8]) -> Option<PathBuf> {
        let dir = self.outbox_dir()?.join(tx_id);
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(sanitize_filename(name));
        std::fs::write(&path, bytes).ok()?;
        Some(path)
    }

    /// Starts sending a local file (from disk or materialized memory) to a paired friend.
    pub fn start_send(
        &mut self,
        dm_id: u64,
        pending_nonce: Option<String>,
        source_path: PathBuf,
        file_name: String,
        file_size: u64,
    ) -> Option<String> {
        let peer = self.store.active_peer(dm_id)?.clone();
        self.ensure_ctl();
        let tx_id = fresh_token("tx");
        let secret = fresh_token("cs");
        let mtime = store::file_mtime_secs(&source_path);
        let job = TransferJob {
            tx_id: tx_id.clone(),
            dm_id,
            peer_user_id: peer.peer_user_id,
            message_id: None,
            pending_nonce,
            direction: JobDirection::Send,
            file_name: file_name.clone(),
            file_size,
            source_path: Some(source_path.clone()),
            source_mtime_secs: mtime,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 0,
            bps: 0,
            status: JobStatus::Queued,
            last_error: None,
            created_unix: now_unix(),
            attempt_started_unix: now_unix(),
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        };
        self.store.jobs.push(job);
        self.persist();

        self.start_staged_send(&tx_id, &source_path, &secret, None);
        Some(tx_id)
    }

    /// Stages a send attempt: launches `crocshare-worker.exe send` first so the
    /// file hash finishes and the relay room is ready before the `iroh` offer goes out.
    fn start_staged_send(&mut self, tx_id: &str, source_path: &Path, secret: &str, sha: Option<&str>) {
        if let Some(mut old) = self.workers.remove(tx_id) {
            old.cancel();
        }
        self.pending_secrets.insert(tx_id.to_string(), secret.to_string());
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
            j.status = JobStatus::Preparing;
            j.attempt_started_unix = now_unix();
            j.last_error = None;
        }
        self.persist();
        self.launch_send_worker(tx_id, source_path, secret, sha);
    }

    fn send_offer_control(&mut self, tx_id: &str, secret: &str) {
        let Some((dm_id, attempt_id, message_id, file_name, file_size, sha256)) = self
            .store
            .jobs
            .iter()
            .find(|j| j.tx_id == tx_id && !j.status.is_terminal())
            .map(|j| {
                (
                    j.dm_id,
                    j.attempt_id,
                    j.message_id,
                    j.file_name.clone(),
                    j.file_size,
                    j.sha256.clone(),
                )
            })
        else {
            return;
        };
        let Some(peer_ep) = self.store.active_peer(dm_id).map(|p| p.endpoint_id.clone()) else {
            return;
        };
        self.ensure_ctl();
        let kind = if attempt_id == 1 { "offer" } else { "attempt" };
        let msg = ControlMsg {
            v: 1,
            kind: kind.into(),
            transfer_id: tx_id.to_string(),
            attempt_id,
            dm_id: Some(dm_id.to_string()),
            message_id: message_id.map(|m| m.to_string()),
            file_name: Some(file_name),
            file_size: Some(file_size),
            sha256,
            croc_code: Some(secret.to_string()),
            sent_ms: now_ms(),
        };
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
            j.status = JobStatus::ConnectingPeer;
            j.attempt_started_unix = now_unix();
        }
        self.persist();
        if let Some(ctl) = &mut self.ctl {
            ctl.send(&format!("{tx_id}-a{attempt_id}"), &peer_ep, &msg);
        }
    }

    fn launch_send_worker(&mut self, tx_id: &str, file: &Path, secret: &str, sha: Option<&str>) {
        let Some(exe) = worker::sidecar_path(WORKER_EXE) else {
            self.pending_secrets.remove(tx_id);
            if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                j.status = JobStatus::Error;
                j.last_error = Some("Transfer helper missing".into());
            }
            self.persist();
            return;
        };
        let tx = self.ensure_worker_channel();
        match worker::spawn_worker_send(&exe, file, tx_id, secret, sha, tx) {
            Ok(handle) => {
                self.workers.insert(tx_id.to_string(), handle);
            }
            Err(e) => {
                self.pending_secrets.remove(tx_id);
                if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                    j.status = JobStatus::Paused;
                    j.last_error = Some(format!("Couldn't start sender: {e}"));
                    j.schedule_retry(now_unix());
                }
                self.persist();
            }
        }
    }

    fn launch_receive_worker(&mut self, tx_id: &str, secret: &str, expected_size: u64, sha: Option<&str>) {
        if let Some(mut old) = self.workers.remove(tx_id) {
            old.cancel();
        }
        let (Some(exe), Some(dir), Some(partial)) = (worker::sidecar_path(WORKER_EXE), self.managed_dir(), self.partial_dir()) else {
            return;
        };
        // Check combined free disk space for all outstanding + ongoing downloads.
        let combined_need = self.store.outstanding_download_bytes(0).max(expected_size);
        let required = combined_need.saturating_add(store::safety_margin(combined_need));
        if let Some(free) = store::free_disk_bytes(&dir) {
            if free < required {
                if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                    j.status = JobStatus::Paused;
                    j.last_error = Some(format!("Not enough free disk space (need {}, have {})", store::human_size(required), store::human_size(free)));
                    j.schedule_retry(now_unix());
                }
                self.persist();
                return;
            }
        }
        let tx = self.ensure_worker_channel();
        if let Ok(handle) = worker::spawn_worker_receive(&exe, &dir, &partial, tx_id, secret, expected_size, sha, tx) {
            self.workers.insert(tx_id.to_string(), handle);
            if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                j.status = JobStatus::WaitingPeer;
                j.attempt_started_unix = now_unix();
                j.last_error = None;
            }
            self.persist();
        }
    }

    fn ensure_worker_channel(&mut self) -> Sender<WorkerEvent> {
        if let Some(tx) = &self.worker_tx {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        self.worker_tx = Some(tx.clone());
        self.worker_rx = Some(rx);
        tx
    }

    pub fn cancel_job(&mut self, tx_id: &str) {
        self.pending_secrets.remove(tx_id);
        if let Some(mut h) = self.workers.remove(tx_id) {
            h.cancel();
        }
        let peer_notify = self.store.jobs.iter().find(|j| j.tx_id == tx_id).and_then(|j| {
            let p = self.store.active_peer(j.dm_id)?;
            Some((p.endpoint_id.clone(), j.attempt_id))
        });
        if self.store.cancel_job(tx_id) {
            if let (Some(ctl), Some((ep, att))) = (&mut self.ctl, peer_notify) {
                ctl.send(
                    &format!("cancel-{tx_id}"),
                    &ep,
                    &ControlMsg {
                        v: 1,
                        kind: "cancel".into(),
                        transfer_id: tx_id.to_string(),
                        attempt_id: att,
                        dm_id: None,
                        message_id: None,
                        file_name: None,
                        file_size: None,
                        sha256: None,
                        croc_code: None,
                        sent_ms: now_ms(),
                    },
                );
            }
            self.persist();
        }
    }

    pub fn revoke_dm(&mut self, dm_id: u64) {
        self.queued_after_pair.retain(|q| q.dm_id != dm_id);
        let ep = self.store.paired.get(&dm_id).map(|p| p.endpoint_id.clone());
        let tx_ids: Vec<String> = self
            .store
            .jobs
            .iter()
            .filter(|j| j.dm_id == dm_id && !j.status.is_terminal())
            .map(|j| j.tx_id.clone())
            .collect();
        for tx_id in tx_ids {
            if let Some(mut h) = self.workers.remove(&tx_id) {
                h.cancel();
            }
        }
        if let (Some(ctl), Some(ep)) = (&mut self.ctl, ep) {
            ctl.send(
                &format!("revoke-{dm_id}"),
                &ep,
                &ControlMsg {
                    v: 1,
                    kind: "revoke".into(),
                    transfer_id: format!("dm-{dm_id}"),
                    attempt_id: 0,
                    dm_id: Some(dm_id.to_string()),
                    message_id: None,
                    file_name: None,
                    file_size: None,
                    sha256: None,
                    croc_code: None,
                    sent_ms: now_ms(),
                },
            );
            ctl.revoke(&ep);
        }
        self.store.revoke_dm(dm_id);
        self.persist();
    }

    /// Non-blocking drain of control & worker events + auto-resume scheduler.
    pub fn tick(&mut self) -> bool {
        self.ensure_ctl();
        let mut dirty = false;
        let ctl_events: Vec<CtlEvent> = self.ctl_rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for ev in ctl_events {
            dirty = true;
            match ev.event.as_str() {
                "ready" => {
                    if let Some(id) = ev.id {
                        self.store.own_endpoint_id = Some(id);
                        self.persist();
                    }
                    self.status_line = "Online".into();
                }
                "recv" => {
                    if let (Some(peer_ep), Some(msg)) = (ev.peer, ev.msg) {
                        self.handle_control_msg(&peer_ep, msg);
                    }
                }
                "ack" => {
                    if let Some(req_id) = ev.id {
                        let tx_prefix = req_id.split("-a").next().unwrap_or(&req_id);
                        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_prefix && !j.status.is_terminal()) {
                            if j.status == JobStatus::ConnectingPeer {
                                j.status = JobStatus::WaitingPeer;
                                j.attempt_started_unix = now_unix();
                                j.last_error = None;
                            }
                        }
                        self.persist();
                    }
                }
                "send_error" | "cmd_error" => {
                    let err_txt = ev.error.unwrap_or_else(|| "Control delivery failed".into());
                    log::warn!("crocshare ctl {} peer={:?} id={:?}: {err_txt}", ev.event, ev.peer, ev.id);
                    self.status_line = format!("Send issue: {err_txt}");
                    if let Some(req_id) = ev.id {
                        // A failed offer/attempt (`<tx>-a<n>`) or acceptance
                        // request (`resume-<tx>`) is a transport fault, not a
                        // terminal transfer result. Match against known job IDs
                        // instead of splitting on "-a": hexadecimal tx IDs may
                        // themselves begin with "a".
                        let target = self.retry_target_for_request(&req_id);
                        if let Some(tx_id) = target {
                            self.fail_and_schedule_retry(&tx_id, format!("Friend offline or unreachable — retrying automatically ({err_txt})"));
                        }
                    }
                }
                "rejected" => {
                    log::warn!("crocshare ctl rejected peer={:?}", ev.peer);
                }
                _ => {}
            }
        }

        let w_events: Vec<WorkerEvent> = self.worker_rx.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for ev in w_events {
            dirty = true;
            let Some(tx_id) = ev.tx_id.clone() else { continue };
            match ev.event.as_str() {
                "preparing" => {
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id && !j.status.is_terminal()) {
                        j.status = JobStatus::Preparing;
                        j.attempt_started_unix = now_unix();
                    }
                }
                "started" => {
                    let mut should_send_offer = false;
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id && !j.status.is_terminal()) {
                        if let Some(sha) = ev.sha256 {
                            if !sha.is_empty() {
                                j.sha256 = Some(sha);
                            }
                        }
                        if j.direction == JobDirection::Send {
                            should_send_offer = true;
                        }
                    }
                    if should_send_offer {
                        if let Some(secret) = self.pending_secrets.remove(&tx_id) {
                            self.send_offer_control(&tx_id, &secret);
                        }
                    }
                }
                "progress" => {
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id && !j.status.is_terminal()) {
                        if let Some(b) = ev.bytes {
                            j.bytes_done = b;
                            if b > 0 {
                                j.status = JobStatus::Active;
                                j.last_error = None;
                            }
                        }
                        if let Some(t) = ev.total {
                            if t > 0 {
                                j.file_size = t;
                            }
                        }
                        j.bps = ev.bps.unwrap_or(0);
                        if j.bytes_done > 0 {
                            j.retry_count = 0;
                        }
                    }
                }
                "completed" => {
                    self.workers.remove(&tx_id);
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                        j.status = JobStatus::Completed;
                        j.bytes_done = j.file_size;
                        j.bps = 0;
                        if let Some(fp) = ev.final_path {
                            j.final_path = Some(PathBuf::from(fp));
                        }
                        if let Some(sha) = ev.sha256 {
                            j.sha256 = Some(sha);
                        }
                        j.last_error = None;
                    }
                    self.persist();
                }
                "cancelled" => {
                    self.workers.remove(&tx_id);
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                        if !j.status.is_terminal() {
                            j.status = JobStatus::Cancelled;
                        }
                        j.bps = 0;
                    }
                    self.persist();
                }
                "error" => {
                    self.workers.remove(&tx_id);
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                        if !j.status.is_terminal() {
                            // Only a sender's source disappearing/changing is
                            // unrecoverable here. Corruption or a receive-side
                            // I/O problem gets a fresh encrypted attempt.
                            let fatal = j.direction == JobDirection::Send
                                && matches!(ev.code.as_deref(), Some("source_changed" | "missing_source"));
                            if fatal {
                                j.status = JobStatus::Cancelled;
                                j.last_error = ev.error.or(Some("Source changed or missing — choose the file again".into()));
                            } else {
                                j.status = JobStatus::Paused;
                                j.last_error = ev.error;
                                j.schedule_retry(now_unix());
                            }
                        }
                        j.bps = 0;
                    }
                    self.persist();
                }
                _ => {}
            }
        }

        // Reap any unexpectedly exited worker processes so auto-resume can pick them up.
        let dead: Vec<String> = self.workers.iter_mut().filter_map(|(k, h)| h.is_finished().then(|| k.clone())).collect();
        for tx_id in dead {
            self.workers.remove(&tx_id);
            self.pending_secrets.remove(&tx_id);
            if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                if !j.status.is_terminal() && j.status != JobStatus::Paused {
                    j.status = JobStatus::Paused;
                    j.bps = 0;
                    j.schedule_retry(now_unix());
                    dirty = true;
                }
            }
        }

        // 45-second zero-byte handshake watchdog: tear down stalled attempts and retry cleanly.
        let now = now_unix();
        let stalled: Vec<String> = self
            .store
            .jobs
            .iter()
            .filter(|j| {
                matches!(j.status, JobStatus::ConnectingPeer | JobStatus::WaitingPeer | JobStatus::Active)
                    && j.bytes_done == 0
                    && j.bps == 0
                    && j.attempt_started_unix > 0
                    && now.saturating_sub(j.attempt_started_unix) >= 45
            })
            .map(|j| j.tx_id.clone())
            .collect();
        for tx_id in stalled {
            self.fail_and_schedule_retry(&tx_id, "Connection timed out — retrying automatically".into());
            dirty = true;
        }

        // Auto-resume scan every 2 seconds.
        if self.last_resume_scan.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.last_resume_scan = Some(Instant::now());
            if self.run_auto_resume() {
                dirty = true;
            }
        }

        // Refresh managed folder disk usage every 5s.
        if self.last_usage_check.is_none_or(|t| t.elapsed().as_secs() >= 5) {
            self.last_usage_check = Some(Instant::now());
            if let Some(dir) = self.managed_dir() {
                self.cached_usage_bytes = store::folder_size_bytes(&dir);
            }
        }
        dirty
    }

    fn fail_and_schedule_retry(&mut self, tx_id: &str, msg: String) {
        self.pending_secrets.remove(tx_id);
        if let Some(mut h) = self.workers.remove(tx_id) {
            h.cancel();
        }
        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id && !j.status.is_terminal()) {
            j.status = JobStatus::Paused;
            j.bps = 0;
            j.last_error = Some(msg);
            j.schedule_retry(now_unix());
        }
        self.persist();
    }

    /// Maps a failed iroh request ID back to the durable transfer it belongs
    /// to. Only sender attempt offers and receiver resume requests are retried;
    /// advisory pending/bind/cancel acknowledgements never pause a transfer.
    fn retry_target_for_request(&self, req_id: &str) -> Option<String> {
        self.store
            .jobs
            .iter()
            .find(|j| req_id == format!("resume-{}", j.tx_id) || req_id == format!("{}-a{}", j.tx_id, j.attempt_id))
            .map(|j| j.tx_id.clone())
    }

    fn run_auto_resume(&mut self) -> bool {
        let now = now_unix();
        let candidates: Vec<(String, u64, JobDirection, u32, Option<u64>, String, u64, Option<PathBuf>, Option<String>)> = self
            .store
            .jobs
            .iter()
            .filter(|j| {
                j.status.is_resumable()
                    && !self.workers.contains_key(&j.tx_id)
                    && now >= j.next_retry_unix
                    && self.store.active_peer(j.dm_id).is_some()
                    && (j.direction == JobDirection::Send || j.download_approved)
            })
            .map(|j| {
                (
                    j.tx_id.clone(),
                    j.dm_id,
                    j.direction,
                    j.attempt_id,
                    j.message_id,
                    j.file_name.clone(),
                    j.file_size,
                    j.source_path.clone(),
                    j.sha256.clone(),
                )
            })
            .collect();

        if candidates.is_empty() {
            return false;
        }
        let mut changed = false;
        for (tx_id, dm_id, dir, prev_att, msg_id, name, size, src, sha) in candidates {
            let Some(peer) = self.store.active_peer(dm_id).cloned() else { continue };
            match dir {
                JobDirection::Send => {
                    let source_bad = self.store.jobs.iter().find(|j| j.tx_id == tx_id).is_some_and(TransferJob::source_changed);
                    if source_bad {
                        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                            j.status = JobStatus::Cancelled;
                            j.last_error = Some("Source file changed or missing".into());
                            changed = true;
                        }
                        continue;
                    }
                    let Some(src_path) = src else { continue };
                    let next_att = prev_att.saturating_add(1);
                    let secret = fresh_token("cs");
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                        j.attempt_id = next_att;
                        j.schedule_retry(now);
                    }
                    let _ = (dm_id, msg_id, name, size);
                    self.start_staged_send(&tx_id, &src_path, &secret, sha.as_deref());
                    changed = true;
                }
                JobDirection::Receive => {
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
                        j.schedule_retry(now);
                    }
                    if let Some(ctl) = &mut self.ctl {
                        ctl.send(
                            &format!("resume-{tx_id}"),
                            &peer.endpoint_id,
                            &ControlMsg {
                                v: 1,
                                kind: "resume".into(),
                                transfer_id: tx_id,
                                attempt_id: prev_att,
                                dm_id: Some(dm_id.to_string()),
                                message_id: msg_id.map(|m| m.to_string()),
                                file_name: Some(name),
                                file_size: Some(size),
                                sha256: sha,
                                croc_code: None,
                                sent_ms: now_ms(),
                            },
                        );
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.persist();
        }
        changed
    }

    fn handle_control_msg(&mut self, peer_ep: &str, msg: ControlMsg) {
        let Some(peer) = self.store.paired.values().find(|p| !p.revoked && p.endpoint_id.eq_ignore_ascii_case(peer_ep)).cloned() else {
            return;
        };
        match msg.kind.as_str() {
            "offer" | "attempt" => {
                let Some(secret) = msg.croc_code else { return };
                let file_name = msg.file_name.unwrap_or_else(|| "file".into());
                let file_size = msg.file_size.unwrap_or(0);
                let message_id = msg.message_id.and_then(|s| s.parse::<u64>().ok());
                let existing_status = self.store.jobs.iter().find(|j| j.tx_id == msg.transfer_id).map(|j| (j.status, j.direction));
                if let Some((status, direction)) = existing_status {
                    if direction != JobDirection::Receive {
                        return;
                    }
                    if status == JobStatus::Completed {
                        let still_here = self
                            .store
                            .jobs
                            .iter()
                            .find(|j| j.tx_id == msg.transfer_id && j.direction == JobDirection::Receive)
                            .and_then(|j| j.final_path.as_ref())
                            .is_some_and(|p| p.exists());
                        if still_here {
                            // Our previous receipt may have been lost. Re-confirm
                            // the same timeline item without transferring again.
                            self.notify_already_have(&peer, &msg.transfer_id, msg.attempt_id, message_id, &file_name, file_size, msg.sha256.as_deref());
                            return;
                        }
                        // The receiver deleted its copy. A re-transfer request
                        // resets this same card below and launches a fresh worker.
                    }
                    if status.is_terminal() && status != JobStatus::Completed {
                        return;
                    }
                } else if let Some(sha) = msg.sha256.as_deref().filter(|s| s.len() == 64) {
                    // Content deduplication: the same bytes already exist in
                    // this receiver's managed folder for this paired chat.
                    let reused = self.store.jobs.iter().find(|j| {
                        j.dm_id == peer.dm_id
                            && j.direction == JobDirection::Receive
                            && j.status == JobStatus::Completed
                            && j.file_size == file_size
                            && j.sha256.as_deref().is_some_and(|old| old.eq_ignore_ascii_case(sha))
                            && j.final_path.as_ref().is_some_and(|p| p.is_file())
                    }).and_then(|j| j.final_path.clone());
                    if let Some(path) = reused {
                        self.store.jobs.push(TransferJob {
                            tx_id: msg.transfer_id.clone(),
                            dm_id: peer.dm_id,
                            peer_user_id: peer.peer_user_id,
                            message_id,
                            pending_nonce: None,
                            direction: JobDirection::Receive,
                            file_name: file_name.clone(),
                            file_size,
                            source_path: None,
                            source_mtime_secs: None,
                            final_path: Some(path),
                            sha256: msg.sha256.clone(),
                            attempt_id: msg.attempt_id,
                            bytes_done: file_size,
                            bps: 0,
                            status: JobStatus::Completed,
                            last_error: None,
                            created_unix: now_unix(),
                            attempt_started_unix: now_unix(),
                            retry_count: 0,
                            next_retry_unix: 0,
                            download_approved: true,
                        });
                        self.persist();
                        self.notify_already_have(&peer, &msg.transfer_id, msg.attempt_id, message_id, &file_name, file_size, msg.sha256.as_deref());
                        return;
                    }
                }
                let approved;
                if let Some(existing) = self.store.jobs.iter_mut().find(|j| j.tx_id == msg.transfer_id) {
                    let receiving_again = existing.direction == JobDirection::Receive && existing.status == JobStatus::Completed;
                    if receiving_again {
                        existing.final_path = None;
                        existing.bytes_done = 0;
                        existing.retry_count = 0;
                        existing.next_retry_unix = 0;
                        existing.bps = 0;
                    }
                    if message_id.is_some() && existing.message_id.is_none() {
                        existing.message_id = message_id;
                    }
                    existing.attempt_id = msg.attempt_id;
                    existing.download_approved |= peer.auto_download;
                    existing.last_error = None;
                    existing.bps = 0;
                    existing.status = if existing.download_approved {
                        JobStatus::Queued
                    } else {
                        JobStatus::AwaitingAcceptance
                    };
                    approved = existing.download_approved;
                } else {
                    approved = peer.auto_download;
                    self.store.jobs.push(TransferJob {
                        tx_id: msg.transfer_id.clone(),
                        dm_id: peer.dm_id,
                        peer_user_id: peer.peer_user_id,
                        message_id,
                        pending_nonce: None,
                        direction: JobDirection::Receive,
                        file_name: file_name.clone(),
                        file_size,
                        source_path: None,
                        source_mtime_secs: None,
                        final_path: None,
                        sha256: msg.sha256.clone(),
                        attempt_id: msg.attempt_id,
                        bytes_done: 0,
                        bps: 0,
                        status: if approved { JobStatus::Queued } else { JobStatus::AwaitingAcceptance },
                        last_error: None,
                        created_unix: now_unix(),
                        attempt_started_unix: now_unix(),
                        retry_count: 0,
                        next_retry_unix: 0,
                        download_approved: approved,
                    });
                }
                self.persist();
                if approved {
                    self.launch_receive_worker(&msg.transfer_id, &secret, file_size, msg.sha256.as_deref());
                } else {
                    self.ensure_ctl();
                    if let Some(ctl) = &mut self.ctl {
                        // Older senders ignore this optional hint. Accepting
                        // later sends their existing `resume` control, which
                        // cancels any waiting sender attempt and issues a fresh
                        // one-time code.
                        ctl.send(
                            &format!("pending-{}", msg.transfer_id),
                            &peer.endpoint_id,
                            &ControlMsg {
                                v: 1,
                                kind: "pending".into(),
                                transfer_id: msg.transfer_id.clone(),
                                attempt_id: msg.attempt_id,
                                dm_id: Some(peer.dm_id.to_string()),
                                message_id: message_id.map(|m| m.to_string()),
                                file_name: Some(file_name),
                                file_size: Some(file_size),
                                sha256: msg.sha256.clone(),
                                croc_code: None,
                                sent_ms: now_ms(),
                            },
                        );
                    }
                }
            }
            "already_have" => {
                // The receiver verified it already has exactly these bytes.
                // Stop our waiting croc process and mark this timeline message
                // Sent immediately; no payload was sent again.
                if let Some(mut h) = self.workers.remove(&msg.transfer_id) {
                    h.cancel();
                }
                self.pending_secrets.remove(&msg.transfer_id);
                if let Some(j) = self.store.jobs.iter_mut().find(|j| {
                    j.tx_id == msg.transfer_id && j.dm_id == peer.dm_id && j.direction == JobDirection::Send && !j.status.is_terminal()
                }) {
                    j.status = JobStatus::Completed;
                    j.bytes_done = j.file_size;
                    j.bps = 0;
                    j.last_error = None;
                    if let Some(sha) = msg.sha256 {
                        j.sha256 = Some(sha);
                    }
                    self.persist();
                }
            }
            "resume" => {
                // Receiver asked for a fresh croc attempt secret; serve it if we still hold the Send job.
                let found = self
                    .store
                    .jobs
                    .iter()
                    .find(|j| j.tx_id == msg.transfer_id && j.dm_id == peer.dm_id && j.direction == JobDirection::Send && !j.status.is_terminal())
                    .cloned();
                if let Some(job) = found {
                    if job.source_changed() {
                        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == job.tx_id) {
                            j.status = JobStatus::Cancelled;
                            j.last_error = Some("Source file changed or missing".into());
                        }
                        self.persist();
                        return;
                    }
                    if let Some(src) = job.source_path {
                        let next_att = job.attempt_id.saturating_add(1);
                        let secret = fresh_token("cs");
                        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == job.tx_id) {
                            j.attempt_id = next_att;
                            j.schedule_retry(now_unix());
                        }
                        self.start_staged_send(&job.tx_id, &src, &secret, job.sha256.as_deref());
                    }
                }
            }
            "retransfer" => {
                // The receiver deleted its verified copy. If our source is
                // still intact, reuse the same card and message with a fresh
                // attempt; otherwise tell the receiver why nothing is coming.
                let found = self
                    .store
                    .jobs
                    .iter()
                    .find(|j| j.tx_id == msg.transfer_id && j.dm_id == peer.dm_id && j.direction == JobDirection::Send && j.status == JobStatus::Completed)
                    .cloned();
                let ready = found.filter(|j| !j.source_changed() && j.source_path.as_ref().is_some_and(|p| p.exists()));
                if let Some(job) = ready {
                    if let Some(src) = job.source_path.clone() {
                        let next_att = job.attempt_id.saturating_add(1);
                        let secret = fresh_token("cs");
                        if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == job.tx_id) {
                            j.attempt_id = next_att;
                            j.status = JobStatus::Paused;
                            j.bytes_done = 0;
                            j.bps = 0;
                            j.retry_count = 0;
                            j.next_retry_unix = 0;
                            j.last_error = None;
                            j.final_path = None;
                        }
                        self.persist();
                        self.start_staged_send(&job.tx_id, &src, &secret, job.sha256.as_deref());
                        return;
                    }
                }
                self.ensure_ctl();
                if let Some(ctl) = &mut self.ctl {
                    ctl.send(
                        &format!("retransfer-na-{}-{}", msg.transfer_id, now_ms()),
                        &peer.endpoint_id,
                        &ControlMsg {
                            v: 1,
                            kind: "retransfer_unavailable".into(),
                            transfer_id: msg.transfer_id.clone(),
                            attempt_id: msg.attempt_id,
                            dm_id: msg.dm_id.clone(),
                            message_id: msg.message_id.clone(),
                            file_name: msg.file_name.clone(),
                            file_size: msg.file_size,
                            sha256: msg.sha256.clone(),
                            croc_code: None,
                            sent_ms: now_ms(),
                        },
                    );
                }
            }
            "retransfer_unavailable" => {
                if let Some(j) = self.store.jobs.iter_mut().find(|j| {
                    j.tx_id == msg.transfer_id
                        && j.dm_id == peer.dm_id
                        && j.direction == JobDirection::Receive
                        && j.status == JobStatus::Completed
                }) {
                    j.last_error = Some("Your friend no longer has the original file. Restore it on their side, then ask again.".into());
                    self.persist();
                }
            }
            "bind_msg" => {
                if let Some(mid) = msg.message_id.and_then(|s| s.parse::<u64>().ok()) {
                    if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == msg.transfer_id && j.dm_id == peer.dm_id) {
                        j.message_id = Some(mid);
                        self.persist();
                    }
                }
            }
            "pending" => {
                // The receiver's Auto-download is off. Stop our waiting croc
                // process until they accept; acceptance sends `resume`.
                let waiting = self.store.jobs.iter().any(|j| {
                    j.tx_id == msg.transfer_id
                        && j.dm_id == peer.dm_id
                        && j.direction == JobDirection::Send
                        && matches!(j.status, JobStatus::ConnectingPeer | JobStatus::WaitingPeer)
                });
                if !waiting {
                    return;
                }
                if let Some(mut h) = self.workers.remove(&msg.transfer_id) {
                    h.cancel();
                }
                self.pending_secrets.remove(&msg.transfer_id);
                if let Some(j) = self.store.jobs.iter_mut().find(|j| j.tx_id == msg.transfer_id) {
                    j.status = JobStatus::AwaitingAcceptance;
                    j.bps = 0;
                    j.last_error = None;
                }
                self.persist();
            }
            "cancel" => {
                if let Some(mut h) = self.workers.remove(&msg.transfer_id) {
                    h.cancel();
                }
                self.pending_secrets.remove(&msg.transfer_id);
                self.store.cancel_job(&msg.transfer_id);
                self.persist();
            }
            "revoke" => {
                self.revoke_dm(peer.dm_id);
            }
            _ => {}
        }
    }

    pub fn cancel_queued_for_dm(&mut self, dm_id: u64) {
        self.queued_after_pair.retain(|q| q.dm_id != dm_id);
    }

    pub fn queued_for_dm(&self, dm_id: u64) -> Vec<&QueuedAfterPair> {
        self.queued_after_pair.iter().filter(|q| q.dm_id == dm_id).collect()
    }

    pub fn active_counts(&self) -> (usize, usize, u64, u64) {
        let (mut sends, mut recvs, mut up_bps, mut down_bps) = (0, 0, 0u64, 0u64);
        for j in &self.store.jobs {
            if !j.status.is_terminal() {
                match j.direction {
                    JobDirection::Send => {
                        sends += 1;
                        up_bps += j.bps;
                    }
                    JobDirection::Receive => {
                        recvs += 1;
                        down_bps += j.bps;
                    }
                }
            }
        }
        (sends, recvs, up_bps, down_bps)
    }

    pub fn open_managed_folder(&self) {
        if let Some(dir) = self.managed_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
        }
    }

    /// Opens the folder with the verified file selected.
    pub fn reveal_file(path: &Path) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let arg = explorer_select_arg(&resolved);
            if let Err(e) = std::process::Command::new("explorer.exe").raw_arg(arg).spawn() {
                log::warn!("crocshare: couldn't reveal {}: {e}", resolved.display());
            }
        }
        #[cfg(not(windows))]
        {
            if let Some(parent) = path.parent() {
                let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
            }
        }
    }

    /// Opens a verified local file ONLY on explicit user click (never auto-opens).
    pub fn open_verified_file(path: &Path) {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let verb: Vec<u16> = "open\0".encode_utf16().collect();
            let file: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // ShellExecuteW handles spaces, commas, Unicode and shell verbs
            // without cmd.exe parsing. More than 32 means success.
            let ok = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) as isize > 32 };
            if !ok {
                log::warn!("crocshare: couldn't open {} with the shell", path.display());
            }
        }
    }
}

/// Explorer wants `/select,"<absolute path>"` as one raw command-line tail.
/// Passing `/select,<path>` as a normally quoted argv makes it give up and open
/// the default folder instead. Strip Rust's verbatim prefix for Explorer too.
fn explorer_select_arg(path: &Path) -> String {
    let text = path.to_string_lossy();
    let shown = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.into_owned()
    };
    format!("/select,\"{shown}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const BOB_KEY: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn temp_state(label: &str, key_hex: &str) -> (PathBuf, CrocShareState) {
        let dir = std::env::temp_dir().join(format!("crocshare-mod-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let kp = dir.join("device.key");
        std::fs::write(&kp, key_hex).unwrap();
        let mut s = CrocShareState::default();
        s.init_paths(dir.join("crocshare.json"), kp);
        (dir, s)
    }

    #[test]
    fn invite_accept_bind_nonce_and_revoke_flow() {
        let (dir_a, mut alice) = temp_state("alice", ALICE_KEY);
        let (dir_b, mut bob) = temp_state("bob", BOB_KEY);

        // Alice creates invite for Bob in DM 42.
        let inv_text = alice.begin_outgoing_invite(42, 200).unwrap();
        let inv_env = Envelope { dm_id: 42, author_id: 100, message_id: 9001, edited: false };
        // Alice sees her own confirmed message ID.
        alice.on_confirmed_message(&inv_env, &inv_text, 100);
        // Bob receives and validates the invite.
        bob.on_confirmed_message(&inv_env, &inv_text, 200);
        let inv_id = protocol::parse_invite(&inv_text).unwrap().invite_id;
        assert!(bob.store.incoming_invite_for_dm(42, 9001).is_some());

        // Bob accepts.
        let acc_text = bob.accept_incoming_invite(&inv_id).unwrap();
        assert!(bob.store.active_peer(42).is_some());
        let acc_env = Envelope { dm_id: 42, author_id: 200, message_id: 9002, edited: false };
        alice.on_confirmed_message(&acc_env, &acc_text, 100);
        assert!(alice.store.active_peer(42).is_some());
        // Accepting same invite twice fails.
        assert!(bob.accept_incoming_invite(&inv_id).is_none());

        // Confirm nonce binds caption message ID strictly.
        alice.store.jobs.push(TransferJob {
            tx_id: "tx-bind".into(),
            dm_id: 42,
            peer_user_id: 200,
            message_id: None,
            pending_nonce: Some("nonce-123".into()),
            direction: JobDirection::Send,
            file_name: "movie.mp4".into(),
            file_size: 40_000_000,
            source_path: None,
            source_mtime_secs: None,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 0,
            bps: 0,
            status: JobStatus::Active,
            last_error: None,
            created_unix: now_unix(),
            attempt_started_unix: 0,
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        });
        alice.on_confirmed_nonce(42, "nonce-wrong", 5000);
        assert_eq!(alice.store.jobs[0].message_id, None);
        alice.on_confirmed_nonce(42, "nonce-123", 9010);
        assert_eq!(alice.store.jobs[0].message_id, Some(9010));
        assert_eq!(alice.store.jobs[0].pending_nonce, None);

        // Remote cancel and revoke stop retries.
        let alice_ep = alice.store.own_endpoint_id.clone().unwrap();
        bob.store.jobs.push(TransferJob {
            tx_id: "tx-bind".into(),
            dm_id: 42,
            peer_user_id: 100,
            message_id: None,
            pending_nonce: None,
            direction: JobDirection::Receive,
            file_name: "movie.mp4".into(),
            file_size: 40_000_000,
            source_path: None,
            source_mtime_secs: None,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 0,
            bps: 0,
            status: JobStatus::Paused,
            last_error: None,
            created_unix: now_unix(),
            attempt_started_unix: 0,
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        });
        bob.handle_control_msg(
            &alice_ep,
            ControlMsg {
                v: 1,
                kind: "bind_msg".into(),
                transfer_id: "tx-bind".into(),
                attempt_id: 1,
                dm_id: Some("42".into()),
                message_id: Some("9010".into()),
                file_name: None,
                file_size: None,
                sha256: None,
                croc_code: None,
                sent_ms: 0,
            },
        );
        assert_eq!(bob.store.jobs[0].message_id, Some(9010));
        bob.handle_control_msg(
            &alice_ep,
            ControlMsg {
                v: 1,
                kind: "revoke".into(),
                transfer_id: "dm-42".into(),
                attempt_id: 0,
                dm_id: Some("42".into()),
                message_id: None,
                file_name: None,
                file_size: None,
                sha256: None,
                croc_code: None,
                sent_ms: 0,
            },
        );
        assert!(bob.store.active_peer(42).is_none());
        assert_eq!(bob.store.jobs[0].status, JobStatus::Revoked);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn deny_incoming_invite_leaves_dm_unpaired() {
        let (dir_a, mut alice) = temp_state("alice-d", ALICE_KEY);
        let (dir_b, mut bob) = temp_state("bob-d", BOB_KEY);
        let inv_text = alice.begin_outgoing_invite(77, 200).unwrap();
        let inv_env = Envelope { dm_id: 77, author_id: 100, message_id: 3001, edited: false };
        bob.on_confirmed_message(&inv_env, &inv_text, 200);
        let inv_id = protocol::parse_invite(&inv_text).unwrap().invite_id;
        bob.deny_incoming_invite(&inv_id);
        assert!(bob.store.active_peer(77).is_none());
        assert!(bob.accept_incoming_invite(&inv_id).is_none());
        assert!(bob.store.incoming_invite_for_dm(77, 3001).is_none());
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn queued_file_returns_for_app_anchored_start_on_validated_accept() {
        let (dir_a, mut alice) = temp_state("alice-q", ALICE_KEY);
        let (dir_b, mut bob) = temp_state("bob-q", BOB_KEY);
        let sample_file = dir_a.join("queued.bin");
        std::fs::write(&sample_file, b"hello queued transfer").unwrap();

        alice.queued_after_pair.push(QueuedAfterPair {
            dm_id: 88,
            source_path: sample_file.clone(),
            file_name: "queued.bin".into(),
            file_size: 21,
        });
        assert_eq!(alice.queued_for_dm(88).len(), 1);

        let inv_text = alice.begin_outgoing_invite(88, 200).unwrap();
        let inv_env = Envelope { dm_id: 88, author_id: 100, message_id: 4001, edited: false };
        alice.on_confirmed_message(&inv_env, &inv_text, 100);
        bob.on_confirmed_message(&inv_env, &inv_text, 200);
        let inv_id = protocol::parse_invite(&inv_text).unwrap().invite_id;
        let acc_text = bob.accept_incoming_invite(&inv_id).unwrap();

        let acc_env = Envelope { dm_id: 88, author_id: 200, message_id: 4002, edited: false };
        let ready = alice.on_confirmed_message(&acc_env, &acc_text, 100);

        assert!(alice.queued_for_dm(88).is_empty());
        assert!(alice.store.jobs.is_empty());
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].dm_id, 88);
        assert_eq!(ready[0].file_name, "queued.bin");
        let started = alice.start_send(88, Some("placeholder-nonce".into()), ready[0].source_path.clone(), ready[0].file_name.clone(), ready[0].file_size);
        assert!(started.is_some());
        assert_eq!(alice.store.jobs.len(), 1);
        assert_eq!(alice.store.jobs[0].file_name, "queued.bin");
        assert_eq!(alice.store.jobs[0].dm_id, 88);
        assert_eq!(alice.store.jobs[0].pending_nonce.as_deref(), Some("placeholder-nonce"));

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn staged_handshake_transitions_and_send_error_schedules_retry() {
        let (dir_a, mut alice) = temp_state("alice-stage", ALICE_KEY);
        alice.store.paired.insert(
            55,
            PairedPeer {
                dm_id: 55,
                peer_user_id: 200,
                endpoint_id: protocol::endpoint_id_from_secret_bytes(&[0x22; 32]),
                paired_at_unix: now_unix(),
                revoked: false,
                auto_download: false,
            },
        );
        let sample = dir_a.join("archive.zip");
        std::fs::write(&sample, b"fake archive bytes").unwrap();
        let sample_mtime = store::file_mtime_secs(&sample);
        alice.store.jobs.push(TransferJob {
            tx_id: "tx-stage".into(),
            dm_id: 55,
            peer_user_id: 200,
            message_id: None,
            pending_nonce: None,
            direction: JobDirection::Send,
            file_name: "archive.zip".into(),
            file_size: 18,
            source_path: Some(sample),
            source_mtime_secs: sample_mtime,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 0,
            bps: 0,
            status: JobStatus::Preparing,
            last_error: None,
            created_unix: now_unix(),
            attempt_started_unix: now_unix(),
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        });
        alice.pending_secrets.insert("tx-stage".into(), "cs-stage-secret".into());
        assert_eq!(alice.retry_target_for_request("tx-stage-a1").as_deref(), Some("tx-stage"));
        assert_eq!(alice.retry_target_for_request("resume-tx-stage").as_deref(), Some("tx-stage"));
        assert_eq!(alice.retry_target_for_request("pending-tx-stage"), None);
        assert_eq!(alice.retry_target_for_request("bind-tx-stage"), None);

        // Simulate worker emitting "started" with computed hash -> ConnectingPeer.
        let (w_tx, w_rx) = mpsc::channel();
        alice.worker_rx = Some(w_rx);
        alice.last_resume_scan = Some(Instant::now());
        w_tx.send(WorkerEvent {
            event: "started".into(),
            role: Some("send".into()),
            tx_id: Some("tx-stage".into()),
            file: Some("archive.zip".into()),
            final_path: None,
            bytes: None,
            total: Some(18),
            bps: None,
            sha256: Some("deadbeef".into()),
            code: None,
            error: None,
        })
        .unwrap();
        alice.tick();
        assert_eq!(alice.store.jobs[0].status, JobStatus::ConnectingPeer);
        assert_eq!(alice.store.jobs[0].sha256.as_deref(), Some("deadbeef"));

        // Simulate ctl emitting "ack" -> WaitingPeer.
        let (c_tx, c_rx) = mpsc::channel();
        alice.ctl_rx = Some(c_rx);
        c_tx.send(CtlEvent {
            event: "ack".into(),
            id: Some("tx-stage-a1".into()),
            peer: None,
            msg: None,
            error: None,
        })
        .unwrap();
        alice.tick();
        assert_eq!(alice.store.jobs[0].status, JobStatus::WaitingPeer);

        // Simulate worker progress > 0 -> Active.
        w_tx.send(WorkerEvent {
            event: "progress".into(),
            role: Some("send".into()),
            tx_id: Some("tx-stage".into()),
            file: None,
            final_path: None,
            bytes: Some(9),
            total: Some(18),
            bps: Some(5_000_000),
            sha256: None,
            code: None,
            error: None,
        })
        .unwrap();
        alice.tick();
        assert_eq!(alice.store.jobs[0].status, JobStatus::Active);
        assert_eq!(alice.store.jobs[0].bytes_done, 9);

        // Simulate send_error -> Paused with last_error and scheduled retry.
        alice.fail_and_schedule_retry("tx-stage", "Friend offline".into());
        assert_eq!(alice.store.jobs[0].status, JobStatus::Paused);
        assert_eq!(alice.store.jobs[0].bps, 0);
        assert_eq!(alice.store.jobs[0].last_error.as_deref(), Some("Friend offline"));
        assert!(alice.store.jobs[0].next_retry_unix > now_unix());

        let _ = std::fs::remove_dir_all(&dir_a);
    }

    #[test]
    fn receive_consent_requires_accept_or_the_per_pair_auto_download_toggle() {
        let (dir_b, mut bob) = temp_state("bob-consent", BOB_KEY);
        let alice_ep = protocol::endpoint_id_from_secret_bytes(&[0x11; 32]);
        bob.store.paired.insert(
            42,
            PairedPeer {
                dm_id: 42,
                peer_user_id: 100,
                endpoint_id: alice_ep.clone(),
                paired_at_unix: now_unix(),
                revoked: false,
                auto_download: false,
            },
        );
        bob.persist();
        let offer = |tx: &str, kind: &str, attempt: u32| ControlMsg {
            v: 1,
            kind: kind.into(),
            transfer_id: tx.into(),
            attempt_id: attempt,
            dm_id: Some("42".into()),
            message_id: Some("9010".into()),
            file_name: Some("movie.mkv".into()),
            file_size: Some(12_345_678),
            sha256: Some("abc123".into()),
            croc_code: Some("cs-one-time".into()),
            sent_ms: now_ms(),
        };

        // Default: a new offer waits with no receiver worker and no approval.
        bob.handle_control_msg(&alice_ep, offer("tx-yes", "offer", 1));
        assert_eq!(bob.store.jobs.len(), 1);
        assert_eq!(bob.store.jobs[0].status, JobStatus::AwaitingAcceptance);
        assert!(!bob.store.jobs[0].download_approved);
        // A repeated attempt keeps the same pending job.
        bob.handle_control_msg(&alice_ep, offer("tx-yes", "attempt", 2));
        assert_eq!(bob.store.jobs.len(), 1);
        assert_eq!(bob.store.jobs[0].attempt_id, 2);
        assert_eq!(bob.store.jobs[0].status, JobStatus::AwaitingAcceptance);
        assert!(!bob.store.jobs[0].download_approved);

        // Accept marks intent, then the sender's fresh attempt starts the download.
        assert!(bob.accept_download("tx-yes"));
        assert!(bob.store.jobs[0].download_approved);
        assert_eq!(bob.store.jobs[0].status, JobStatus::AwaitingAcceptance);
        assert!(!bob.accept_download("tx-yes"));
        bob.handle_control_msg(&alice_ep, offer("tx-yes", "attempt", 3));
        assert_eq!(bob.store.jobs[0].attempt_id, 3);
        assert_eq!(bob.store.jobs[0].status, JobStatus::Queued);
        assert!(bob.store.jobs[0].download_approved);

        // Deny is terminal locally and cannot later be accepted.
        bob.handle_control_msg(&alice_ep, offer("tx-no", "offer", 1));
        assert!(bob.decline_download("tx-no"));
        let denied = bob.store.jobs.iter().find(|j| j.tx_id == "tx-no").unwrap();
        assert_eq!(denied.status, JobStatus::Declined);
        assert!(denied.status.is_terminal());
        assert!(!bob.accept_download("tx-no"));

        // Auto-download ON starts future offers immediately, without consent buttons.
        assert!(bob.set_auto_download(42, true));
        bob.handle_control_msg(&alice_ep, offer("tx-auto", "offer", 1));
        let automatic = bob.store.jobs.iter().find(|j| j.tx_id == "tx-auto").unwrap();
        assert!(automatic.download_approved);
        assert_eq!(automatic.status, JobStatus::Queued);

        // Turning it OFF only affects future offers.
        assert!(bob.set_auto_download(42, false));
        bob.handle_control_msg(&alice_ep, offer("tx-ask-again", "offer", 1));
        assert_eq!(bob.store.jobs.iter().find(|j| j.tx_id == "tx-ask-again").unwrap().status, JobStatus::AwaitingAcceptance);
        // Turning it back ON accepts offers already waiting in this chat.
        assert!(bob.set_auto_download(42, true));
        let accepted_by_toggle = bob.store.jobs.iter().find(|j| j.tx_id == "tx-ask-again").unwrap();
        assert!(accepted_by_toggle.download_approved);
        assert_eq!(accepted_by_toggle.status, JobStatus::AwaitingAcceptance);

        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn sender_parks_its_worker_while_the_receiver_decides() {
        let (dir_a, mut alice) = temp_state("alice-pending", ALICE_KEY);
        let bob_ep = protocol::endpoint_id_from_secret_bytes(&[0x22; 32]);
        alice.store.paired.insert(
            42,
            PairedPeer {
                dm_id: 42,
                peer_user_id: 200,
                endpoint_id: bob_ep.clone(),
                paired_at_unix: now_unix(),
                revoked: false,
                auto_download: false,
            },
        );
        alice.store.jobs.push(TransferJob {
            tx_id: "tx-wait".into(),
            dm_id: 42,
            peer_user_id: 200,
            message_id: Some(9010),
            pending_nonce: None,
            direction: JobDirection::Send,
            file_name: "movie.mkv".into(),
            file_size: 12_345_678,
            source_path: None,
            source_mtime_secs: None,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 0,
            bps: 0,
            status: JobStatus::WaitingPeer,
            last_error: None,
            created_unix: now_unix(),
            attempt_started_unix: now_unix(),
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        });
        alice.pending_secrets.insert("tx-wait".into(), "cs-one-time".into());
        alice.handle_control_msg(
            &bob_ep,
            ControlMsg {
                v: 1,
                kind: "pending".into(),
                transfer_id: "tx-wait".into(),
                attempt_id: 1,
                dm_id: Some("42".into()),
                message_id: Some("9010".into()),
                file_name: None,
                file_size: None,
                sha256: None,
                croc_code: None,
                sent_ms: now_ms(),
            },
        );
        assert_eq!(alice.store.jobs[0].status, JobStatus::AwaitingAcceptance);
        assert!(!alice.pending_secrets.contains_key("tx-wait"));
        assert!(alice.workers.is_empty());
        // A duplicate/late pending hint cannot undo an approved or active attempt.
        alice.store.jobs[0].status = JobStatus::Active;
        alice.handle_control_msg(
            &bob_ep,
            ControlMsg {
                v: 1,
                kind: "pending".into(),
                transfer_id: "tx-wait".into(),
                attempt_id: 1,
                dm_id: Some("42".into()),
                message_id: None,
                file_name: None,
                file_size: None,
                sha256: None,
                croc_code: None,
                sent_ms: now_ms(),
            },
        );
        assert_eq!(alice.store.jobs[0].status, JobStatus::Active);

        let _ = std::fs::remove_dir_all(&dir_a);
    }

    #[test]
    fn explorer_select_argument_is_one_quoted_raw_tail_without_verbatim_prefix() {
        let path = Path::new(r"\\?\C:\Users\A B\AppData\Local\RustCord\cache\CrocShare\release, notes.zip");
        assert_eq!(explorer_select_arg(path), r#"/select,"C:\Users\A B\AppData\Local\RustCord\cache\CrocShare\release, notes.zip""#);
        assert_eq!(explorer_select_arg(Path::new(r"\\?\UNC\server\share\a b.zip")), r#"/select,"\\server\share\a b.zip""#);
    }

    #[test]
    fn receiver_reuses_verified_duplicate_and_sender_stops_immediately() {
        let (dir_b, mut bob) = temp_state("bob-dedupe", BOB_KEY);
        let alice_ep = protocol::endpoint_id_from_secret_bytes(&[0x11; 32]);
        bob.store.paired.insert(42, PairedPeer { dm_id: 42, peer_user_id: 100, endpoint_id: alice_ep.clone(), paired_at_unix: now_unix(), revoked: false, auto_download: true });
        let existing = dir_b.join("Existing Video.mp4");
        std::fs::write(&existing, b"same verified bytes").unwrap();
        let sha = "a".repeat(64);
        let mut old = TransferJob {
            tx_id: "tx-original".into(), dm_id: 42, peer_user_id: 100, message_id: Some(10), pending_nonce: None,
            direction: JobDirection::Receive, file_name: "Existing Video.mp4".into(), file_size: 19,
            source_path: None, source_mtime_secs: None, final_path: Some(existing.clone()), sha256: Some(sha.clone()),
            attempt_id: 1, bytes_done: 19, bps: 0, status: JobStatus::Completed, last_error: None,
            created_unix: now_unix(), attempt_started_unix: 0, retry_count: 0, next_retry_unix: 0, download_approved: true,
        };
        old.status = JobStatus::Completed;
        bob.store.jobs.push(old);
        let offer = |tx: &str| ControlMsg {
            v: 1, kind: "offer".into(), transfer_id: tx.into(), attempt_id: 1, dm_id: Some("42".into()),
            message_id: Some("20".into()), file_name: Some("Renamed Video.mp4".into()), file_size: Some(19),
            sha256: Some(sha.clone()), croc_code: Some("cs-unused".into()), sent_ms: now_ms(),
        };
        bob.handle_control_msg(&alice_ep, offer("tx-duplicate"));
        assert_eq!(bob.store.jobs.len(), 2);
        let reused = &bob.store.jobs[1];
        assert_eq!(reused.status, JobStatus::Completed);
        assert_eq!(reused.final_path.as_deref(), Some(existing.as_path()));
        assert_eq!(reused.bytes_done, 19);
        assert_eq!(reused.message_id, Some(20));
        // A repeated receipt request for the same tx stays idempotent.
        bob.handle_control_msg(&alice_ep, offer("tx-duplicate"));
        assert_eq!(bob.store.jobs.len(), 2);

        let (dir_a, mut alice) = temp_state("alice-dedupe", ALICE_KEY);
        let bob_ep = protocol::endpoint_id_from_secret_bytes(&[0x22; 32]);
        alice.store.paired.insert(42, PairedPeer { dm_id: 42, peer_user_id: 200, endpoint_id: bob_ep.clone(), paired_at_unix: now_unix(), revoked: false, auto_download: false });
        alice.store.jobs.push(TransferJob {
            tx_id: "tx-duplicate".into(), dm_id: 42, peer_user_id: 200, message_id: Some(20), pending_nonce: None,
            direction: JobDirection::Send, file_name: "Original.mp4".into(), file_size: 19,
            source_path: Some(existing.clone()), source_mtime_secs: None, final_path: None, sha256: Some(sha.clone()),
            attempt_id: 1, bytes_done: 0, bps: 500, status: JobStatus::ConnectingPeer, last_error: None,
            created_unix: now_unix(), attempt_started_unix: now_unix(), retry_count: 0, next_retry_unix: 0, download_approved: true,
        });
        alice.handle_control_msg(&bob_ep, ControlMsg {
            v: 1, kind: "already_have".into(), transfer_id: "tx-duplicate".into(), attempt_id: 1,
            dm_id: Some("42".into()), message_id: Some("20".into()), file_name: Some("Original.mp4".into()),
            file_size: Some(19), sha256: Some(sha), croc_code: None, sent_ms: now_ms(),
        });
        assert_eq!(alice.store.jobs[0].status, JobStatus::Completed);
        assert_eq!(alice.store.jobs[0].bytes_done, 19);
        assert_eq!(alice.store.jobs[0].bps, 0);
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn receiver_accepts_fresh_attempt_after_its_copy_was_deleted() {
        let (dir_b, mut bob) = temp_state("bob-retransfer", BOB_KEY);
        let alice_ep = protocol::endpoint_id_from_secret_bytes(&[0x11; 32]);
        bob.store.paired.insert(
            42,
            PairedPeer {
                dm_id: 42,
                peer_user_id: 100,
                endpoint_id: alice_ep.clone(),
                paired_at_unix: now_unix(),
                revoked: false,
                auto_download: false,
            },
        );
        let deleted = dir_b.join("deleted clip.mp4");
        let sha = "b".repeat(64);
        bob.store.jobs.push(TransferJob {
            tx_id: "tx-gone".into(),
            dm_id: 42,
            peer_user_id: 100,
            message_id: Some(30),
            pending_nonce: None,
            direction: JobDirection::Receive,
            file_name: "deleted clip.mp4".into(),
            file_size: 17,
            source_path: None,
            source_mtime_secs: None,
            final_path: Some(deleted.clone()),
            sha256: Some(sha.clone()),
            attempt_id: 1,
            bytes_done: 17,
            bps: 0,
            status: JobStatus::Completed,
            last_error: Some("Re-transfer requested — waiting for your friend…".into()),
            created_unix: now_unix(),
            attempt_started_unix: 0,
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: false,
        });
        assert!(!deleted.exists());

        bob.handle_control_msg(
            &alice_ep,
            ControlMsg {
                v: 1,
                kind: "attempt".into(),
                transfer_id: "tx-gone".into(),
                attempt_id: 2,
                dm_id: Some("42".into()),
                message_id: Some("30".into()),
                file_name: Some("deleted clip.mp4".into()),
                file_size: Some(17),
                sha256: Some(sha),
                croc_code: Some("cs-fresh".into()),
                sent_ms: now_ms(),
            },
        );

        let job = &bob.store.jobs[0];
        assert_eq!(job.status, JobStatus::AwaitingAcceptance);
        assert_eq!(job.attempt_id, 2);
        assert_eq!(job.bytes_done, 0);
        assert!(job.final_path.is_none());
        assert!(job.last_error.is_none());
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
