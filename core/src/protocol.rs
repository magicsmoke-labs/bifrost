use crate::crypto::sha256_bytes;
use crate::error::CoreError;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u32 = 2;
pub const DEFAULT_PORT: u16 = 9477;
pub const WS_PATH: &str = "/v1/bifrost";
pub const FRAME_KIND_CONTROL: u8 = 0x01;
pub const FRAME_KIND_FILE_CHUNK: u8 = 0x02;
pub const FRAME_KIND_SCREEN_FRAME: u8 = 0x03;
pub const FRAME_KIND_CAMERA_FRAME: u8 = 0x04;
pub const DEFAULT_CHUNK_SIZE: u32 = 262_144;
pub const MAX_CHUNK_SIZE: u32 = 1_048_576;
pub const DEFAULT_MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CLIPBOARD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

pub const DEFAULT_MAX_HOPS: u8 = 3;
pub const CLOSE_CODE_AUTH_FAILED: u16 = 4001;
pub const CLOSE_CODE_PROTOCOL_VIOLATION: u16 = 4002;
pub const CLOSE_CODE_DUPLICATE_PEER: u16 = 4003;

pub const FILE_CHUNK_HEADER_LEN: usize = 16 + 4 + 32;
pub const VIDEO_FRAME_HEADER_LEN: usize = 34;

pub(crate) fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    WifiDirect,
    #[default]
    Lan,
    Tailscale,
    Wan,
    Relay,
}

impl TransportKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportKind::WifiDirect => "wifi_direct",
            TransportKind::Lan => "lan",
            TransportKind::Tailscale => "tailscale",
            TransportKind::Wan => "wan",
            TransportKind::Relay => "relay",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "wifi_direct" => Some(TransportKind::WifiDirect),
            "lan" => Some(TransportKind::Lan),
            "tailscale" => Some(TransportKind::Tailscale),
            "wan" => Some(TransportKind::Wan),
            "relay" => Some(TransportKind::Relay),
            _ => None,
        }
    }
}

pub(crate) fn is_tailscale_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

pub(crate) fn is_wifi_direct_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    a == 192 && b == 168 && matches!(c, 49 | 137 | 173)
}

pub(crate) fn classify_ip_transport(ip: IpAddr) -> TransportKind {
    match ip {
        IpAddr::V4(v4) => {
            if is_tailscale_ipv4(v4) {
                TransportKind::Tailscale
            } else if is_wifi_direct_ipv4(v4) {
                TransportKind::WifiDirect
            } else if v4.is_loopback() || v4.is_private() || v4.is_link_local() {
                TransportKind::Lan
            } else {
                TransportKind::Wan
            }
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return classify_ip_transport(IpAddr::V4(v4));
            }
            let seg0 = v6.segments()[0];
            if v6.is_loopback() || (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80 {
                TransportKind::Lan
            } else {
                TransportKind::Wan
            }
        }
    }
}

fn extract_host(url_or_host: &str) -> &str {
    let trimmed = url_or_host.trim();
    let without_scheme = match trimmed.find("://") {
        Some(idx) => &trimmed[idx + 3..],
        None => trimmed,
    };
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = match authority.rfind('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };
    if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else if host_port.matches(':').count() == 1 {
        host_port.split(':').next().unwrap_or("")
    } else {
        host_port
    }
}

pub fn classify_endpoint_transport(url_or_host: &str) -> TransportKind {
    let host = extract_host(url_or_host).trim().to_ascii_lowercase();
    if host.is_empty() {
        return TransportKind::Wan;
    }
    if host.ends_with(".ts.net") || host == "ts.net" {
        return TransportKind::Tailscale;
    }
    if host == "localhost" {
        return TransportKind::Lan;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return classify_ip_transport(ip);
    }
    TransportKind::Wan
}

pub fn enumerate_local_pairing_urls(port: u16) -> Vec<String> {
    let mut seen = HashSet::<Ipv4Addr>::new();
    let mut discovered = Vec::<Ipv4Addr>::new();

    let mut add_if_valid = |ip: Ipv4Addr| {
        if !ip.is_unspecified()
            && !ip.is_loopback()
            && !ip.is_link_local()
            && !ip.is_multicast()
            && !ip.is_broadcast()
            && seen.insert(ip)
        {
            discovered.push(ip);
        }
    };

    // Probe default Wi-Fi Direct / LAN / WAN / Tailscale routes via non-sending UDP connect().
    let probe_targets = [
        "192.168.137.2:80",
        "192.168.49.2:80",
        "192.168.1.1:80",
        "10.0.0.1:80",
        "172.16.0.1:80",
        "1.1.1.1:80",
        "8.8.8.8:80",
        "100.100.100.100:53",
        "100.64.0.1:80",
    ];
    for target in probe_targets {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    if let IpAddr::V4(v4) = addr.ip() {
                        add_if_valid(v4);
                    }
                }
            }
        }
    }

    // Also resolve local hostname to pick up additional local interfaces (e.g. Tailscale + Ethernet).
    for env_key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(host) = std::env::var(env_key) {
            let trimmed = host.trim();
            if !trimmed.is_empty() {
                if let Ok(addrs) = (trimmed, port).to_socket_addrs() {
                    for addr in addrs {
                        if let IpAddr::V4(v4) = addr.ip() {
                            add_if_valid(v4);
                        }
                    }
                }
            }
        }
    }

    let mut wifi_direct = Vec::new();
    let mut lan = Vec::new();
    let mut tailscale = Vec::new();
    let mut other = Vec::new();

    for ip in discovered {
        match classify_ip_transport(IpAddr::V4(ip)) {
            TransportKind::WifiDirect => wifi_direct.push(ip),
            TransportKind::Lan => lan.push(ip),
            TransportKind::Tailscale => tailscale.push(ip),
            TransportKind::Wan | TransportKind::Relay => other.push(ip),
        }
    }

    wifi_direct
        .into_iter()
        .chain(lan)
        .chain(tailscale)
        .chain(other)
        .map(|ip| format!("ws://{ip}:{port}{WS_PATH}"))
        .collect()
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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
        #[serde(default)]
        transport_kind: Option<String>,
        #[serde(default)]
        rtt_ms: Option<u32>,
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
        #[serde(default)]
        can_reply: bool,
    },
    NotificationDismiss {
        notif_key: String,
    },
    NotificationAction {
        notif_key: String,
        action_id: String,
        #[serde(default)]
        reply_text: Option<String>,
    },
    ScreenControl {
        session_id: String,
        action: String,
        #[serde(default)]
        max_width: u16,
        #[serde(default)]
        fps: u8,
        #[serde(default)]
        quality: u8,
        #[serde(default)]
        active: bool,
        #[serde(default)]
        error: Option<String>,
    },
    InputEvent {
        session_id: String,
        kind: String,
        #[serde(default)]
        norm_x: f32,
        #[serde(default)]
        norm_y: f32,
        #[serde(default)]
        end_norm_x: f32,
        #[serde(default)]
        end_norm_y: f32,
        #[serde(default)]
        duration_ms: u32,
        #[serde(default)]
        scroll_dx: f32,
        #[serde(default)]
        scroll_dy: f32,
        #[serde(default)]
        key_code: Option<i32>,
        #[serde(default)]
        text: Option<String>,
    },
    CameraControl {
        session_id: String,
        action: String,
        #[serde(default)]
        facing: String,
        #[serde(default)]
        quality: u8,
        #[serde(default)]
        active: bool,
        #[serde(default)]
        error: Option<String>,
    },
    MediaState {
        title: String,
        artist: String,
        album: String,
        is_playing: bool,
        #[serde(default)]
        volume_percent: Option<u8>,
    },
    MediaCommand {
        command: String,
        #[serde(default)]
        volume_percent: Option<u8>,
    },
    CallState {
        call_id: String,
        state: String,
        caller_name: String,
        caller_number: String,
    },
    RingDevice {
        enable: bool,
        #[serde(default)]
        reason: String,
    },
    OpenUrl {
        url: String,
    },
    StateSyncRequest {
        last_known_lamport_ts: u64,
        #[serde(default)]
        last_clipboard_sha256: Option<String>,
    },
    WifiDirectOffer {
        active: bool,
        #[serde(default)]
        ssid: String,
        #[serde(default)]
        passphrase: String,
        #[serde(default)]
        host: String,
        #[serde(default)]
        port: u16,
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

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    Jpeg = 1,
    Png = 2,
    H264AnnexB = 3,
}

impl VideoCodec {
    pub fn from_u8(val: u8) -> Result<Self, CoreError> {
        match val {
            1 => Ok(VideoCodec::Jpeg),
            2 => Ok(VideoCodec::Png),
            3 => Ok(VideoCodec::H264AnnexB),
            other => Err(CoreError::ProtocolViolation(format!(
                "unknown video codec: 0x{other:02x}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStreamFrame {
    pub session_id: Uuid,
    pub frame_seq: u32,
    pub timestamp_ms: u64,
    pub width: u16,
    pub height: u16,
    pub codec: VideoCodec,
    pub flags: u8,
    pub data: Bytes,
}

impl VideoStreamFrame {
    pub fn encode_body(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(VIDEO_FRAME_HEADER_LEN + self.data.len());
        out.extend_from_slice(self.session_id.as_bytes());
        out.extend_from_slice(&self.frame_seq.to_be_bytes());
        out.extend_from_slice(&self.timestamp_ms.to_be_bytes());
        out.extend_from_slice(&self.width.to_be_bytes());
        out.extend_from_slice(&self.height.to_be_bytes());
        out.push(self.codec as u8);
        out.push(self.flags);
        out.extend_from_slice(&self.data);
        out
    }

    pub fn decode_body(body: &[u8]) -> Result<Self, CoreError> {
        if body.len() < VIDEO_FRAME_HEADER_LEN {
            return Err(CoreError::ProtocolViolation(format!(
                "video frame body too short: {} bytes (min {})",
                body.len(),
                VIDEO_FRAME_HEADER_LEN
            )));
        }
        if body.len() > MAX_FRAME_BYTES {
            return Err(CoreError::PayloadTooLarge {
                size: body.len(),
                max: MAX_FRAME_BYTES,
            });
        }

        let session_id = Uuid::from_slice(&body[0..16])
            .map_err(|e| CoreError::ProtocolViolation(format!("invalid session_id UUID: {e}")))?;
        let frame_seq = u32::from_be_bytes(
            body[16..20]
                .try_into()
                .expect("4-byte slice always fits u32"),
        );
        let timestamp_ms = u64::from_be_bytes(
            body[20..28]
                .try_into()
                .expect("8-byte slice always fits u64"),
        );
        let width = u16::from_be_bytes(
            body[28..30]
                .try_into()
                .expect("2-byte slice always fits u16"),
        );
        let height = u16::from_be_bytes(
            body[30..32]
                .try_into()
                .expect("2-byte slice always fits u16"),
        );
        let codec = VideoCodec::from_u8(body[32])?;
        let flags = body[33];
        let data = Bytes::copy_from_slice(&body[VIDEO_FRAME_HEADER_LEN..]);

        Ok(Self {
            session_id,
            frame_seq,
            timestamp_ms,
            width,
            height,
            codec,
            flags,
            data,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WifiDirectCredentials {
    pub ssid: String,
    pub passphrase: String,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QrPairingPayload {
    pub v: u32,
    pub id: String,
    pub name: String,
    pub psk: String,
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wifi_direct: Option<WifiDirectCredentials>,
}

impl QrPairingPayload {
    pub fn encode_json(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string(self)?)
    }

    pub fn encode_uri(&self) -> Result<String, CoreError> {
        let json = self.encode_json()?;
        let encoded = URL_SAFE_NO_PAD.encode(json.as_bytes());
        Ok(format!("bifrost://pair?data={encoded}"))
    }

    pub fn decode_str(input: &str) -> Result<Self, CoreError> {
        let trimmed = input.trim();
        if let Some(rest) = trimmed.strip_prefix("bifrost://") {
            let query = rest.split_once('?').map(|(_, q)| q).ok_or_else(|| {
                CoreError::ProtocolViolation("missing query in bifrost:// pairing URI".into())
            })?;
            let data_param = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("data="))
                .ok_or_else(|| {
                    CoreError::ProtocolViolation(
                        "missing data parameter in bifrost:// pairing URI".into(),
                    )
                })?;
            let decoded = URL_SAFE_NO_PAD
                .decode(data_param)
                .or_else(|_| URL_SAFE.decode(data_param))
                .map_err(|e| {
                    CoreError::ProtocolViolation(format!(
                        "invalid base64url in pairing URI: {e}"
                    ))
                })?;
            let payload: Self = serde_json::from_slice(&decoded)?;
            Ok(payload)
        } else {
            let payload: Self = serde_json::from_str(trimmed)?;
            Ok(payload)
        }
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
        assert!(json.contains("\"version\":2"));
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
    fn all_twenty_one_packet_payloads_roundtrip() {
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
                    app_version: "2.0.0".into(),
                    battery_percent: Some(87),
                    is_charging: Some(false),
                    screen_on: true,
                    clipboard_mode: "privileged_root".into(),
                    sync_paused: false,
                    transport_kind: Some("lan".into()),
                    rtt_ms: Some(4),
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
                    can_reply: true,
                },
            ),
            (
                "notification_dismiss",
                PacketPayload::NotificationDismiss {
                    notif_key: "0|com.whatsapp|1001|null|10234".into(),
                },
            ),
            (
                "notification_action",
                PacketPayload::NotificationAction {
                    notif_key: "0|com.whatsapp|1001|null|10234".into(),
                    action_id: "reply".into(),
                    reply_text: Some("On my way!".into()),
                },
            ),
            (
                "screen_control",
                PacketPayload::ScreenControl {
                    session_id: Uuid::new_v4().to_string(),
                    action: "start".into(),
                    max_width: 1080,
                    fps: 20,
                    quality: 70,
                    active: true,
                    error: None,
                },
            ),
            (
                "input_event",
                PacketPayload::InputEvent {
                    session_id: Uuid::new_v4().to_string(),
                    kind: "tap".into(),
                    norm_x: 0.5,
                    norm_y: 0.35,
                    end_norm_x: 0.5,
                    end_norm_y: 0.35,
                    duration_ms: 50,
                    scroll_dx: 0.0,
                    scroll_dy: 0.0,
                    key_code: None,
                    text: None,
                },
            ),
            (
                "camera_control",
                PacketPayload::CameraControl {
                    session_id: Uuid::new_v4().to_string(),
                    action: "start_preview".into(),
                    facing: "back".into(),
                    quality: 75,
                    active: true,
                    error: None,
                },
            ),
            (
                "media_state",
                PacketPayload::MediaState {
                    title: "Midnight City".into(),
                    artist: "M83".into(),
                    album: "Hurry Up, We're Dreaming".into(),
                    is_playing: true,
                    volume_percent: Some(65),
                },
            ),
            (
                "media_command",
                PacketPayload::MediaCommand {
                    command: "play_pause".into(),
                    volume_percent: None,
                },
            ),
            (
                "call_state",
                PacketPayload::CallState {
                    call_id: "call-01".into(),
                    state: "ringing".into(),
                    caller_name: "Alice".into(),
                    caller_number: "+1-555-0100".into(),
                },
            ),
            (
                "ring_device",
                PacketPayload::RingDevice {
                    enable: true,
                    reason: "Find My Device".into(),
                },
            ),
            (
                "open_url",
                PacketPayload::OpenUrl {
                    url: "https://example.com".into(),
                },
            ),
            (
                "state_sync_request",
                PacketPayload::StateSyncRequest {
                    last_known_lamport_ts: 42,
                    last_clipboard_sha256: None,
                },
            ),
            (
                "wifi_direct_offer",
                PacketPayload::WifiDirectOffer {
                    active: true,
                    ssid: "DIRECT-BF-Workstation".into(),
                    passphrase: "bifrost-p2p-secret".into(),
                    host: "192.168.137.1".into(),
                    port: DEFAULT_PORT,
                },
            ),
        ];

        assert_eq!(payloads.len(), 22);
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
    fn v1_presence_and_notification_deserialize_with_defaults() {
        let v1_presence = r#"{
            "type": "presence_update",
            "device_id": "dev-old",
            "device_name": "Old",
            "platform": "linux",
            "app_version": "1.0.0",
            "battery_percent": null,
            "is_charging": null,
            "screen_on": true,
            "clipboard_mode": "standard",
            "sync_paused": false
        }"#;
        let parsed: PacketPayload = serde_json::from_str(v1_presence).unwrap();
        assert!(matches!(
            parsed,
            PacketPayload::PresenceUpdate {
                transport_kind: None,
                rtt_ms: None,
                ..
            }
        ));

        let v1_notif = r#"{
            "type": "notification_post",
            "notif_key": "k1",
            "app_package": "com.test",
            "app_name": "Test",
            "title": "Hi",
            "body": "Body",
            "posted_at_ms": 123
        }"#;
        let parsed: PacketPayload = serde_json::from_str(v1_notif).unwrap();
        assert!(matches!(
            parsed,
            PacketPayload::NotificationPost {
                ongoing: false,
                dismissible: true,
                can_reply: false,
                ..
            }
        ));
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

    #[test]
    fn video_stream_frame_section_7_2_vector() {
        let session_id = Uuid::parse_str("01020304-0506-0708-090a-0b0c0d0e0f10").unwrap();
        let vector_hex =
            "0102030405060708090a0b0c0d0e0f10000000070000019b16e96f50043809600101ffd8ffd9";
        let vector_bytes = hex::decode(vector_hex).unwrap();
        assert_eq!(vector_bytes.len(), VIDEO_FRAME_HEADER_LEN + 4);

        let decoded_vec = VideoStreamFrame::decode_body(&vector_bytes).unwrap();
        assert_eq!(decoded_vec.session_id, session_id);
        assert_eq!(decoded_vec.frame_seq, 7);
        assert_eq!(decoded_vec.timestamp_ms, 0x0000_019b_16e9_6f50);
        assert_eq!(decoded_vec.width, 1080);
        assert_eq!(decoded_vec.height, 2400);
        assert_eq!(decoded_vec.codec, VideoCodec::Jpeg);
        assert_eq!(decoded_vec.flags, 0x01);
        assert_eq!(decoded_vec.data.as_ref(), &[0xFF, 0xD8, 0xFF, 0xD9]);
        assert_eq!(hex::encode(decoded_vec.encode_body()), vector_hex);

        let frame = VideoStreamFrame {
            session_id,
            frame_seq: 7,
            timestamp_ms: 1765613214000,
            width: 1080,
            height: 2400,
            codec: VideoCodec::Jpeg,
            flags: 0x01,
            data: Bytes::from_static(&[0xFF, 0xD8, 0xFF, 0xD9]),
        };

        let encoded = frame.encode_body();
        assert_eq!(encoded.len(), VIDEO_FRAME_HEADER_LEN + 4);
        assert_eq!(
            hex::encode(&encoded),
            "0102030405060708090a0b0c0d0e0f10000000070000019b16bf9930043809600101ffd8ffd9"
        );

        let decoded = VideoStreamFrame::decode_body(&encoded).unwrap();
        assert_eq!(decoded, frame);

        // Short body rejected
        assert!(matches!(
            VideoStreamFrame::decode_body(&encoded[..33]),
            Err(CoreError::ProtocolViolation(_))
        ));

        // Invalid codec rejected
        let mut bad_codec = encoded.clone();
        bad_codec[32] = 0x7F;
        assert!(matches!(
            VideoStreamFrame::decode_body(&bad_codec),
            Err(CoreError::ProtocolViolation(_))
        ));
    }

    #[test]
    fn qr_pairing_payload_json_and_uri_roundtrip() {
        let payload = QrPairingPayload {
            v: PROTOCOL_VERSION,
            id: "dev-win-hub".into(),
            name: "Workstation".into(),
            psk: "a".repeat(64),
            urls: vec![
                "ws://192.168.1.42:9477/v1/bifrost".into(),
                "ws://100.64.0.12:9477/v1/bifrost".into(),
            ],
            wifi_direct: Some(WifiDirectCredentials {
                ssid: "DIRECT-BF-Workstation".into(),
                passphrase: "secret-passphrase".into(),
                host: "192.168.137.1".into(),
                port: DEFAULT_PORT,
            }),
        };

        let json = payload.encode_json().unwrap();
        assert_eq!(QrPairingPayload::decode_str(&json).unwrap(), payload);

        let uri = payload.encode_uri().unwrap();
        assert!(uri.starts_with("bifrost://pair?data="));
        assert_eq!(QrPairingPayload::decode_str(&uri).unwrap(), payload);

        // Backward compatibility: v2 payloads without `wifi_direct` decode cleanly.
        let legacy_json = r#"{"v":2,"id":"dev-win-hub","name":"Workstation","psk":"abc","urls":["ws://192.168.1.42:9477/v1/bifrost"]}"#;
        let legacy = QrPairingPayload::decode_str(legacy_json).unwrap();
        assert_eq!(legacy.wifi_direct, None);

        assert!(QrPairingPayload::decode_str("bifrost://pair").is_err());
        assert!(QrPairingPayload::decode_str("not-json").is_err());
    }

    #[test]
    fn classify_endpoint_transport_rules() {
        assert_eq!(
            classify_endpoint_transport("ws://192.168.137.1:9477/v1/bifrost"),
            TransportKind::WifiDirect
        );
        assert_eq!(
            classify_endpoint_transport("ws://192.168.49.1:9477/v1/bifrost"),
            TransportKind::WifiDirect
        );
        assert_eq!(
            classify_endpoint_transport("ws://192.168.173.1:9477/v1/bifrost"),
            TransportKind::WifiDirect
        );
        assert_eq!(
            classify_endpoint_transport("ws://192.168.1.42:9477/v1/bifrost"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("ws://10.0.0.5:9477/v1/bifrost"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("ws://172.16.4.8:9477/v1/bifrost"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("ws://127.0.0.1:9477/v1/bifrost"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("ws://[::1]:9477/v1/bifrost"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("localhost:9477"),
            TransportKind::Lan
        );
        assert_eq!(
            classify_endpoint_transport("ws://100.64.0.12:9477/v1/bifrost"),
            TransportKind::Tailscale
        );
        assert_eq!(
            classify_endpoint_transport("ws://100.127.255.1:9477/v1/bifrost"),
            TransportKind::Tailscale
        );
        assert_eq!(
            classify_endpoint_transport("ws://workstation.tail1234.ts.net:9477/v1/bifrost"),
            TransportKind::Tailscale
        );
        assert_eq!(
            classify_endpoint_transport("ws://100.63.0.1:9477/v1/bifrost"),
            TransportKind::Wan
        );
        assert_eq!(
            classify_endpoint_transport("ws://100.128.0.1:9477/v1/bifrost"),
            TransportKind::Wan
        );
        assert_eq!(
            classify_endpoint_transport("ws://8.8.8.8:9477/v1/bifrost"),
            TransportKind::Wan
        );
        assert_eq!(
            classify_endpoint_transport("ws://bifrost.example.com:9477/v1/bifrost"),
            TransportKind::Wan
        );
    }

    #[test]
    fn enumerate_local_pairing_urls_never_returns_unspecified() {
        let urls = enumerate_local_pairing_urls(DEFAULT_PORT);
        for url in &urls {
            assert!(!url.contains("0.0.0.0"));
            assert!(url.starts_with("ws://"));
            assert!(url.ends_with(":9477/v1/bifrost"));
        }
        // Verify Wi-Fi Direct / LAN URLs appear before Tailscale URLs if present.
        let mut saw_non_local = false;
        for url in &urls {
            let kind = classify_endpoint_transport(url);
            if matches!(kind, TransportKind::WifiDirect | TransportKind::Lan) {
                assert!(
                    !saw_non_local,
                    "Local URL appeared after non-local URL: {urls:?}"
                );
            } else {
                saw_non_local = true;
            }
        }
    }
}
