use crate::crypto::sha256_hex;
use crate::error::CoreError;
use crate::protocol::{PacketPayload, DEFAULT_MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_BYTES};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const ECHO_SUPPRESSION_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMime {
    PlainText,
    ImagePng,
}

impl ClipboardMime {
    pub fn as_str(&self) -> &'static str {
        match self {
            ClipboardMime::PlainText => "text/plain",
            ClipboardMime::ImagePng => "image/png",
        }
    }

    pub fn from_mime(s: &str) -> Option<Self> {
        match s {
            "text/plain" => Some(ClipboardMime::PlainText),
            "image/png" => Some(ClipboardMime::ImagePng),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPayload {
    pub mime: ClipboardMime,
    pub bytes: Vec<u8>,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardStateEntry {
    pub sha256: String,
    pub lamport_ts: u64,
    pub origin_id: String,
}

pub fn compute_rgba_pixel_hash(width: u32, height: u32, rgba8: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(width.to_be_bytes());
    hasher.update(height.to_be_bytes());
    hasher.update(rgba8);
    hex::encode(hasher.finalize())
}

fn clamp_max_bytes(max_bytes: usize) -> usize {
    if max_bytes == 0 {
        DEFAULT_MAX_CLIPBOARD_BYTES
    } else {
        max_bytes.min(MAX_CLIPBOARD_BYTES)
    }
}

pub struct ClipboardTracker {
    local_device_id: String,
    max_bytes: usize,
    lamport_clock: u64,
    current_state: Option<ClipboardStateEntry>,
    current_payload: Option<ClipboardPayload>,
    recent_hashes: VecDeque<(String, Instant)>,
    alias_hashes: VecDeque<(String, Instant)>,
    suppression_ttl: Duration,
}

impl ClipboardTracker {
    pub fn new(local_device_id: impl Into<String>) -> Self {
        Self::with_max_bytes(local_device_id, DEFAULT_MAX_CLIPBOARD_BYTES)
    }

    pub fn with_max_bytes(local_device_id: impl Into<String>, max_bytes: usize) -> Self {
        Self {
            local_device_id: local_device_id.into(),
            max_bytes: clamp_max_bytes(max_bytes),
            lamport_clock: 0,
            current_state: None,
            current_payload: None,
            recent_hashes: VecDeque::new(),
            alias_hashes: VecDeque::new(),
            suppression_ttl: ECHO_SUPPRESSION_TTL,
        }
    }

    pub fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = clamp_max_bytes(max_bytes);
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn current_lamport(&self) -> u64 {
        self.lamport_clock
    }

    pub fn current_state(&self) -> Option<&ClipboardStateEntry> {
        self.current_state.as_ref()
    }

    pub fn current_payload(&self) -> Option<&ClipboardPayload> {
        self.current_payload.as_ref()
    }

    pub fn tick_lamport(&mut self) -> u64 {
        self.lamport_clock = self.lamport_clock.saturating_add(1);
        self.lamport_clock
    }

    pub fn observe_remote_lamport(&mut self, remote_ts: u64) -> u64 {
        self.lamport_clock = self.lamport_clock.max(remote_ts).saturating_add(1);
        self.lamport_clock
    }

    fn prune_expired(&mut self, now: Instant) {
        let ttl = self.suppression_ttl;
        while let Some((_, ts)) = self.recent_hashes.front() {
            if now.saturating_duration_since(*ts) >= ttl {
                self.recent_hashes.pop_front();
            } else {
                break;
            }
        }
        while let Some((_, ts)) = self.alias_hashes.front() {
            if now.saturating_duration_since(*ts) >= ttl {
                self.alias_hashes.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn register_os_pixel_alias(&mut self, alias_sha256_hex: String) {
        let now = Instant::now();
        self.prune_expired(now);
        self.alias_hashes.push_back((alias_sha256_hex, now));
    }

    pub fn on_local_change(
        &mut self,
        mime: ClipboardMime,
        bytes: Vec<u8>,
    ) -> Option<(u64, PacketPayload)> {
        self.on_local_change_with_alias(mime, bytes, None)
    }

    pub fn on_local_change_with_alias(
        &mut self,
        mime: ClipboardMime,
        bytes: Vec<u8>,
        pixel_alias_hash: Option<&str>,
    ) -> Option<(u64, PacketPayload)> {
        if bytes.is_empty() || bytes.len() > self.max_bytes {
            return None;
        }

        let now = Instant::now();
        self.prune_expired(now);

        let hash = sha256_hex(&bytes);

        if self
            .current_state
            .as_ref()
            .is_some_and(|cur| cur.sha256 == hash)
        {
            return None;
        }
        if self.recent_hashes.iter().any(|(h, _)| h == &hash) {
            return None;
        }
        if let Some(alias) = pixel_alias_hash {
            if self.alias_hashes.iter().any(|(h, _)| h == alias) {
                return None;
            }
        }

        let ts = self.tick_lamport();
        self.current_state = Some(ClipboardStateEntry {
            sha256: hash.clone(),
            lamport_ts: ts,
            origin_id: self.local_device_id.clone(),
        });
        let byte_len = bytes.len();
        let data_b64 = BASE64_STD.encode(&bytes);
        self.current_payload = Some(ClipboardPayload {
            mime,
            bytes,
            sha256_hex: hash.clone(),
        });

        let payload = PacketPayload::ClipboardUpdate {
            mime_type: mime.as_str().to_string(),
            sha256: hash,
            byte_len,
            data_b64,
        };

        Some((ts, payload))
    }

    pub fn on_remote_update(
        &mut self,
        origin_id: &str,
        remote_lamport_ts: u64,
        payload: &PacketPayload,
    ) -> Result<Option<ClipboardPayload>, CoreError> {
        let (mime_type, sha256, byte_len, data_b64) = match payload {
            PacketPayload::ClipboardUpdate {
                mime_type,
                sha256,
                byte_len,
                data_b64,
            } => (mime_type, sha256, *byte_len, data_b64),
            _ => {
                return Err(CoreError::ProtocolViolation(
                    "expected ClipboardUpdate payload".into(),
                ));
            }
        };

        if origin_id == self.local_device_id {
            return Ok(None);
        }

        let mime = ClipboardMime::from_mime(mime_type).ok_or_else(|| {
            CoreError::ProtocolViolation(format!("unsupported clipboard mime_type: {mime_type}"))
        })?;

        if byte_len > self.max_bytes {
            return Err(CoreError::PayloadTooLarge {
                size: byte_len,
                max: self.max_bytes,
            });
        }

        let decoded = BASE64_STD.decode(data_b64).map_err(|e| {
            CoreError::ProtocolViolation(format!("invalid base64 in clipboard_update: {e}"))
        })?;

        if decoded.len() > self.max_bytes {
            return Err(CoreError::PayloadTooLarge {
                size: decoded.len(),
                max: self.max_bytes,
            });
        }

        if decoded.len() != byte_len {
            return Err(CoreError::ProtocolViolation(format!(
                "clipboard byte_len mismatch: declared {byte_len}, decoded {}",
                decoded.len()
            )));
        }

        let actual_hash = sha256_hex(&decoded);
        if actual_hash != *sha256 {
            return Err(CoreError::HashMismatch {
                expected: sha256.clone(),
                actual: actual_hash,
            });
        }

        self.observe_remote_lamport(remote_lamport_ts);

        let remote_wins = match &self.current_state {
            None => true,
            Some(cur) => (remote_lamport_ts, origin_id) > (cur.lamport_ts, cur.origin_id.as_str()),
        };

        if self
            .current_state
            .as_ref()
            .is_some_and(|cur| cur.sha256 == *sha256)
        {
            if remote_wins {
                self.current_state = Some(ClipboardStateEntry {
                    sha256: sha256.clone(),
                    lamport_ts: remote_lamport_ts,
                    origin_id: origin_id.to_string(),
                });
            }
            if self.current_payload.is_none() {
                self.current_payload = Some(ClipboardPayload {
                    mime,
                    bytes: decoded,
                    sha256_hex: sha256.clone(),
                });
            }
            return Ok(None);
        }

        if remote_wins {
            let now = Instant::now();
            self.prune_expired(now);
            self.recent_hashes.push_back((sha256.clone(), now));
            self.current_state = Some(ClipboardStateEntry {
                sha256: sha256.clone(),
                lamport_ts: remote_lamport_ts,
                origin_id: origin_id.to_string(),
            });
            let clip = ClipboardPayload {
                mime,
                bytes: decoded,
                sha256_hex: sha256.clone(),
            };
            self.current_payload = Some(clip.clone());
            return Ok(Some(clip));
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_change_suppresses_duplicates_and_oversized() {
        let mut tracker = ClipboardTracker::new("dev-a");
        assert_eq!(tracker.max_bytes(), DEFAULT_MAX_CLIPBOARD_BYTES);
        assert!(tracker.current_payload().is_none());

        assert!(tracker
            .on_local_change(ClipboardMime::PlainText, vec![])
            .is_none());
        assert!(tracker
            .on_local_change(
                ClipboardMime::PlainText,
                vec![0u8; DEFAULT_MAX_CLIPBOARD_BYTES + 1]
            )
            .is_none());

        let (ts1, payload1) = tracker
            .on_local_change(ClipboardMime::PlainText, b"hello".to_vec())
            .unwrap();
        assert_eq!(ts1, 1);
        assert_eq!(tracker.current_lamport(), 1);
        assert!(matches!(
            payload1,
            PacketPayload::ClipboardUpdate { byte_len: 5, .. }
        ));
        assert_eq!(tracker.current_payload().unwrap().bytes, b"hello");

        // Immediate repeat suppressed without advancing Lamport clock
        assert!(tracker
            .on_local_change(ClipboardMime::PlainText, b"hello".to_vec())
            .is_none());
        assert_eq!(tracker.current_lamport(), 1);
    }

    #[test]
    fn configurable_max_bytes_and_16mib_payload_supported() {
        let mut tracker = ClipboardTracker::with_max_bytes("dev-a", 16 * 1024 * 1024);
        assert_eq!(tracker.max_bytes(), 16 * 1024 * 1024);

        let large = vec![0x42u8; 16 * 1024 * 1024];
        let (_ts, payload) = tracker
            .on_local_change(ClipboardMime::ImagePng, large.clone())
            .unwrap();
        assert_eq!(tracker.current_payload().unwrap().bytes.len(), 16 * 1024 * 1024);
        assert!(matches!(
            payload,
            PacketPayload::ClipboardUpdate {
                byte_len: 16_777_216,
                ..
            }
        ));

        // Clamps above MAX_CLIPBOARD_BYTES
        tracker.set_max_bytes(MAX_CLIPBOARD_BYTES * 2);
        assert_eq!(tracker.max_bytes(), MAX_CLIPBOARD_BYTES);

        // Lowering max_bytes rejects larger remote updates
        tracker.set_max_bytes(1024);
        assert_eq!(tracker.max_bytes(), 1024);
        assert!(matches!(
            tracker.on_remote_update("dev-b", 10, &payload),
            Err(CoreError::PayloadTooLarge {
                size: 16_777_216,
                max: 1024
            })
        ));
    }

    #[test]
    fn remote_update_echo_and_pixel_alias_suppression() {
        let mut node_a = ClipboardTracker::new("dev-a");
        let mut node_b = ClipboardTracker::new("dev-b");

        let (ts_a, payload_a) = node_a
            .on_local_change(ClipboardMime::ImagePng, b"fake-png-bytes-1".to_vec())
            .unwrap();

        let applied = node_b
            .on_remote_update("dev-a", ts_a, &payload_a)
            .unwrap()
            .unwrap();
        assert_eq!(applied.mime, ClipboardMime::ImagePng);
        assert_eq!(applied.bytes, b"fake-png-bytes-1");
        assert_eq!(node_b.current_lamport(), 2);
        assert_eq!(node_b.current_payload().unwrap().bytes, b"fake-png-bytes-1");

        // Register RGBA pixel alias (simulating OS re-encoding PNG)
        let rgba_alias = compute_rgba_pixel_hash(2, 2, &[255u8; 16]);
        node_b.register_os_pixel_alias(rgba_alias.clone());

        // OS reports slightly re-compressed PNG bytes with same pixel alias -> suppressed!
        assert!(node_b
            .on_local_change_with_alias(
                ClipboardMime::ImagePng,
                b"reencoded-png-bytes-2".to_vec(),
                Some(&rgba_alias)
            )
            .is_none());
        assert_eq!(node_b.current_lamport(), 2);

        // Exact byte echo also suppressed
        assert!(node_b
            .on_local_change(ClipboardMime::ImagePng, b"fake-png-bytes-1".to_vec())
            .is_none());
    }

    #[test]
    fn total_ordering_tie_breaks_by_origin_id() {
        let mut tracker = ClipboardTracker::new("dev-b");
        let (ts_local, _) = tracker
            .on_local_change(ClipboardMime::PlainText, b"local".to_vec())
            .unwrap();
        assert_eq!(ts_local, 1);

        // Remote from "dev-a" with same ts=1 loses because ("1", "dev-a") < ("1", "dev-b")
        let lower_payload = PacketPayload::ClipboardUpdate {
            mime_type: "text/plain".into(),
            sha256: sha256_hex(b"from-a"),
            byte_len: 6,
            data_b64: BASE64_STD.encode(b"from-a"),
        };
        assert!(tracker
            .on_remote_update("dev-a", 1, &lower_payload)
            .unwrap()
            .is_none());
        // Lamport still advances: max(1, 1) + 1 = 2
        assert_eq!(tracker.current_lamport(), 2);

        // Remote from "dev-c" with same ts=1 wins because ("1", "dev-c") > ("1", "dev-b")
        let higher_payload = PacketPayload::ClipboardUpdate {
            mime_type: "text/plain".into(),
            sha256: sha256_hex(b"from-c"),
            byte_len: 6,
            data_b64: BASE64_STD.encode(b"from-c"),
        };
        let applied = tracker
            .on_remote_update("dev-c", 1, &higher_payload)
            .unwrap()
            .unwrap();
        assert_eq!(applied.bytes, b"from-c");
        assert_eq!(tracker.current_lamport(), 3);
    }

    #[test]
    fn rejects_corrupted_remote_clipboard_hash() {
        let mut tracker = ClipboardTracker::new("dev-b");
        let bad_payload = PacketPayload::ClipboardUpdate {
            mime_type: "text/plain".into(),
            sha256: "0".repeat(64),
            byte_len: 5,
            data_b64: BASE64_STD.encode(b"hello"),
        };
        assert!(matches!(
            tracker.on_remote_update("dev-a", 5, &bad_payload),
            Err(CoreError::HashMismatch { .. })
        ));
    }
}
