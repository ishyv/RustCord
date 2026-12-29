//! CrocShare wire envelopes, Ed25519 identity helpers, and pairing validation.
//!
//! Only confirmed Discord envelope metadata (channel ID, author ID, message ID,
//! edited flag) is trusted. Bodies carry only public invite/accept identifiers
//! and Ed25519 EndpointIds — never file offers, secrets, or status updates.

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const INVITE_PREFIX: &str = "[crocshare:invite:v1]";
pub const ACCEPT_PREFIX: &str = "[crocshare:accept:v1]";
pub const INVITE_TTL_SECS: i64 = 5 * 60;
/// Invisible Discord message body used to anchor a file-only transfer to its
/// real message ID and timeline position. hyv-share renders the transfer card
/// in place of the body; Discord itself accepts the zero-width space.
pub const FILE_PLACEHOLDER: &str = "\u{200b}";

/// Confirmed metadata from a Discord message envelope (never parsed from text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub dm_id: u64,
    pub author_id: u64,
    pub message_id: u64,
    pub edited: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitePayload {
    pub invite_id: String,
    pub target_user_id: u64,
    pub endpoint_id: String,
    pub expires_unix: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptPayload {
    pub invite_id: String,
    pub endpoint_id: String,
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        out.push(u8::from_str_radix(&s[i..i + 2], 16).ok()?);
    }
    Some(out)
}

/// Derives the exact 64-char hex Ed25519 public key matching `iroh::EndpointId`.
pub fn endpoint_id_from_secret_bytes(secret: &[u8; 32]) -> String {
    let sk = SigningKey::from_bytes(secret);
    hex_encode(sk.verifying_key().as_bytes())
}

/// Loads an existing 32-byte hex Ed25519 device key or creates a new one,
/// returning its `EndpointId` synchronously so pairing never waits on sidecar startup.
pub fn load_or_create_device_key(path: &Path) -> std::io::Result<String> {
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Some(bytes) = hex_decode(&raw) {
            if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
                return Ok(endpoint_id_from_secret_bytes(&arr));
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let arr: [u8; 32] = rand::random();
    let tmp = path.with_extension("key.tmp");
    std::fs::write(&tmp, hex_encode(&arr))?;
    std::fs::rename(&tmp, path)?;
    Ok(endpoint_id_from_secret_bytes(&arr))
}

/// Validates a 64-char hex Ed25519 iroh EndpointId.
pub fn is_valid_endpoint_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_crocshare_envelope(content: &str) -> bool {
    content == FILE_PLACEHOLDER || parse_invite(content).is_some() || parse_accept(content).is_some()
}

pub fn format_invite(p: &InvitePayload) -> String {
    let json = serde_json::to_string(p).unwrap_or_default();
    format!("{INVITE_PREFIX} {json}")
}

pub fn format_accept(p: &AcceptPayload) -> String {
    let json = serde_json::to_string(p).unwrap_or_default();
    format!("{ACCEPT_PREFIX} {json}")
}

pub fn parse_invite(content: &str) -> Option<InvitePayload> {
    let rest = content.trim().strip_prefix(INVITE_PREFIX)?.trim();
    let p: InvitePayload = serde_json::from_str(rest).ok()?;
    if p.invite_id.is_empty() || p.invite_id.len() > 64 || !is_valid_endpoint_id(&p.endpoint_id) {
        return None;
    }
    Some(p)
}

pub fn parse_accept(content: &str) -> Option<AcceptPayload> {
    let rest = content.trim().strip_prefix(ACCEPT_PREFIX)?.trim();
    let p: AcceptPayload = serde_json::from_str(rest).ok()?;
    if p.invite_id.is_empty() || p.invite_id.len() > 64 || !is_valid_endpoint_id(&p.endpoint_id) {
        return None;
    }
    Some(p)
}

/// Validates an incoming pairing invite against confirmed Discord envelope metadata.
pub fn validate_invite(
    env: &Envelope,
    content: &str,
    expected_dm: u64,
    my_user_id: u64,
    now_unix: i64,
) -> Option<InvitePayload> {
    if env.edited || env.dm_id != expected_dm || env.message_id == 0 || env.author_id == 0 || env.author_id == my_user_id {
        return None;
    }
    let p = parse_invite(content)?;
    if p.target_user_id != my_user_id {
        return None;
    }
    if now_unix >= p.expires_unix || p.expires_unix > now_unix + INVITE_TTL_SECS + 30 {
        return None;
    }
    Some(p)
}

/// Validates an incoming Accept reply against the stored Invite.
/// Never allows self-accept, edited messages, wrong author/DM, expired invites,
/// or identical device keys (copied-invite attack).
#[allow(clippy::too_many_arguments)]
pub fn validate_accept(
    env: &Envelope,
    content: &str,
    expected_dm: u64,
    expected_peer_user_id: u64,
    invite_id: &str,
    invite_msg_id: u64,
    own_endpoint_id: &str,
    expires_unix: i64,
    now_unix: i64,
) -> Option<AcceptPayload> {
    if env.edited
        || env.dm_id != expected_dm
        || env.author_id != expected_peer_user_id
        || env.message_id == 0
        || env.message_id == invite_msg_id
        || now_unix >= expires_unix
    {
        return None;
    }
    let p = parse_accept(content)?;
    if p.invite_id != invite_id {
        return None;
    }
    if p.endpoint_id.eq_ignore_ascii_case(own_endpoint_id) {
        return None;
    }
    Some(p)
}

/// Small authenticated control message transported strictly over iroh (off Discord).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMsg {
    pub v: u8,
    pub kind: String, // "ping" | "offer" | "attempt" | "resume" | "bind_msg" | "cancel" | "revoke"
    pub transfer_id: String,
    pub attempt_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub croc_code: Option<String>,
    pub sent_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE_ID: &str = "3429135c2e8835f3818e8904e141b38c702a8e574c8126704b96920d8c01a3b3";
    const BOB_ID: &str = "82e0de4c906c67f8e2497e285c101b28c2b3a3954742909858158aa2a1bcc34b";

    #[test]
    fn ed25519_key_roundtrips_and_generates_valid_endpoint_id() {
        let dir = std::env::temp_dir().join(format!("crocshare-key-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let kp = dir.join("device.key");
        let id1 = load_or_create_device_key(&kp).unwrap();
        let id2 = load_or_create_device_key(&kp).unwrap();
        assert_eq!(id1, id2);
        assert!(is_valid_endpoint_id(&id1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invite_and_accept_validation_rejects_bad_envelopes() {
        let now = 1_800_000_000;
        let inv = InvitePayload {
            invite_id: "inv-1".into(),
            target_user_id: 222,
            endpoint_id: ALICE_ID.into(),
            expires_unix: now + 240,
        };
        let inv_text = format_invite(&inv);
        assert!(is_crocshare_envelope(&inv_text));
        let good_inv_env = Envelope { dm_id: 99, author_id: 111, message_id: 1001, edited: false };
        assert_eq!(validate_invite(&good_inv_env, &inv_text, 99, 222, now), Some(inv.clone()));
        assert_eq!(validate_invite(&good_inv_env, &inv_text, 100, 222, now), None); // wrong DM
        assert_eq!(validate_invite(&good_inv_env, &inv_text, 99, 333, now), None); // wrong target
        assert_eq!(validate_invite(&Envelope { edited: true, ..good_inv_env.clone() }, &inv_text, 99, 222, now), None);
        assert_eq!(validate_invite(&good_inv_env, &inv_text, 99, 222, now + 240), None); // expired

        let acc = AcceptPayload { invite_id: "inv-1".into(), endpoint_id: BOB_ID.into() };
        let acc_text = format_accept(&acc);
        assert!(is_crocshare_envelope(&acc_text));
        let good_acc_env = Envelope { dm_id: 99, author_id: 222, message_id: 1002, edited: false };
        assert!(validate_accept(&good_acc_env, &acc_text, 99, 222, "inv-1", 1001, ALICE_ID, now + 240, now).is_some());
        assert!(validate_accept(&Envelope { author_id: 999, ..good_acc_env.clone() }, &acc_text, 99, 222, "inv-1", 1001, ALICE_ID, now + 240, now).is_none());
        assert!(validate_accept(&Envelope { dm_id: 88, ..good_acc_env.clone() }, &acc_text, 99, 222, "inv-1", 1001, ALICE_ID, now + 240, now).is_none());
        assert!(validate_accept(&Envelope { edited: true, ..good_acc_env.clone() }, &acc_text, 99, 222, "inv-1", 1001, ALICE_ID, now + 240, now).is_none());
        assert!(validate_accept(&good_acc_env, &acc_text, 99, 222, "wrong", 1001, ALICE_ID, now + 240, now).is_none());
        assert!(validate_accept(&good_acc_env, &acc_text, 99, 222, "inv-1", 1001, BOB_ID, now + 240, now).is_none()); // same key
        assert!(validate_accept(&good_acc_env, &acc_text, 99, 222, "inv-1", 1001, ALICE_ID, now + 240, now + 240).is_none()); // expired
    }

    #[test]
    fn file_only_placeholder_is_an_invisible_crocshare_envelope_not_a_control_message() {
        assert_eq!(FILE_PLACEHOLDER, "\u{200b}");
        assert!(is_crocshare_envelope(FILE_PLACEHOLDER));
        assert!(!FILE_PLACEHOLDER.trim().is_empty());
        assert!(parse_invite(FILE_PLACEHOLDER).is_none());
        assert!(parse_accept(FILE_PLACEHOLDER).is_none());
        assert!(!is_crocshare_envelope(""));
    }
}
