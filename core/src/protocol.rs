use crate::crypto::sha256_bytes;
use crate::error::CoreError;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 9477;
pub const WS_PATH: &str = "/v1/bifrost";
pub const FRAME_KIND_CONTROL: u8 = 0x01;
pub const FRAME_KIND_FILE_CHUNK: u8 = 0x02;
pub const DEFAULT_CHUNK_SIZE: u32 = 65_536;
pub const MAX_CHUNK_SIZE: u32 = 262_144;
pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;

pub const DEFAULT_MAX_HOPS: u8 = 3;
pub const CLOSE_CODE_AUTH_FAILED: u16 = 4001;
pub const CLOSE_CODE_PROTOCOL_VIOLATION: u16 = 4002;
pub const CLOSE_CODE_DUPLICATE_PEER: u16 = 4003;

pub const FILE_CHUNK_HEADER_LEN: usize = 16 + 4 + 32;

pub(crate) fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HandshakeMessage {
    Hello {
        version: u32,
        client_device_id: String,
        client_pub: String,
        client_nonce: String,
    },
    HelloAck {
        version: u32,
        server_device_id: String,
        server_pub: String,
        server_nonce: String,
        server_tag: String,
    },
    AuthConfirm {
        client_tag: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlatformKind {
    Windows,
    Linux,
    Android,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PacketEnvelope {
    pub msg_id: String,
    pub origin_id: String,
    pub target_id: Option<String>,
    pub hop_count: u8,
    pub max_hops: u8,
    pub lamport_ts: u64,
    pub timestamp_ms: u64,
    pub payload: PacketPayload,
}

impl PacketEnvelope {
    pub fn new_broadcast(
        origin_id: impl Into<String>,
        lamport_ts: u64,
        payload: PacketPayload,
    ) -> Self {
        Self {
            msg_id: Uuid::new_v4().to_string(),
            origin_id: origin_id.into(),
            target_id: None,
            hop_count: 0,
            max_hops: DEFAULT_MAX_HOPS,
            lamport_ts,
            timestamp_ms: current_unix_ms(),
            payload,
        }
    }

    pub fn new_unicast(
        origin_id: impl Into<String>,
        target_id: impl Into<String>,
        lamport_ts: u64,
        payload: PacketPayload,
    ) -> Self {
        Self {
            msg_id: Uuid::new_v4().to_string(),
            origin_id: origin_id.into(),
            target_id: Some(target_id.into()),
            hop_count: 0,
            max_hops: DEFAULT_MAX_HOPS,
            lamport_ts,
            timestamp_ms: current_unix_ms(),
            payload,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PacketPayload {
    Ping {
        seq: u64,
        sent_at_ms: u64,
    },
    Pong {
        seq: u64,
        ping_sent_at_ms: u64,
    },
    PresenceUpdate {
        device_id: String,
        device_name: String,
        platform: PlatformKind,
        app_version: String,
        battery_percent: Option<u8>,
        is_charging: Option<bool>,
        screen_on: bool,
        clipboard_mode: String,
        sync_paused: bool,
    },
    PeerDisconnected {
        device_id: String,
        reason: String,
    },
    ClipboardUpdate {
        mime_type: String,
        sha256: String,
        byte_len: usize,
        data_b64: String,
    },
    FileOffer {
        transfer_id: String,
        file_name: String,
        mime_type: String,
        total_bytes: u64,
        chunk_size: u32,
        total_chunks: u32,
        file_sha256: String,
    },
    FileComplete {
        transfer_id: String,
    },
    FileAck {
        transfer_id: String,
        completed: bool,
        verified: bool,
        error: Option<String>,
    },
    FileCancel {
        transfer_id: String,
        reason: String,
    },
    NotificationPost {
        notif_key: String,
        app_package: String,
        app_name: String,
        title: String,
        body: String,
        posted_at_ms: u64,
        #[serde(default)]
        ongoing: bool,
        #[serde(default = "default_true")]
        dismissible: bool,
    },
    NotificationDismiss {
        notif_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChunkFrame {
    pub transfer_id: Uuid,
    pub chunk_index: u32,
    pub chunk_sha256: [u8; 32],
    pub data: Bytes,
}

impl FileChunkFrame {
    pub fn encode_body(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FILE_CHUNK_HEADER_LEN + self.data.len());
        out.extend_from_slice(self.transfer_id.as_bytes());
        out.extend_from_slice(&self.chunk_index.to_be_bytes());
        out.extend_from_slice(&self.chunk_sha256);
        out.extend_from_slice(&self.data);
        out
    }

    pub fn decode_body(body: &[u8]) -> Result<Self, CoreError> {
        if body.len() < FILE_CHUNK_HEADER_LEN {
            return Err(CoreError::ProtocolViolation(format!(
                "file chunk body too short: {} bytes (min {})",
                body.len(),
                FILE_CHUNK_HEADER_LEN
            )));
        }
        let data_slice = &body[FILE_CHUNK_HEADER_LEN..];
        if data_slice.len() > MAX_CHUNK_SIZE as usize {
            return Err(CoreError::PayloadTooLarge {
                size: data_slice.len(),
                max: MAX_CHUNK_SIZE as usize,
            });
        }

        let transfer_id = Uuid::from_slice(&body[0..16])
            .map_err(|e| CoreError::ProtocolViolation(format!("invalid transfer_id UUID: {e}")))?;
        let chunk_index = u32::from_be_bytes(
            body[16..20]
                .try_into()
                .expect("4-byte slice always fits u32"),
        );
        let chunk_sha256: [u8; 32] = body[20..52]
            .try_into()
            .expect("32-byte slice always fits [u8; 32]");

        let actual_sha256 = sha256_bytes(data_slice);
        if actual_sha256 != chunk_sha256 {
            return Err(CoreError::HashMismatch {
                expected: hex::encode(chunk_sha256),
                actual: hex::encode(actual_sha256),
            });
        }

        Ok(Self {
            transfer_id,
            chunk_index,
            chunk_sha256,
            data: Bytes::copy_from_slice(data_slice),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_messages_serialize_with_exact_tags() {
        let hello = HandshakeMessage::Hello {
            version: PROTOCOL_VERSION,
            client_device_id: "dev-a".into(),
            client_pub: "a".repeat(64),
            client_nonce: "b".repeat(64),
        };
        let json = serde_json::to_string(&hello).unwrap();
        assert!(json.contains("\"type\":\"hello\""));
        assert_eq!(serde_json::from_str::<HandshakeMessage>(&json).unwrap(), hello);

        let ack = HandshakeMessage::HelloAck {
            version: PROTOCOL_VERSION,
            server_device_id: "dev-b".into(),
            server_pub: "c".repeat(64),
            server_nonce: "d".repeat(64),
            server_tag: "e".repeat(64),
        };
        let json = serde_json::to_string(&ack).unwrap();
        assert!(json.contains("\"type\":\"hello_ack\""));
        assert_eq!(serde_json::from_str::<HandshakeMessage>(&json).unwrap(), ack);

        let confirm = HandshakeMessage::AuthConfirm {
            client_tag: "f".repeat(64),
        };
        let json = serde_json::to_string(&confirm).unwrap();
        assert!(json.contains("\"type\":\"auth_confirm\""));
        assert_eq!(serde_json::from_str::<HandshakeMessage>(&json).unwrap(), confirm);
    }

    #[test]
    fn all_eleven_packet_payloads_roundtrip() {
        let payloads = vec![
            (
                "ping",
                PacketPayload::Ping {
                    seq: 1,
                    sent_at_ms: 1765613214000,
                },
            ),
            (
                "pong",
                PacketPayload::Pong {
                    seq: 1,
                    ping_sent_at_ms: 1765613214000,
                },
            ),
            (
                "presence_update",
                PacketPayload::PresenceUpdate {
                    device_id: "dev-android-01".into(),
                    device_name: "Pixel 9 Pro".into(),
                    platform: PlatformKind::Android,
                    app_version: "1.0.0".into(),
                    battery_percent: Some(87),
                    is_charging: Some(false),
                    screen_on: true,
                    clipboard_mode: "privileged_root".into(),
                    sync_paused: false,
                },
            ),
            (
                "peer_disconnected",
                PacketPayload::PeerDisconnected {
                    device_id: "dev-android-01".into(),
                    reason: "connection_closed".into(),
                },
            ),
            (
                "clipboard_update",
                PacketPayload::ClipboardUpdate {
                    mime_type: "text/plain".into(),
                    sha256: "0".repeat(64),
                    byte_len: 5,
                    data_b64: "SGVsbG8=".into(),
                },
            ),
            (
                "file_offer",
                PacketPayload::FileOffer {
                    transfer_id: Uuid::new_v4().to_string(),
                    file_name: "report.pdf".into(),
                    mime_type: "application/pdf".into(),
                    total_bytes: 1024,
                    chunk_size: DEFAULT_CHUNK_SIZE,
                    total_chunks: 1,
                    file_sha256: "1".repeat(64),
                },
            ),
            (
                "file_complete",
                PacketPayload::FileComplete {
                    transfer_id: Uuid::new_v4().to_string(),
                },
            ),
            (
                "file_ack",
                PacketPayload::FileAck {
                    transfer_id: Uuid::new_v4().to_string(),
                    completed: true,
                    verified: true,
                    error: None,
                },
            ),
            (
                "file_cancel",
                PacketPayload::FileCancel {
                    transfer_id: Uuid::new_v4().to_string(),
                    reason: "cancelled_by_user".into(),
                },
            ),
            (
                "notification_post",
                PacketPayload::NotificationPost {
                    notif_key: "0|com.whatsapp|1001|null|10234".into(),
                    app_package: "com.whatsapp".into(),
                    app_name: "WhatsApp".into(),
                    title: "Alice".into(),
                    body: "Hello".into(),
                    posted_at_ms: 1765613214000,
                    ongoing: false,
                    dismissible: true,
                },
            ),
            (
                "notification_dismiss",
                PacketPayload::NotificationDismiss {
                    notif_key: "0|com.whatsapp|1001|null|10234".into(),
                },
            ),
        ];

        assert_eq!(payloads.len(), 11);
        for (expected_tag, payload) in payloads {
            let env = PacketEnvelope::new_broadcast("dev-origin", 42, payload);
            assert!(Uuid::parse_str(&env.msg_id).is_ok());
            assert_eq!(env.hop_count, 0);
            assert_eq!(env.max_hops, 3);
            assert_eq!(env.target_id, None);
            assert!(env.timestamp_ms > 0);

            let json = serde_json::to_string(&env).unwrap();
            assert!(
                json.contains(&format!("\"type\":\"{expected_tag}\"")),
                "missing tag {expected_tag} in {json}"
            );
            let parsed: PacketEnvelope = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, env);
        }
    }

    #[test]
    fn packet_envelope_unicast_sets_target() {
        let env = PacketEnvelope::new_unicast(
            "dev-a",
            "dev-b",
            7,
            PacketPayload::FileComplete {
                transfer_id: "tx-1".into(),
            },
        );
        assert_eq!(env.origin_id, "dev-a");
        assert_eq!(env.target_id.as_deref(), Some("dev-b"));
        assert_eq!(env.lamport_ts, 7);
        assert_eq!(env.hop_count, 0);
        assert_eq!(env.max_hops, 3);
    }

    #[test]
    fn file_chunk_frame_roundtrip_and_validation() {
        let tid = Uuid::new_v4();
        let data = Bytes::from_static(b"hello bifrost chunk");
        let frame = FileChunkFrame {
            transfer_id: tid,
            chunk_index: 5,
            chunk_sha256: sha256_bytes(&data),
            data: data.clone(),
        };
        let encoded = frame.encode_body();
        assert_eq!(encoded.len(), 52 + data.len());
        assert_eq!(&encoded[0..16], tid.as_bytes());
        assert_eq!(&encoded[16..20], &5u32.to_be_bytes());
        assert_eq!(&encoded[20..52], &frame.chunk_sha256);

        let decoded = FileChunkFrame::decode_body(&encoded).unwrap();
        assert_eq!(decoded, frame);

        // Short body rejected
        assert!(matches!(
            FileChunkFrame::decode_body(&encoded[..51]),
            Err(CoreError::ProtocolViolation(_))
        ));

        // Corrupted payload rejected with HashMismatch
        let mut tampered = encoded.clone();
        *tampered.last_mut().unwrap() ^= 0xFF;
        assert!(matches!(
            FileChunkFrame::decode_body(&tampered),
            Err(CoreError::HashMismatch { .. })
        ));
    }
}
