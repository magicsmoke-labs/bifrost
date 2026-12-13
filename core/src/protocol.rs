use crate::error::CoreError;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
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
        _origin_id: impl Into<String>,
        _lamport_ts: u64,
        _payload: PacketPayload,
    ) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn new_unicast(
        _origin_id: impl Into<String>,
        _target_id: impl Into<String>,
        _lamport_ts: u64,
        _payload: PacketPayload,
    ) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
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
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn decode_body(_body: &[u8]) -> Result<Self, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}
