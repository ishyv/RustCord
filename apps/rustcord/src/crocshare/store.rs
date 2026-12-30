//! Persisted CrocShare trust list, pending invites, transfer jobs, and disk-space checks.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedPeer {
    pub dm_id: u64,
    pub peer_user_id: u64,
    pub endpoint_id: String,
    pub paired_at_unix: i64,
    pub revoked: bool,
    /// When off (the default for new and existing pairs), each incoming file
    /// waits for the receiver to accept or deny it before any download starts.
    #[serde(default)]
    pub auto_download: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingInvite {
    pub invite_id: String,
    pub dm_id: u64,
    pub peer_user_id: u64,
    pub message_id: u64,
    pub expires_unix: i64,
    pub incoming: bool,
    pub peer_endpoint_id: Option<String>,
    pub used: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobDirection {
    Send,
    Receive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    Preparing,
    ConnectingPeer,
    WaitingPeer,
    Queued,
    /// Waiting for the receiver to accept the file. On the receiver,
    /// `download_approved` distinguishes an unanswered offer from an accepted
    /// one that is waiting for the sender's fresh transfer attempt.
    AwaitingAcceptance,
    Active,
    Paused,
    Completed,
    Cancelled,
    Declined,
    Revoked,
    Error,
}

impl JobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Declined | Self::Revoked)
    }

    pub fn is_resumable(self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::ConnectingPeer
                | Self::WaitingPeer
                | Self::Queued
                | Self::Active
                | Self::Paused
                | Self::Error
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing file…",
            Self::ConnectingPeer => "Connecting to friend…",
            Self::WaitingPeer => "Waiting for friend to join…",
            Self::Queued => "Queued",
            Self::AwaitingAcceptance => "Waiting for approval",
            Self::Active => "Transferring",
            Self::Paused => "Waiting to retry…",
            Self::Completed => "Saved locally",
            Self::Cancelled => "Cancelled",
            Self::Declined => "Declined",
            Self::Revoked => "Stopped (unpaired)",
            Self::Error => "Retrying",
        }
    }
}

/// Jobs persisted before download consent existed were already approved for
/// automatic download; keep them resumable after upgrading. New jobs set this
/// explicitly from the pair's `auto_download` choice or the receiver's Accept.
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransferJob {
    pub tx_id: String,
    pub dm_id: u64,
    pub peer_user_id: u64,
    /// Confirmed Discord message ID associating this file with its caption message.
    /// Never associated by caption text or timestamp.
    pub message_id: Option<u64>,
    /// Temporary client nonce while waiting for Discord to confirm caption message ID.
    #[serde(default)]
    pub pending_nonce: Option<String>,
    pub direction: JobDirection,
    pub file_name: String,
    pub file_size: u64,
    pub source_path: Option<PathBuf>,
    #[serde(default)]
    pub source_mtime_secs: Option<u64>,
    pub final_path: Option<PathBuf>,
    pub sha256: Option<String>,
    pub attempt_id: u32,
    pub bytes_done: u64,
    pub bps: u64,
    pub status: JobStatus,
    pub last_error: Option<String>,
    pub created_unix: i64,
    #[serde(default)]
    pub attempt_started_unix: i64,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default)]
    pub next_retry_unix: i64,
    /// Whether this download may start. Senders always set it; receivers set
    /// it from the per-pair auto-download toggle or an explicit Accept.
    #[serde(default = "default_true")]
    pub download_approved: bool,
}

impl TransferJob {
    /// Returns true if the local source file is missing, not a regular file, or
    /// changed in size/mtime since the transfer was created.
    pub fn source_changed(&self) -> bool {
        if self.direction != JobDirection::Send {
            return false;
        }
        let Some(p) = &self.source_path else {
            return true;
        };
        let Ok(meta) = std::fs::metadata(p) else {
            return true;
        };
        if meta.is_dir() {
            if folder_size_bytes(p) != self.file_size {
                return true;
            }
        } else if !meta.is_file() || meta.len() != self.file_size {
            return true;
        }
        if let Some(expected_mtime) = self.source_mtime_secs {
            let actual = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
            if actual != Some(expected_mtime) {
                return true;
            }
        }
        false
    }

    pub fn schedule_retry(&mut self, now_unix: i64) {
        self.retry_count = self.retry_count.saturating_add(1);
        let delay = match self.retry_count {
            1 => 3,
            2 => 6,
            3 => 12,
            4 => 24,
            _ => 30,
        };
        self.next_retry_unix = now_unix + delay;
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CrocShareStore {
    pub own_endpoint_id: Option<String>,
    /// Keyed by Discord DM channel ID.
    pub paired: HashMap<u64, PairedPeer>,
    /// Keyed by invite_id.
    pub pending_invites: HashMap<String, PendingInvite>,
    pub jobs: Vec<TransferJob>,
}

impl CrocShareStore {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }

    /// Called on startup after loading persisted jobs: marks interrupted non-terminal
    /// transfers as Paused so the auto-resume loop retries them cleanly while
    /// keeping Cancelled/Revoked/Completed jobs permanently untouched.
    pub fn prepare_restart_recovery(&mut self, now_unix: i64) {
        let paired = &self.paired;
        for j in &mut self.jobs {
            // A sender waiting for the receiver's decision has no live worker
            // after a restart, so make it eligible for a fresh offer. An
            // unanswered receiver offer must stay unanswered until the user
            // clicks Accept (or enables Auto-download).
            let interrupted_sender_offer = j.status == JobStatus::AwaitingAcceptance && j.direction == JobDirection::Send;
            if j.status.is_resumable() || interrupted_sender_offer {
                if paired.get(&j.dm_id).is_none_or(|p| p.revoked) {
                    j.status = JobStatus::Revoked;
                    j.bps = 0;
                } else {
                    j.status = JobStatus::Paused;
                    j.bps = 0;
                    j.next_retry_unix = now_unix + 3;
                }
            }
        }
    }

    pub fn active_peer(&self, dm_id: u64) -> Option<&PairedPeer> {
        self.paired.get(&dm_id).filter(|p| !p.revoked)
    }

    pub fn revoke_dm(&mut self, dm_id: u64) {
        if let Some(p) = self.paired.get_mut(&dm_id) {
            p.revoked = true;
        }
        for j in &mut self.jobs {
            if j.dm_id == dm_id && !j.status.is_terminal() {
                j.status = JobStatus::Revoked;
                j.bps = 0;
                j.last_error = Some("Stopped because pairing was removed".into());
            }
        }
    }

    pub fn cancel_job(&mut self, tx_id: &str) -> bool {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.tx_id == tx_id) {
            if !j.status.is_terminal() {
                j.status = JobStatus::Cancelled;
                j.bps = 0;
                j.last_error = None;
                return true;
            }
        }
        false
    }

    pub fn jobs_for_message(&self, dm_id: u64, message_id: u64) -> Vec<&TransferJob> {
        self.jobs.iter().filter(|j| j.dm_id == dm_id && j.message_id == Some(message_id)).collect()
    }

    pub fn file_only_jobs_for_dm(&self, dm_id: u64) -> Vec<&TransferJob> {
        // Terminal legacy jobs without a confirmed message ID stay out of the
        // pinned footer. New file-only sends always bind to their own Discord
        // placeholder message and render at that point in the timeline.
        self.jobs
            .iter()
            .filter(|j| j.dm_id == dm_id && j.message_id.is_none() && (!j.status.is_terminal() || j.pending_nonce.is_some()))
            .collect()
    }

    pub fn incoming_invite_for_dm(&self, dm_id: u64, message_id: u64) -> Option<&PendingInvite> {
        self.pending_invites
            .values()
            .find(|i| i.incoming && !i.used && i.dm_id == dm_id && i.message_id == message_id)
    }

    /// Remaining bytes needed across all active/queued/paused downloads combined.
    pub fn outstanding_download_bytes(&self, include_extra: u64) -> u64 {
        let existing: u64 = self
            .jobs
            .iter()
            .filter(|j| j.direction == JobDirection::Receive && j.status.is_resumable())
            .map(|j| j.file_size.saturating_sub(j.bytes_done))
            .sum();
        existing.saturating_add(include_extra)
    }
}

pub fn file_mtime_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

pub fn safety_margin(need: u64) -> u64 {
    let min_m = 16 * 1024 * 1024;
    let max_m = 64 * 1024 * 1024;
    (need / 10).clamp(min_m, max_m)
}

#[cfg(windows)]
pub fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let _ = std::fs::create_dir_all(dir);
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free_avail = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_avail), None, None) };
    ok.is_ok().then_some(free_avail)
}

#[cfg(not(windows))]
pub fn free_disk_bytes(_dir: &Path) -> Option<u64> {
    None
}

pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Computes bytes used on disk inside the managed folder.
pub fn folder_size_bytes(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file() {
            total = total.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
        } else if p.is_dir() {
            total = total.saturating_add(folder_size_bytes(&p));
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(tx: &str, dm: u64, dir: JobDirection, msg: Option<u64>, status: JobStatus) -> TransferJob {
        TransferJob {
            tx_id: tx.into(),
            dm_id: dm,
            peer_user_id: 77,
            message_id: msg,
            pending_nonce: None,
            direction: dir,
            file_name: "video.mp4".into(),
            file_size: 50_000_000,
            source_path: None,
            source_mtime_secs: None,
            final_path: None,
            sha256: None,
            attempt_id: 1,
            bytes_done: 10_000_000,
            bps: 500,
            status,
            last_error: None,
            created_unix: 100,
            attempt_started_unix: 0,
            retry_count: 0,
            next_retry_unix: 0,
            download_approved: true,
        }
    }

    #[test]
    fn store_persists_restarts_and_revoke_stops_retries() {
        let dir = std::env::temp_dir().join(format!("crocshare-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("crocshare.json");
        let mut s = CrocShareStore::default();
        s.paired.insert(
            42,
            PairedPeer {
                dm_id: 42,
                peer_user_id: 77,
                endpoint_id: "3429135c2e8835f3818e8904e141b38c702a8e574c8126704b96920d8c01a3b3".into(),
                paired_at_unix: 100,
                revoked: false,
                auto_download: true,
            },
        );
        s.jobs.push(sample_job("tx-1", 42, JobDirection::Receive, Some(555), JobStatus::Active));
        s.jobs.push(sample_job("tx-cancelled", 42, JobDirection::Receive, None, JobStatus::Cancelled));
        s.jobs.push(sample_job("tx-legacy-complete", 42, JobDirection::Receive, None, JobStatus::Completed));
        s.jobs.push(sample_job("tx-pending-footer", 42, JobDirection::Receive, None, JobStatus::AwaitingAcceptance));
        let mut confirming = sample_job("tx-awaiting-nonce", 42, JobDirection::Send, None, JobStatus::Completed);
        confirming.pending_nonce = Some("sent-nonce".into());
        s.jobs.push(confirming);
        s.save(&path).unwrap();

        let mut loaded = CrocShareStore::load(&path);
        assert_eq!(loaded.outstanding_download_bytes(5_000_000), 45_000_000);
        loaded.prepare_restart_recovery(200);
        assert_eq!(loaded.jobs[0].status, JobStatus::Paused);
        assert_eq!(loaded.jobs[0].next_retry_unix, 203);
        assert!(loaded.active_peer(42).unwrap().auto_download);
        // Cancelled job stays Cancelled after restart.
        assert_eq!(loaded.jobs[1].status, JobStatus::Cancelled);
        // Completed jobs from before message anchoring don't remain pinned to
        // the footer forever. Still-pending items without a message ID do.
        let footer: Vec<&str> = loaded.file_only_jobs_for_dm(42).into_iter().map(|j| j.tx_id.as_str()).collect();
        assert!(!footer.contains(&"tx-legacy-complete"));
        assert!(!footer.contains(&"tx-cancelled"));
        assert!(footer.contains(&"tx-pending-footer"));
        // Finished before Discord echoed its placeholder: stay visible until
        // the confirmed nonce binds the real message ID.
        assert!(footer.contains(&"tx-awaiting-nonce"));

        // Strict message-ID association: different message ID returns empty.
        assert_eq!(loaded.jobs_for_message(42, 555).len(), 1);
        assert!(loaded.jobs_for_message(42, 556).is_empty());

        loaded.revoke_dm(42);
        assert!(loaded.active_peer(42).is_none());
        assert_eq!(loaded.jobs[0].status, JobStatus::Revoked);
        assert!(!loaded.jobs[0].status.is_resumable());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn consent_defaults_are_backward_compatible_and_restart_safe() {
        // Pairs saved by older builds ask before downloading from now on.
        let old_peer: PairedPeer = serde_json::from_str(
            r#"{"dm_id":42,"peer_user_id":77,"endpoint_id":"3429135c2e8835f3818e8904e141b38c702a8e574c8126704b96920d8c01a3b3","paired_at_unix":100,"revoked":false}"#,
        )
        .unwrap();
        assert!(!old_peer.auto_download);

        // An in-flight job saved before consent existed stays resumable.
        let mut old_job = serde_json::to_value(sample_job("tx-old", 42, JobDirection::Receive, Some(555), JobStatus::Paused)).unwrap();
        old_job.as_object_mut().unwrap().remove("download_approved");
        let old_job: TransferJob = serde_json::from_value(old_job).unwrap();
        assert!(old_job.download_approved);

        let mut store = CrocShareStore::default();
        store.paired.insert(
            42,
            PairedPeer {
                dm_id: 42,
                peer_user_id: 77,
                endpoint_id: old_peer.endpoint_id,
                paired_at_unix: 100,
                revoked: false,
                auto_download: false,
            },
        );
        let mut pending = sample_job("tx-ask", 42, JobDirection::Receive, Some(556), JobStatus::AwaitingAcceptance);
        pending.download_approved = false;
        pending.bytes_done = 0;
        store.jobs.push(pending);
        store.jobs.push(sample_job("tx-offer", 42, JobDirection::Send, Some(557), JobStatus::AwaitingAcceptance));
        store.prepare_restart_recovery(200);
        // The receiver's unanswered offer stays unanswered: no auto-resume.
        assert_eq!(store.jobs[0].status, JobStatus::AwaitingAcceptance);
        assert_eq!(store.jobs[0].next_retry_unix, 0);
        // The sender re-offers so the pending Accept can still be served.
        assert_eq!(store.jobs[1].status, JobStatus::Paused);
        assert_eq!(store.jobs[1].next_retry_unix, 203);
    }

    #[test]
    fn source_changed_detects_modified_or_missing_file() {
        let dir = std::env::temp_dir().join(format!("crocshare-src-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fp = dir.join("clip.bin");
        std::fs::write(&fp, b"hello world").unwrap();
        let mut job = sample_job("tx-src", 42, JobDirection::Send, None, JobStatus::Paused);
        job.file_size = 11;
        job.source_path = Some(fp.clone());
        job.source_mtime_secs = file_mtime_secs(&fp);
        assert!(!job.source_changed());
        std::fs::write(&fp, b"hello world changed!").unwrap();
        assert!(job.source_changed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_jobs_track_total_bytes_and_changes() {
        let dir = std::env::temp_dir().join(format!("crocshare-folder-src-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("project");
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("a.txt"), b"hello").unwrap();
        std::fs::write(root.join("nested/b.bin"), b"world!").unwrap();
        let mut job = sample_job("tx-folder", 42, JobDirection::Send, None, JobStatus::Paused);
        job.file_size = folder_size_bytes(&root);
        assert_eq!(job.file_size, 11);
        job.source_path = Some(root.clone());
        job.source_mtime_secs = file_mtime_secs(&root);
        assert!(!job.source_changed());
        std::fs::write(root.join("nested/extra.txt"), b"new").unwrap();
        assert!(job.source_changed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
