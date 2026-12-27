use crate::clipboard::{ClipboardMime, ClipboardPayload, ClipboardTracker};
use crate::crypto::{
    compute_auth_tag, compute_transcript_hash, decode_hex_32, derive_psk, derive_session_keys,
    generate_ephemeral_keypair, generate_nonce, sha256_bytes, verify_auth_tag,
    x25519_diffie_hellman, FrameCipher, FrameOpener, FrameSealer,
};
use crate::error::CoreError;
use crate::protocol::{
    classify_endpoint_transport, classify_ip_transport, current_unix_ms, FileChunkFrame,
    HandshakeMessage, PacketEnvelope, PacketPayload, PlatformKind, TransportKind, VideoStreamFrame,
    CLOSE_CODE_AUTH_FAILED, CLOSE_CODE_DUPLICATE_PEER, CLOSE_CODE_PROTOCOL_VIOLATION,
    DEFAULT_CHUNK_SIZE, DEFAULT_MAX_CLIPBOARD_BYTES, DEFAULT_MAX_HOPS, FILE_CHUNK_HEADER_LEN,
    FRAME_KIND_CAMERA_FRAME, FRAME_KIND_CONTROL, FRAME_KIND_FILE_CHUNK, FRAME_KIND_SCREEN_FRAME,
    MAX_CLIPBOARD_BYTES, MAX_FRAME_BYTES, PROTOCOL_VERSION, VIDEO_FRAME_HEADER_LEN, WS_PATH,
};
use crate::transfer::{prepare_file_offer, sanitize_filename, CompletedFile, IncomingTransferManager};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use socket2::{SockRef, TcpKeepalive};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch, Mutex, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{
    accept_hdr_async_with_config, client_async_with_config, connect_async_with_config,
    WebSocketStream,
};
use tracing::{debug, info, warn};
use uuid::Uuid;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
const PONG_TIMEOUT: Duration = Duration::from_secs(15);
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TAILSCALE_STAGGER_DELAY: Duration = Duration::from_millis(750);
const SEEN_MSG_CAPACITY: usize = 4096;
const FILE_RELAY_CAPACITY: usize = 1024;
const VIDEO_RELAY_CAPACITY: usize = 256;
const OUTBOUND_QUEUE_CAPACITY: usize = 64;
const OUTBOUND_QUEUE_TTL: Duration = Duration::from_secs(30);
const MAX_PENDING_VIDEO_FRAMES: usize = 2;
const DEFAULT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const PEER_OUTBOUND_CHANNEL_CAP: usize = 32;
const TCP_SOCKET_BUFFER_BYTES: usize = 2 * 1024 * 1024;
const WRITER_MAX_COALESCE_FRAMES: usize = 8;
const EVENT_CHANNEL_CAP: usize = 1024;
const WS_PATH_V2: &str = "/v2/bifrost";

#[derive(Debug, Clone)]
pub struct MeshNodeConfig {
    pub device_id: String,
    pub device_name: String,
    pub platform: PlatformKind,
    pub app_version: String,
    pub pairing_key: String,
    pub listen_addr: Option<SocketAddr>,
    pub peer_urls: Vec<String>,
    pub download_dir: PathBuf,
    pub heartbeat_interval: Duration,
    pub clipboard_mode: String,
    pub max_clipboard_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub device_id: String,
    pub device_name: String,
    pub platform: PlatformKind,
    pub app_version: String,
    pub battery_percent: Option<u8>,
    pub is_charging: Option<bool>,
    pub screen_on: bool,
    pub clipboard_mode: String,
    pub sync_paused: bool,
    pub transport_kind: TransportKind,
    pub rtt_ms: Option<u32>,
}

impl PeerInfo {
    fn to_presence_payload(&self) -> PacketPayload {
        PacketPayload::PresenceUpdate {
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            platform: self.platform,
            app_version: self.app_version.clone(),
            battery_percent: self.battery_percent,
            is_charging: self.is_charging,
            screen_on: self.screen_on,
            clipboard_mode: self.clipboard_mode.clone(),
            sync_paused: self.sync_paused,
            transport_kind: Some(self.transport_kind.as_str().to_string()),
            rtt_ms: self.rtt_ms,
        }
    }
}

#[derive(Debug, Clone)]
pub enum MeshEvent {
    PeerConnected {
        device_id: String,
        presence: Option<PeerInfo>,
    },
    PeerPresenceUpdated(PeerInfo),
    PeerDisconnected {
        device_id: String,
        reason: String,
    },
    ClipboardReceived(ClipboardPayload),
    FileProgress {
        transfer_id: String,
        file_name: String,
        received_bytes: u64,
        total_bytes: u64,
    },
    FileReceived(CompletedFile),
    FileAckReceived {
        transfer_id: String,
        from_device_id: String,
        verified: bool,
        error: Option<String>,
    },
    NotificationPosted {
        from_device_id: String,
        notif_key: String,
        app_package: String,
        app_name: String,
        title: String,
        body: String,
        dismissible: bool,
    },
    NotificationDismissed {
        notif_key: String,
    },
    NotificationActionRequested {
        from_device_id: String,
        notif_key: String,
        action_id: String,
        reply_text: Option<String>,
    },
    ScreenControlReceived {
        from_device_id: String,
        session_id: String,
        action: String,
        max_width: u16,
        fps: u8,
        quality: u8,
        active: bool,
        error: Option<String>,
    },
    ScreenFrameReceived {
        from_device_id: String,
        frame: VideoStreamFrame,
    },
    InputEventReceived {
        from_device_id: String,
        session_id: String,
        kind: String,
        norm_x: f32,
        norm_y: f32,
        end_norm_x: f32,
        end_norm_y: f32,
        duration_ms: u32,
        scroll_dx: f32,
        scroll_dy: f32,
        key_code: Option<i32>,
        text: Option<String>,
    },
    CameraControlReceived {
        from_device_id: String,
        session_id: String,
        action: String,
        facing: String,
        quality: u8,
        active: bool,
        error: Option<String>,
    },
    CameraFrameReceived {
        from_device_id: String,
        frame: VideoStreamFrame,
    },
    MediaStateUpdated {
        from_device_id: String,
        title: String,
        artist: String,
        album: String,
        is_playing: bool,
        volume_percent: Option<u8>,
    },
    MediaCommandReceived {
        from_device_id: String,
        command: String,
        volume_percent: Option<u8>,
    },
    CallStateUpdated {
        from_device_id: String,
        call_id: String,
        state: String,
        caller_name: String,
        caller_number: String,
    },
    RingRequested {
        from_device_id: String,
        enable: bool,
        reason: String,
    },
    OpenUrlRequested {
        from_device_id: String,
        url: String,
    },
    WifiDirectOfferReceived {
        from_device_id: String,
        active: bool,
        ssid: String,
        passphrase: String,
        host: String,
        port: u16,
    },
}

enum OutboundFrame {
    Control(Vec<u8>),
    FileChunk(Vec<u8>),
    ScreenFrame(Vec<u8>),
    CameraFrame(Vec<u8>),
    WsPing(Vec<u8>),
    WsPong(Vec<u8>),
    Close(u16, String),
}

struct DirectPeer {
    conn_id: u64,
    is_outbound: bool,
    transport_kind: TransportKind,
    rtt_ms: Option<u32>,
    tx: mpsc::Sender<OutboundFrame>,
    video_pending: Arc<AtomicUsize>,
}

struct SeenMsgRing {
    order: VecDeque<String>,
    set: HashSet<String>,
    cap: usize,
}

impl SeenMsgRing {
    fn new(cap: usize) -> Self {
        Self {
            order: VecDeque::with_capacity(cap),
            set: HashSet::with_capacity(cap),
            cap,
        }
    }

    /// Returns `true` if newly inserted, `false` if already seen.
    fn insert(&mut self, msg_id: String) -> bool {
        if self.set.contains(&msg_id) {
            return false;
        }
        if self.order.len() >= self.cap {
            if let Some(evicted) = self.order.pop_front() {
                self.set.remove(&evicted);
            }
        }
        self.set.insert(msg_id.clone());
        self.order.push_back(msg_id);
        true
    }
}

#[derive(Clone)]
struct FileRelayEntry {
    origin_conn_id: u64,
    origin_device_id: String,
    target_id: Option<String>,
    hop_count: u8,
    max_hops: u8,
}

#[derive(Clone)]
struct VideoRelayEntry {
    origin_conn_id: u64,
    initiator_device_id: String,
    target_id: Option<String>,
    hop_count: u8,
    max_hops: u8,
}

struct QueuedEnvelope {
    target_id: Option<String>,
    bytes: Vec<u8>,
    queued_at: Instant,
}

struct RouterState {
    direct_peers: HashMap<String, DirectPeer>,
    known_peers: HashMap<String, PeerInfo>,
    routes: HashMap<String, String>,
    seen_msg_ids: SeenMsgRing,
    file_relay_routes: HashMap<Uuid, FileRelayEntry>,
    file_relay_order: VecDeque<Uuid>,
    video_relay_routes: HashMap<Uuid, VideoRelayEntry>,
    video_relay_order: VecDeque<Uuid>,
    outbound_queue: VecDeque<QueuedEnvelope>,
}

impl RouterState {
    fn new() -> Self {
        Self {
            direct_peers: HashMap::new(),
            known_peers: HashMap::new(),
            routes: HashMap::new(),
            seen_msg_ids: SeenMsgRing::new(SEEN_MSG_CAPACITY),
            file_relay_routes: HashMap::new(),
            file_relay_order: VecDeque::new(),
            video_relay_routes: HashMap::new(),
            video_relay_order: VecDeque::new(),
            outbound_queue: VecDeque::with_capacity(OUTBOUND_QUEUE_CAPACITY),
        }
    }

    fn record_file_relay(&mut self, transfer_id: Uuid, entry: FileRelayEntry) {
        if !self.file_relay_routes.contains_key(&transfer_id) {
            if self.file_relay_order.len() >= FILE_RELAY_CAPACITY {
                if let Some(old) = self.file_relay_order.pop_front() {
                    self.file_relay_routes.remove(&old);
                }
            }
            self.file_relay_order.push_back(transfer_id);
        }
        self.file_relay_routes.insert(transfer_id, entry);
    }

    fn remove_file_relay(&mut self, transfer_id: &Uuid) {
        self.file_relay_routes.remove(transfer_id);
    }

    fn record_video_relay(&mut self, session_id: Uuid, entry: VideoRelayEntry) {
        if !self.video_relay_routes.contains_key(&session_id) {
            if self.video_relay_order.len() >= VIDEO_RELAY_CAPACITY {
                if let Some(old) = self.video_relay_order.pop_front() {
                    self.video_relay_routes.remove(&old);
                }
            }
            self.video_relay_order.push_back(session_id);
        }
        self.video_relay_routes.insert(session_id, entry);
    }

    fn remove_video_relay(&mut self, session_id: &Uuid) {
        self.video_relay_routes.remove(session_id);
    }

    fn prune_outbound_queue(&mut self, now: Instant) {
        while let Some(front) = self.outbound_queue.front() {
            if now.saturating_duration_since(front.queued_at) >= OUTBOUND_QUEUE_TTL {
                self.outbound_queue.pop_front();
            } else {
                break;
            }
        }
    }

    fn enqueue_offline(&mut self, target_id: Option<String>, bytes: Vec<u8>) {
        let now = Instant::now();
        self.prune_outbound_queue(now);
        while self.outbound_queue.len() >= OUTBOUND_QUEUE_CAPACITY {
            self.outbound_queue.pop_front();
        }
        self.outbound_queue.push_back(QueuedEnvelope {
            target_id,
            bytes,
            queued_at: now,
        });
    }

    fn drain_outbound_for_peer(&mut self, peer_id: &str) -> Vec<Vec<u8>> {
        let now = Instant::now();
        self.prune_outbound_queue(now);
        let mut drained = Vec::new();
        let mut remaining = VecDeque::with_capacity(self.outbound_queue.len());
        while let Some(item) = self.outbound_queue.pop_front() {
            let matches = match item.target_id.as_deref() {
                None => true,
                Some(t) => t == peer_id,
            };
            if matches {
                drained.push(item.bytes);
            } else {
                remaining.push_back(item);
            }
        }
        self.outbound_queue = remaining;
        drained
    }

    fn resolve_targets_for_originated(
        &self,
        target_id: Option<&str>,
    ) -> Vec<mpsc::Sender<OutboundFrame>> {
        if let Some(target) = target_id {
            if let Some(peer) = self.direct_peers.get(target) {
                return vec![peer.tx.clone()];
            }
            if let Some(next_hop) = self.routes.get(target) {
                if let Some(peer) = self.direct_peers.get(next_hop) {
                    return vec![peer.tx.clone()];
                }
            }
            // Fallback flood if target route is not yet cached.
            return self.direct_peers.values().map(|p| p.tx.clone()).collect();
        }
        self.direct_peers.values().map(|p| p.tx.clone()).collect()
    }

    fn resolve_video_targets_for_originated(
        &self,
        target_id: Option<&str>,
    ) -> Vec<(mpsc::Sender<OutboundFrame>, Arc<AtomicUsize>)> {
        if let Some(target) = target_id {
            if let Some(peer) = self.direct_peers.get(target) {
                return vec![(peer.tx.clone(), Arc::clone(&peer.video_pending))];
            }
            if let Some(next_hop) = self.routes.get(target) {
                if let Some(peer) = self.direct_peers.get(next_hop) {
                    return vec![(peer.tx.clone(), Arc::clone(&peer.video_pending))];
                }
            }
            return self
                .direct_peers
                .values()
                .map(|p| (p.tx.clone(), Arc::clone(&p.video_pending)))
                .collect();
        }
        self.direct_peers
            .values()
            .map(|p| (p.tx.clone(), Arc::clone(&p.video_pending)))
            .collect()
    }

    fn resolve_relay_targets(
        &self,
        from_peer_id: &str,
        origin_id: &str,
        target_id: Option<&str>,
    ) -> Vec<mpsc::Sender<OutboundFrame>> {
        if let Some(target) = target_id {
            if let Some(peer) = self.direct_peers.get(target) {
                if target != from_peer_id {
                    return vec![peer.tx.clone()];
                }
                return Vec::new();
            }
            if let Some(next_hop) = self.routes.get(target) {
                if next_hop != from_peer_id {
                    if let Some(peer) = self.direct_peers.get(next_hop) {
                        return vec![peer.tx.clone()];
                    }
                }
            }
            return self
                .direct_peers
                .iter()
                .filter(|(pid, _)| pid.as_str() != from_peer_id && pid.as_str() != origin_id)
                .map(|(_, p)| p.tx.clone())
                .collect();
        }

        self.direct_peers
            .iter()
            .filter(|(pid, _)| pid.as_str() != from_peer_id && pid.as_str() != origin_id)
            .map(|(_, p)| p.tx.clone())
            .collect()
    }

    fn resolve_video_relay_targets(
        &self,
        from_peer_id: &str,
        origin_id: &str,
        target_id: Option<&str>,
    ) -> Vec<(mpsc::Sender<OutboundFrame>, Arc<AtomicUsize>)> {
        if let Some(target) = target_id {
            if let Some(peer) = self.direct_peers.get(target) {
                if target != from_peer_id {
                    return vec![(peer.tx.clone(), Arc::clone(&peer.video_pending))];
                }
                return Vec::new();
            }
            if let Some(next_hop) = self.routes.get(target) {
                if next_hop != from_peer_id {
                    if let Some(peer) = self.direct_peers.get(next_hop) {
                        return vec![(peer.tx.clone(), Arc::clone(&peer.video_pending))];
                    }
                }
            }
            return self
                .direct_peers
                .iter()
                .filter(|(pid, _)| pid.as_str() != from_peer_id && pid.as_str() != origin_id)
                .map(|(_, p)| (p.tx.clone(), Arc::clone(&p.video_pending)))
                .collect();
        }

        self.direct_peers
            .iter()
            .filter(|(pid, _)| pid.as_str() != from_peer_id && pid.as_str() != origin_id)
            .map(|(_, p)| (p.tx.clone(), Arc::clone(&p.video_pending)))
            .collect()
    }
}

fn should_buffer_when_offline(payload: &PacketPayload) -> bool {
    matches!(
        payload,
        PacketPayload::ClipboardUpdate { .. }
            | PacketPayload::NotificationPost { .. }
            | PacketPayload::NotificationDismiss { .. }
            | PacketPayload::NotificationAction { .. }
            | PacketPayload::ScreenControl { .. }
            | PacketPayload::InputEvent { .. }
            | PacketPayload::CameraControl { .. }
            | PacketPayload::MediaState { .. }
            | PacketPayload::MediaCommand { .. }
            | PacketPayload::CallState { .. }
            | PacketPayload::RingDevice { .. }
            | PacketPayload::OpenUrl { .. }
            | PacketPayload::WifiDirectOffer { .. }
    )
}

fn send_video_frame_bounded(
    tx: &mpsc::Sender<OutboundFrame>,
    pending: &Arc<AtomicUsize>,
    frame_kind: u8,
    body: Vec<u8>,
) {
    if pending.load(Ordering::Acquire) >= MAX_PENDING_VIDEO_FRAMES {
        return;
    }
    pending.fetch_add(1, Ordering::AcqRel);
    let frame = if frame_kind == FRAME_KIND_SCREEN_FRAME {
        OutboundFrame::ScreenFrame(body)
    } else {
        OutboundFrame::CameraFrame(body)
    };
    if tx.try_send(frame).is_err() {
        pending.fetch_sub(1, Ordering::AcqRel);
    }
}

fn transport_priority(kind: TransportKind) -> u8 {
    match kind {
        TransportKind::WifiDirect => 0,
        TransportKind::Lan => 1,
        TransportKind::Tailscale => 2,
        TransportKind::Wan => 3,
        TransportKind::Relay => 4,
    }
}

struct LocalStatus {
    battery_percent: Option<u8>,
    is_charging: Option<bool>,
    screen_on: bool,
}

struct MeshState {
    config: MeshNodeConfig,
    psk: [u8; 32],
    listen_addr: Option<SocketAddr>,
    event_tx: broadcast::Sender<MeshEvent>,
    shutdown_tx: watch::Sender<bool>,
    peer_change_notify: Notify,
    conn_id_seq: AtomicU64,
    ping_seq: AtomicU64,
    lamport_atomic: AtomicU64,
    sync_paused: AtomicBool,
    local_status: Mutex<LocalStatus>,
    clipboard: Mutex<ClipboardTracker>,
    transfers: Mutex<IncomingTransferManager>,
    cancelled_outgoing: Mutex<HashSet<String>>,
    router: Mutex<RouterState>,
}

impl MeshState {
    fn next_conn_id(&self) -> u64 {
        self.conn_id_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn build_local_presence_payload(&self, transport_kind: Option<TransportKind>) -> PacketPayload {
        let status = self.local_status.lock().await;
        PacketPayload::PresenceUpdate {
            device_id: self.config.device_id.clone(),
            device_name: self.config.device_name.clone(),
            platform: self.config.platform,
            app_version: self.config.app_version.clone(),
            battery_percent: status.battery_percent,
            is_charging: status.is_charging,
            screen_on: status.screen_on,
            clipboard_mode: self.config.clipboard_mode.clone(),
            sync_paused: self.sync_paused.load(Ordering::Acquire),
            transport_kind: transport_kind.map(|t| t.as_str().to_string()),
            rtt_ms: None,
        }
    }

    async fn tick_lamport(&self) -> u64 {
        let mut tracker = self.clipboard.lock().await;
        let ts = tracker.tick_lamport();
        self.lamport_atomic.store(ts, Ordering::Release);
        ts
    }

    async fn observe_lamport(&self, remote_ts: u64) -> u64 {
        let mut tracker = self.clipboard.lock().await;
        let ts = tracker.observe_remote_lamport(remote_ts);
        self.lamport_atomic.store(ts, Ordering::Release);
        ts
    }

    async fn send_originated_envelope(&self, env: PacketEnvelope) -> Result<(), CoreError> {
        let target_id = env.target_id.clone();
        let bufferable = should_buffer_when_offline(&env.payload);
        let bytes = serde_json::to_vec(&env)?;
        let targets = {
            let mut router = self.router.lock().await;
            router.seen_msg_ids.insert(env.msg_id);
            let resolved = router.resolve_targets_for_originated(target_id.as_deref());
            if resolved.is_empty() && bufferable {
                router.enqueue_offline(target_id, bytes.clone());
            }
            resolved
        };
        for tx in targets {
            let _ = tx.send(OutboundFrame::Control(bytes.clone())).await;
        }
        Ok(())
    }

    async fn send_file_ack(
        &self,
        target_device_id: &str,
        transfer_id: String,
        completed: bool,
        verified: bool,
        error: Option<String>,
    ) {
        let ts = self.tick_lamport().await;
        let env = PacketEnvelope::new_unicast(
            &self.config.device_id,
            target_device_id,
            ts,
            PacketPayload::FileAck {
                transfer_id,
                completed,
                verified,
                error,
            },
        );
        let _ = self.send_originated_envelope(env).await;
    }

    fn prefers_outbound(&self, peer_id: &str) -> bool {
        self.config.device_id.as_str() < peer_id
    }

    async fn register_peer_connection(
        self: &Arc<Self>,
        peer_id: String,
        conn_id: u64,
        is_outbound: bool,
        transport_kind: TransportKind,
        tx: mpsc::Sender<OutboundFrame>,
        video_pending: Arc<AtomicUsize>,
    ) -> Result<(), u16> {
        let (old_tx, existing_presence, replayed_peers, queued_envelopes) = {
            let mut router = self.router.lock().await;
            let mut replaced_tx = None;

            if let Some(existing) = router.direct_peers.get(&peer_id) {
                // Only apply deterministic mutual-dial tie-breaking when opposite directions
                // collide (one outbound + one inbound). Same-direction reconnects (e.g. Android
                // reconnecting over LAN or failing over from stale LAN to Tailscale) ALWAYS
                // atomically replace the superseded session so the peer never drops to 0 online.
                if existing.is_outbound != is_outbound {
                    let existing_prio = transport_priority(existing.transport_kind);
                    let new_prio = transport_priority(transport_kind);
                    if new_prio > existing_prio {
                        return Err(CLOSE_CODE_DUPLICATE_PEER);
                    } else if new_prio == existing_prio {
                        let prefer_outbound = self.prefers_outbound(&peer_id);
                        let new_is_preferred = is_outbound == prefer_outbound;
                        if !new_is_preferred {
                            return Err(CLOSE_CODE_DUPLICATE_PEER);
                        }
                    }
                }
                replaced_tx = Some(existing.tx.clone());
            }

            // Atomically replace the active direct peer entry BEFORE closing the old socket,
            // so `unregister_peer_connection` for the old `conn_id` is a clean no-op and
            // `connected_peers()` never drops to 0 during handoff.
            router.direct_peers.insert(
                peer_id.clone(),
                DirectPeer {
                    conn_id,
                    is_outbound,
                    transport_kind,
                    rtt_ms: None,
                    tx: tx.clone(),
                    video_pending,
                },
            );
            router.routes.insert(peer_id.clone(), peer_id.clone());

            if let Some(known) = router.known_peers.get_mut(&peer_id) {
                known.transport_kind = transport_kind;
            }
            let existing_presence = router.known_peers.get(&peer_id).cloned();
            let replayed_peers: Vec<PeerInfo> = router
                .known_peers
                .values()
                .filter(|p| p.device_id != peer_id && p.device_id != self.config.device_id)
                .cloned()
                .collect();
            let queued = router.drain_outbound_for_peer(&peer_id);

            (replaced_tx, existing_presence, replayed_peers, queued)
        };

        if let Some(old) = old_tx {
            if let Some(updated_presence) = existing_presence {
                let _ = self
                    .event_tx
                    .send(MeshEvent::PeerPresenceUpdated(updated_presence));
            }
            let _ = old
                .send(OutboundFrame::Close(
                    CLOSE_CODE_DUPLICATE_PEER,
                    "replaced by newer session".into(),
                ))
                .await;
        } else {
            let _ = self.event_tx.send(MeshEvent::PeerConnected {
                device_id: peer_id.clone(),
                presence: existing_presence,
            });
        }

        // Send our own PresenceUpdate immediately to the newly connected peer.
        let local_presence = self.build_local_presence_payload(Some(transport_kind)).await;
        let lamport = self.lamport_atomic.load(Ordering::Acquire);
        let own_env =
            PacketEnvelope::new_broadcast(&self.config.device_id, lamport, local_presence);
        if let Ok(bytes) = serde_json::to_vec(&own_env) {
            {
                let mut router = self.router.lock().await;
                router.seen_msg_ids.insert(own_env.msg_id);
            }
            let _ = tx.send(OutboundFrame::Control(bytes)).await;
        }

        // Replay cached latest PresenceUpdate of all other known peers to this new peer.
        for peer_info in replayed_peers {
            let replay_env = PacketEnvelope {
                msg_id: Uuid::new_v4().to_string(),
                origin_id: peer_info.device_id.clone(),
                target_id: Some(peer_id.clone()),
                hop_count: 1,
                max_hops: DEFAULT_MAX_HOPS,
                lamport_ts: lamport,
                timestamp_ms: current_unix_ms(),
                payload: peer_info.to_presence_payload(),
            };
            if let Ok(bytes) = serde_json::to_vec(&replay_env) {
                let _ = tx.send(OutboundFrame::Control(bytes)).await;
            }
        }

        // Flush any buffered offline envelopes.
        for bytes in queued_envelopes {
            let _ = tx.send(OutboundFrame::Control(bytes)).await;
        }

        // Immediately send StateSyncRequest to reconcile missed clipboard state after reconnect.
        let (last_known_lamport_ts, last_clipboard_sha256) = {
            let tracker = self.clipboard.lock().await;
            (
                tracker.current_lamport(),
                tracker.current_state().map(|s| s.sha256.clone()),
            )
        };
        let sync_env = PacketEnvelope::new_unicast(
            &self.config.device_id,
            &peer_id,
            last_known_lamport_ts,
            PacketPayload::StateSyncRequest {
                last_known_lamport_ts,
                last_clipboard_sha256,
            },
        );
        if let Ok(bytes) = serde_json::to_vec(&sync_env) {
            {
                let mut router = self.router.lock().await;
                router.seen_msg_ids.insert(sync_env.msg_id);
            }
            let _ = tx.send(OutboundFrame::Control(bytes)).await;
        }

        self.peer_change_notify.notify_waiters();
        Ok(())
    }

    async fn unregister_peer_connection(&self, peer_id: &str, conn_id: u64, reason: String) {
        let (was_active, orphaned_peers) = {
            let mut router = self.router.lock().await;
            let is_current = router
                .direct_peers
                .get(peer_id)
                .is_some_and(|p| p.conn_id == conn_id);
            if !is_current {
                return;
            }

            router.direct_peers.remove(peer_id);
            router.known_peers.remove(peer_id);
            router.routes.remove(peer_id);

            // Clean up any indirect peers whose only route was via this disconnected peer.
            let mut orphaned = Vec::new();
            let routed_through: Vec<String> = router
                .routes
                .iter()
                .filter(|(_, next_hop)| next_hop.as_str() == peer_id)
                .map(|(dest, _)| dest.clone())
                .collect();
            for dest in routed_through {
                router.routes.remove(&dest);
                if !router.direct_peers.contains_key(&dest)
                    && router.known_peers.remove(&dest).is_some()
                {
                    orphaned.push(dest);
                }
            }

            // Remove any file/video relay entries originated on this dropped connection.
            router
                .file_relay_routes
                .retain(|_, entry| entry.origin_conn_id != conn_id);
            router
                .video_relay_routes
                .retain(|_, entry| entry.origin_conn_id != conn_id);

            (true, orphaned)
        };

        if !was_active {
            return;
        }

        let _ = self.event_tx.send(MeshEvent::PeerDisconnected {
            device_id: peer_id.to_string(),
            reason: reason.clone(),
        });

        let ts = self.tick_lamport().await;
        let disc_env = PacketEnvelope::new_broadcast(
            &self.config.device_id,
            ts,
            PacketPayload::PeerDisconnected {
                device_id: peer_id.to_string(),
                reason: reason.clone(),
            },
        );
        let _ = self.send_originated_envelope(disc_env).await;

        for orphan_id in orphaned_peers {
            let _ = self.event_tx.send(MeshEvent::PeerDisconnected {
                device_id: orphan_id.clone(),
                reason: "relay_disconnected".into(),
            });
            let ts = self.tick_lamport().await;
            let env = PacketEnvelope::new_broadcast(
                &self.config.device_id,
                ts,
                PacketPayload::PeerDisconnected {
                    device_id: orphan_id,
                    reason: "relay_disconnected".into(),
                },
            );
            let _ = self.send_originated_envelope(env).await;
        }

        self.peer_change_notify.notify_waiters();
    }

    async fn handle_control_frame(
        self: &Arc<Self>,
        from_peer_id: &str,
        from_conn_id: u64,
        from_tx: &mpsc::Sender<OutboundFrame>,
        body: &[u8],
    ) -> Result<(), CoreError> {
        let env: PacketEnvelope = serde_json::from_slice(body)?;

        if env.origin_id == self.config.device_id {
            return Ok(());
        }

        // Link-local Ping/Pong heartbeat handling (never relayed).
        match &env.payload {
            PacketPayload::Ping { seq, sent_at_ms } => {
                let lamport = self.lamport_atomic.load(Ordering::Acquire);
                let pong = PacketEnvelope::new_unicast(
                    &self.config.device_id,
                    from_peer_id,
                    lamport,
                    PacketPayload::Pong {
                        seq: *seq,
                        ping_sent_at_ms: *sent_at_ms,
                    },
                );
                if let Ok(bytes) = serde_json::to_vec(&pong) {
                    let _ = from_tx.send(OutboundFrame::Control(bytes)).await;
                }
                return Ok(());
            }
            PacketPayload::Pong {
                ping_sent_at_ms, ..
            } => {
                let rtt = current_unix_ms()
                    .saturating_sub(*ping_sent_at_ms)
                    .min(u32::MAX as u64) as u32;
                let mut router = self.router.lock().await;
                if let Some(peer) = router.direct_peers.get_mut(from_peer_id) {
                    peer.rtt_ms = Some(rtt);
                }
                if let Some(info) = router.known_peers.get_mut(from_peer_id) {
                    info.rtt_ms = Some(rtt);
                }
                return Ok(());
            }
            _ => {}
        }

        let is_for_us = match env.target_id.as_deref() {
            None => true,
            Some(target) => target == self.config.device_id,
        };

        let should_forward = match env.target_id.as_deref() {
            None => env.hop_count < env.max_hops,
            Some(target) => target != self.config.device_id && env.hop_count < env.max_hops,
        };

        let relay_targets = {
            let mut router = self.router.lock().await;
            if !router.seen_msg_ids.insert(env.msg_id.clone()) {
                return Ok(());
            }
            router
                .routes
                .insert(env.origin_id.clone(), from_peer_id.to_string());

            // Record streaming file relay metadata on FileOffer before chunks arrive.
            if let PacketPayload::FileOffer {
                ref transfer_id, ..
            } = env.payload
            {
                if let Ok(tid) = Uuid::parse_str(transfer_id) {
                    router.record_file_relay(
                        tid,
                        FileRelayEntry {
                            origin_conn_id: from_conn_id,
                            origin_device_id: env.origin_id.clone(),
                            target_id: env.target_id.clone(),
                            hop_count: env.hop_count,
                            max_hops: env.max_hops,
                        },
                    );
                }
            }

            // Record video relay metadata on ScreenControl / CameraControl.
            match &env.payload {
                PacketPayload::ScreenControl {
                    session_id, action, ..
                } => {
                    if let Ok(sid) = Uuid::parse_str(session_id) {
                        if action == "stop" {
                            router.remove_video_relay(&sid);
                        } else {
                            router.record_video_relay(
                                sid,
                                VideoRelayEntry {
                                    origin_conn_id: from_conn_id,
                                    initiator_device_id: env.origin_id.clone(),
                                    target_id: env.target_id.clone(),
                                    hop_count: env.hop_count,
                                    max_hops: env.max_hops,
                                },
                            );
                        }
                    }
                }
                PacketPayload::CameraControl {
                    session_id, action, ..
                } => {
                    if let Ok(sid) = Uuid::parse_str(session_id) {
                        if action == "stop_preview" {
                            router.remove_video_relay(&sid);
                        } else {
                            router.record_video_relay(
                                sid,
                                VideoRelayEntry {
                                    origin_conn_id: from_conn_id,
                                    initiator_device_id: env.origin_id.clone(),
                                    target_id: env.target_id.clone(),
                                    hop_count: env.hop_count,
                                    max_hops: env.max_hops,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }

            if should_forward {
                router.resolve_relay_targets(from_peer_id, &env.origin_id, env.target_id.as_deref())
            } else {
                Vec::new()
            }
        };

        // Forward control envelope preserving msg_id, origin_id, target_id, lamport_ts, timestamp_ms, payload.
        if !relay_targets.is_empty() {
            let mut forwarded = env.clone();
            forwarded.hop_count = env.hop_count.saturating_add(1);
            if let Ok(bytes) = serde_json::to_vec(&forwarded) {
                for tx in relay_targets {
                    let _ = tx.send(OutboundFrame::Control(bytes.clone())).await;
                }
            }
        }

        // Remove file relay entry on terminal file control packets.
        match &env.payload {
            PacketPayload::FileComplete { transfer_id }
            | PacketPayload::FileCancel { transfer_id, .. } => {
                if let Ok(tid) = Uuid::parse_str(transfer_id) {
                    let mut router = self.router.lock().await;
                    router.remove_file_relay(&tid);
                }
            }
            _ => {}
        }

        if !is_for_us {
            return Ok(());
        }

        // Process locally targeted or broadcast payload.
        match &env.payload {
            PacketPayload::PresenceUpdate {
                device_id,
                device_name,
                platform,
                app_version,
                battery_percent,
                is_charging,
                screen_on,
                clipboard_mode,
                sync_paused,
                transport_kind,
                rtt_ms,
            } => {
                if device_id == &self.config.device_id {
                    return Ok(());
                }
                let info = {
                    let mut router = self.router.lock().await;
                    let (resolved_transport, resolved_rtt) =
                        if let Some(direct) = router.direct_peers.get(device_id) {
                            (direct.transport_kind, direct.rtt_ms.or(*rtt_ms))
                        } else if env.hop_count > 0 {
                            (TransportKind::Relay, *rtt_ms)
                        } else {
                            let parsed = transport_kind
                                .as_deref()
                                .and_then(TransportKind::from_str_opt)
                                .unwrap_or(TransportKind::Lan);
                            (parsed, *rtt_ms)
                        };
                    let info = PeerInfo {
                        device_id: device_id.clone(),
                        device_name: device_name.clone(),
                        platform: *platform,
                        app_version: app_version.clone(),
                        battery_percent: *battery_percent,
                        is_charging: *is_charging,
                        screen_on: *screen_on,
                        clipboard_mode: clipboard_mode.clone(),
                        sync_paused: *sync_paused,
                        transport_kind: resolved_transport,
                        rtt_ms: resolved_rtt,
                    };
                    router.known_peers.insert(device_id.clone(), info.clone());
                    router
                        .routes
                        .insert(device_id.clone(), from_peer_id.to_string());
                    info
                };
                let _ = self.event_tx.send(MeshEvent::PeerPresenceUpdated(info));
            }
            PacketPayload::PeerDisconnected { device_id, reason } => {
                if device_id == &self.config.device_id {
                    return Ok(());
                }
                let removed = {
                    let mut router = self.router.lock().await;
                    if router.direct_peers.contains_key(device_id) {
                        false
                    } else {
                        router.routes.remove(device_id);
                        router.known_peers.remove(device_id).is_some()
                    }
                };
                if removed {
                    let _ = self.event_tx.send(MeshEvent::PeerDisconnected {
                        device_id: device_id.clone(),
                        reason: reason.clone(),
                    });
                }
            }
            PacketPayload::ClipboardUpdate { .. } => {
                if self.sync_paused.load(Ordering::Acquire) {
                    let _ = self.observe_lamport(env.lamport_ts).await;
                    return Ok(());
                }
                let maybe_payload = {
                    let mut tracker = self.clipboard.lock().await;
                    let res = tracker.on_remote_update(&env.origin_id, env.lamport_ts, &env.payload);
                    self.lamport_atomic
                        .store(tracker.current_lamport(), Ordering::Release);
                    res
                };
                match maybe_payload {
                    Ok(Some(clip)) => {
                        let _ = self.event_tx.send(MeshEvent::ClipboardReceived(clip));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        warn!(origin = %env.origin_id, error = %err, "rejected invalid remote clipboard update");
                    }
                }
            }
            PacketPayload::FileOffer { transfer_id, .. } => {
                let res = {
                    let mut mgr = self.transfers.lock().await;
                    mgr.handle_offer(&env.origin_id, &env.payload).await
                };
                if let Err(err) = res {
                    self.send_file_ack(
                        &env.origin_id,
                        transfer_id.clone(),
                        false,
                        false,
                        Some(err.to_string()),
                    )
                    .await;
                }
            }
            PacketPayload::FileComplete { transfer_id } => {
                let res = {
                    let mut mgr = self.transfers.lock().await;
                    mgr.handle_complete(transfer_id).await
                };
                match res {
                    Ok(completed) => {
                        self.send_file_ack(
                            &env.origin_id,
                            transfer_id.clone(),
                            true,
                            true,
                            None,
                        )
                        .await;
                        let _ = self.event_tx.send(MeshEvent::FileReceived(completed));
                    }
                    Err(err) => {
                        self.send_file_ack(
                            &env.origin_id,
                            transfer_id.clone(),
                            false,
                            false,
                            Some(err.to_string()),
                        )
                        .await;
                    }
                }
            }
            PacketPayload::FileAck {
                transfer_id,
                verified,
                error,
                ..
            } => {
                let _ = self.event_tx.send(MeshEvent::FileAckReceived {
                    transfer_id: transfer_id.clone(),
                    from_device_id: env.origin_id.clone(),
                    verified: *verified,
                    error: error.clone(),
                });
            }
            PacketPayload::FileCancel { transfer_id, .. } => {
                let mut mgr = self.transfers.lock().await;
                let _ = mgr.handle_cancel(transfer_id).await;
            }
            PacketPayload::NotificationPost {
                notif_key,
                app_package,
                app_name,
                title,
                body,
                dismissible,
                ..
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::NotificationPosted {
                    from_device_id: env.origin_id.clone(),
                    notif_key: notif_key.clone(),
                    app_package: app_package.clone(),
                    app_name: app_name.clone(),
                    title: title.clone(),
                    body: body.clone(),
                    dismissible: *dismissible,
                });
            }
            PacketPayload::NotificationDismiss { notif_key } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::NotificationDismissed {
                    notif_key: notif_key.clone(),
                });
            }
            PacketPayload::NotificationAction {
                notif_key,
                action_id,
                reply_text,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::NotificationActionRequested {
                    from_device_id: env.origin_id.clone(),
                    notif_key: notif_key.clone(),
                    action_id: action_id.clone(),
                    reply_text: reply_text.clone(),
                });
            }
            PacketPayload::ScreenControl {
                session_id,
                action,
                max_width,
                fps,
                quality,
                active,
                error,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::ScreenControlReceived {
                    from_device_id: env.origin_id.clone(),
                    session_id: session_id.clone(),
                    action: action.clone(),
                    max_width: *max_width,
                    fps: *fps,
                    quality: *quality,
                    active: *active,
                    error: error.clone(),
                });
            }
            PacketPayload::InputEvent {
                session_id,
                kind,
                norm_x,
                norm_y,
                end_norm_x,
                end_norm_y,
                duration_ms,
                scroll_dx,
                scroll_dy,
                key_code,
                text,
            } => {
                let _ = self.event_tx.send(MeshEvent::InputEventReceived {
                    from_device_id: env.origin_id.clone(),
                    session_id: session_id.clone(),
                    kind: kind.clone(),
                    norm_x: *norm_x,
                    norm_y: *norm_y,
                    end_norm_x: *end_norm_x,
                    end_norm_y: *end_norm_y,
                    duration_ms: *duration_ms,
                    scroll_dx: *scroll_dx,
                    scroll_dy: *scroll_dy,
                    key_code: *key_code,
                    text: text.clone(),
                });
            }
            PacketPayload::CameraControl {
                session_id,
                action,
                facing,
                quality,
                active,
                error,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::CameraControlReceived {
                    from_device_id: env.origin_id.clone(),
                    session_id: session_id.clone(),
                    action: action.clone(),
                    facing: facing.clone(),
                    quality: *quality,
                    active: *active,
                    error: error.clone(),
                });
            }
            PacketPayload::MediaState {
                title,
                artist,
                album,
                is_playing,
                volume_percent,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::MediaStateUpdated {
                    from_device_id: env.origin_id.clone(),
                    title: title.clone(),
                    artist: artist.clone(),
                    album: album.clone(),
                    is_playing: *is_playing,
                    volume_percent: *volume_percent,
                });
            }
            PacketPayload::MediaCommand {
                command,
                volume_percent,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::MediaCommandReceived {
                    from_device_id: env.origin_id.clone(),
                    command: command.clone(),
                    volume_percent: *volume_percent,
                });
            }
            PacketPayload::CallState {
                call_id,
                state,
                caller_name,
                caller_number,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::CallStateUpdated {
                    from_device_id: env.origin_id.clone(),
                    call_id: call_id.clone(),
                    state: state.clone(),
                    caller_name: caller_name.clone(),
                    caller_number: caller_number.clone(),
                });
            }
            PacketPayload::RingDevice { enable, reason } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::RingRequested {
                    from_device_id: env.origin_id.clone(),
                    enable: *enable,
                    reason: reason.clone(),
                });
            }
            PacketPayload::OpenUrl { url } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::OpenUrlRequested {
                    from_device_id: env.origin_id.clone(),
                    url: url.clone(),
                });
            }
            PacketPayload::StateSyncRequest {
                last_known_lamport_ts,
                last_clipboard_sha256,
            } => {
                if self.sync_paused.load(Ordering::Acquire) {
                    return Ok(());
                }
                let replay_env = {
                    let tracker = self.clipboard.lock().await;
                    match (tracker.current_state(), tracker.current_payload()) {
                        (Some(st), Some(clip))
                            if st.origin_id != env.origin_id
                                && (st.lamport_ts > *last_known_lamport_ts
                                    || last_clipboard_sha256.as_deref()
                                        != Some(st.sha256.as_str())) =>
                        {
                            Some(PacketEnvelope::new_unicast(
                                &st.origin_id,
                                &env.origin_id,
                                st.lamport_ts,
                                PacketPayload::ClipboardUpdate {
                                    mime_type: clip.mime.as_str().to_string(),
                                    sha256: clip.sha256_hex.clone(),
                                    byte_len: clip.bytes.len(),
                                    data_b64: BASE64_STD.encode(&clip.bytes),
                                },
                            ))
                        }
                        _ => None,
                    }
                };
                if let Some(clip_env) = replay_env {
                    if let Ok(bytes) = serde_json::to_vec(&clip_env) {
                        {
                            let mut router = self.router.lock().await;
                            router.seen_msg_ids.insert(clip_env.msg_id);
                        }
                        let _ = from_tx.send(OutboundFrame::Control(bytes)).await;
                    }
                }
            }
            PacketPayload::WifiDirectOffer {
                active,
                ssid,
                passphrase,
                host,
                port,
            } => {
                let _ = self.observe_lamport(env.lamport_ts).await;
                let _ = self.event_tx.send(MeshEvent::WifiDirectOfferReceived {
                    from_device_id: env.origin_id.clone(),
                    active: *active,
                    ssid: ssid.clone(),
                    passphrase: passphrase.clone(),
                    host: host.clone(),
                    port: *port,
                });
            }
            PacketPayload::Ping { .. } | PacketPayload::Pong { .. } => {}
        }

        Ok(())
    }

    async fn handle_file_chunk_frame(
        self: &Arc<Self>,
        from_peer_id: &str,
        from_conn_id: u64,
        body: Vec<u8>,
    ) -> Result<(), CoreError> {
        if body.len() < FILE_CHUNK_HEADER_LEN {
            return Err(CoreError::ProtocolViolation(format!(
                "file chunk frame too short: {} bytes",
                body.len()
            )));
        }
        let transfer_id = Uuid::from_slice(&body[0..16])
            .map_err(|e| CoreError::ProtocolViolation(format!("invalid transfer_id UUID: {e}")))?;

        let (entry_opt, relay_targets) = {
            let router = self.router.lock().await;
            let entry = router.file_relay_routes.get(&transfer_id).cloned();
            let targets = match &entry {
                Some(e) if e.origin_conn_id == from_conn_id && e.hop_count < e.max_hops => {
                    let should_relay = match e.target_id.as_deref() {
                        None => true,
                        Some(target) => target != self.config.device_id,
                    };
                    if should_relay {
                        router.resolve_relay_targets(
                            from_peer_id,
                            &e.origin_device_id,
                            e.target_id.as_deref(),
                        )
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            };
            (entry, targets)
        };

        // O(1)-RAM streaming relay without decoding or buffering the file.
        for tx in relay_targets {
            let _ = tx.send(OutboundFrame::FileChunk(body.clone())).await;
        }

        let is_for_us = match &entry_opt {
            None => true,
            Some(e) => match e.target_id.as_deref() {
                None => true,
                Some(target) => target == self.config.device_id,
            },
        };

        if !is_for_us {
            return Ok(());
        }

        let origin_device_id = entry_opt
            .as_ref()
            .map(|e| e.origin_device_id.clone())
            .unwrap_or_else(|| from_peer_id.to_string());

        let chunk = match FileChunkFrame::decode_body(&body) {
            Ok(c) => c,
            Err(err) => {
                let mut mgr = self.transfers.lock().await;
                let _ = mgr.handle_cancel(&transfer_id.to_string()).await;
                self.send_file_ack(
                    &origin_device_id,
                    transfer_id.to_string(),
                    false,
                    false,
                    Some(err.to_string()),
                )
                .await;
                return Ok(());
            }
        };

        let res = {
            let mut mgr = self.transfers.lock().await;
            mgr.handle_chunk(chunk).await
        };

        match res {
            Ok(progress) => {
                let _ = self.event_tx.send(MeshEvent::FileProgress {
                    transfer_id: progress.transfer_id,
                    file_name: progress.file_name,
                    received_bytes: progress.received_bytes,
                    total_bytes: progress.total_bytes,
                });
            }
            Err(err) => {
                self.send_file_ack(
                    &origin_device_id,
                    transfer_id.to_string(),
                    false,
                    false,
                    Some(err.to_string()),
                )
                .await;
            }
        }

        Ok(())
    }

    async fn handle_video_frame(
        self: &Arc<Self>,
        from_peer_id: &str,
        from_conn_id: u64,
        frame_kind: u8,
        body: Vec<u8>,
    ) -> Result<(), CoreError> {
        if body.len() < VIDEO_FRAME_HEADER_LEN {
            return Err(CoreError::ProtocolViolation(format!(
                "video frame too short: {} bytes",
                body.len()
            )));
        }
        let session_id = Uuid::from_slice(&body[0..16])
            .map_err(|e| CoreError::ProtocolViolation(format!("invalid session_id UUID: {e}")))?;

        let (entry_opt, relay_targets, is_for_us, origin_device_id) = {
            let router = self.router.lock().await;
            let entry = router.video_relay_routes.get(&session_id).cloned();
            match &entry {
                Some(e) => {
                    let from_initiator =
                        e.origin_conn_id == from_conn_id || e.initiator_device_id == from_peer_id;
                    let relay_dest = if from_initiator {
                        e.target_id.as_deref()
                    } else {
                        Some(e.initiator_device_id.as_str())
                    };
                    let for_us = match relay_dest {
                        None => true,
                        Some(t) => t == self.config.device_id,
                    };
                    let targets = if !for_us && e.hop_count < e.max_hops {
                        router.resolve_video_relay_targets(
                            from_peer_id,
                            from_peer_id,
                            relay_dest,
                        )
                    } else if relay_dest.is_none() && e.hop_count < e.max_hops {
                        router.resolve_video_relay_targets(
                            from_peer_id,
                            &e.initiator_device_id,
                            None,
                        )
                    } else {
                        Vec::new()
                    };
                    let origin = if from_initiator {
                        e.initiator_device_id.clone()
                    } else {
                        from_peer_id.to_string()
                    };
                    (entry, targets, for_us, origin)
                }
                None => (None, Vec::new(), true, from_peer_id.to_string()),
            }
        };

        // O(1)-RAM low-latency video relay dropping stale frames if >2 are queued.
        for (tx, pending) in relay_targets {
            send_video_frame_bounded(&tx, &pending, frame_kind, body.clone());
        }

        let _ = entry_opt;
        if !is_for_us {
            return Ok(());
        }

        let frame = VideoStreamFrame::decode_body(&body)?;
        if frame_kind == FRAME_KIND_SCREEN_FRAME {
            let _ = self.event_tx.send(MeshEvent::ScreenFrameReceived {
                from_device_id: origin_device_id,
                frame,
            });
        } else {
            let _ = self.event_tx.send(MeshEvent::CameraFrameReceived {
                from_device_id: origin_device_id,
                frame,
            });
        }

        Ok(())
    }
}

fn configure_tcp_stream(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let sock_ref = SockRef::from(stream);
    let _ = sock_ref.set_send_buffer_size(TCP_SOCKET_BUFFER_BYTES);
    let _ = sock_ref.set_recv_buffer_size(TCP_SOCKET_BUFFER_BYTES);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(15))
        .with_interval(Duration::from_secs(5));
    let _ = sock_ref.set_tcp_keepalive(&keepalive);
}

fn parse_ws_tcp_target(url: &str) -> Option<(String, u16)> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("ws://") {
        return None;
    }
    let rest = &trimmed[5..];
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = match authority.rfind('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };
    if let Some(after_open) = host_port.strip_prefix('[') {
        let close_idx = after_open.find(']')?;
        let host = after_open[..close_idx].to_string();
        let tail = &after_open[close_idx + 1..];
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>().ok()?
        } else {
            80
        };
        Some((host, port))
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        let port = p.parse::<u16>().ok()?;
        Some((h.to_string(), port))
    } else if !host_port.is_empty() {
        Some((host_port.to_string(), 80))
    } else {
        None
    }
}

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_FRAME_BYTES);
    cfg.max_frame_size = Some(MAX_FRAME_BYTES);
    cfg.write_buffer_size = 512 * 1024;
    cfg
}

async fn send_ws_close<S>(ws: &mut WebSocketStream<S>, code: u16, reason: &str)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = CloseFrame {
        code: CloseCode::Library(code),
        reason: Cow::Owned(reason.to_string()),
    };
    let _ = ws.send(Message::Close(Some(frame))).await;
    let _ = ws.flush().await;
}

async fn recv_handshake_text<S>(ws: &mut WebSocketStream<S>) -> Result<String, CoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(item) = ws.next().await {
        let msg = item.map_err(|e| CoreError::AuthFailed(format!("websocket error: {e}")))?;
        match msg {
            Message::Text(txt) => return Ok(txt),
            Message::Ping(payload) => {
                let _ = ws.send(Message::Pong(payload)).await;
            }
            Message::Pong(_) => {}
            Message::Close(_) => {
                return Err(CoreError::AuthFailed(
                    "peer closed connection during handshake".into(),
                ));
            }
            Message::Binary(_) => {
                return Err(CoreError::AuthFailed(
                    "unexpected binary frame during handshake".into(),
                ));
            }
            Message::Frame(_) => {}
        }
    }
    Err(CoreError::AuthFailed(
        "unexpected EOF during handshake".into(),
    ))
}

fn is_supported_protocol_version(version: u32) -> bool {
    version == 1 || version == 2
}

async fn run_client_handshake<S>(
    ws: &mut WebSocketStream<S>,
    local_device_id: &str,
    psk: &[u8; 32],
) -> Result<(String, FrameCipher), CoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (client_secret, client_pub) = generate_ephemeral_keypair();
    let client_nonce = generate_nonce();

    let hello = HandshakeMessage::Hello {
        version: PROTOCOL_VERSION,
        client_device_id: local_device_id.to_string(),
        client_pub: hex::encode(client_pub),
        client_nonce: hex::encode(client_nonce),
    };
    let hello_json = serde_json::to_string(&hello)?;
    ws.send(Message::Text(hello_json))
        .await
        .map_err(|e| CoreError::AuthFailed(format!("failed sending hello: {e}")))?;

    let ack_text = recv_handshake_text(ws).await?;
    let ack: HandshakeMessage = serde_json::from_str(&ack_text)
        .map_err(|e| CoreError::AuthFailed(format!("malformed hello_ack: {e}")))?;

    let (version, server_device_id, server_pub_hex, server_nonce_hex, server_tag_hex) = match ack {
        HandshakeMessage::HelloAck {
            version,
            server_device_id,
            server_pub,
            server_nonce,
            server_tag,
        } => (
            version,
            server_device_id,
            server_pub,
            server_nonce,
            server_tag,
        ),
        _ => {
            return Err(CoreError::AuthFailed(
                "expected hello_ack handshake message".into(),
            ));
        }
    };

    if !is_supported_protocol_version(version) {
        return Err(CoreError::AuthFailed(format!(
            "unsupported server protocol version: {version}"
        )));
    }
    if server_device_id.trim().is_empty() || server_device_id == local_device_id {
        return Err(CoreError::AuthFailed(
            "invalid or self server_device_id".into(),
        ));
    }

    let server_pub = decode_hex_32(&server_pub_hex)?;
    let server_nonce = decode_hex_32(&server_nonce_hex)?;
    let server_tag = decode_hex_32(&server_tag_hex)?;

    let ecdh_shared = x25519_diffie_hellman(&client_secret, &server_pub)?;
    let keys = derive_session_keys(&ecdh_shared, psk, &client_nonce, &server_nonce);
    let transcript = compute_transcript_hash(
        local_device_id,
        &server_device_id,
        &client_pub,
        &server_pub,
        &client_nonce,
        &server_nonce,
    );

    if !verify_auth_tag(&keys.auth_key, "server-confirm", &transcript, &server_tag) {
        return Err(CoreError::AuthFailed(
            "server_tag verification failed (PSK mismatch or tampering)".into(),
        ));
    }

    let client_tag = compute_auth_tag(&keys.auth_key, "client-confirm", &transcript);
    let confirm = HandshakeMessage::AuthConfirm {
        client_tag: hex::encode(client_tag),
    };
    let confirm_json = serde_json::to_string(&confirm)?;
    ws.send(Message::Text(confirm_json))
        .await
        .map_err(|e| CoreError::AuthFailed(format!("failed sending auth_confirm: {e}")))?;

    Ok((server_device_id, FrameCipher::new_client(&keys)))
}

async fn run_server_handshake<S>(
    ws: &mut WebSocketStream<S>,
    local_device_id: &str,
    psk: &[u8; 32],
) -> Result<(String, FrameCipher), CoreError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello_text = recv_handshake_text(ws).await?;
    let hello: HandshakeMessage = serde_json::from_str(&hello_text)
        .map_err(|e| CoreError::AuthFailed(format!("malformed hello: {e}")))?;

    let (version, client_device_id, client_pub_hex, client_nonce_hex) = match hello {
        HandshakeMessage::Hello {
            version,
            client_device_id,
            client_pub,
            client_nonce,
        } => (version, client_device_id, client_pub, client_nonce),
        _ => {
            return Err(CoreError::AuthFailed(
                "expected hello handshake message".into(),
            ));
        }
    };

    if !is_supported_protocol_version(version) {
        return Err(CoreError::AuthFailed(format!(
            "unsupported client protocol version: {version}"
        )));
    }
    if client_device_id.trim().is_empty() || client_device_id == local_device_id {
        return Err(CoreError::AuthFailed(
            "invalid or self client_device_id".into(),
        ));
    }

    let client_pub = decode_hex_32(&client_pub_hex)?;
    let client_nonce = decode_hex_32(&client_nonce_hex)?;

    let (server_secret, server_pub) = generate_ephemeral_keypair();
    let server_nonce = generate_nonce();

    let ecdh_shared = x25519_diffie_hellman(&server_secret, &client_pub)?;
    let keys = derive_session_keys(&ecdh_shared, psk, &client_nonce, &server_nonce);
    let transcript = compute_transcript_hash(
        &client_device_id,
        local_device_id,
        &client_pub,
        &server_pub,
        &client_nonce,
        &server_nonce,
    );

    let server_tag = compute_auth_tag(&keys.auth_key, "server-confirm", &transcript);
    let ack = HandshakeMessage::HelloAck {
        version: PROTOCOL_VERSION,
        server_device_id: local_device_id.to_string(),
        server_pub: hex::encode(server_pub),
        server_nonce: hex::encode(server_nonce),
        server_tag: hex::encode(server_tag),
    };
    let ack_json = serde_json::to_string(&ack)?;
    ws.send(Message::Text(ack_json))
        .await
        .map_err(|e| CoreError::AuthFailed(format!("failed sending hello_ack: {e}")))?;

    let confirm_text = recv_handshake_text(ws).await?;
    let confirm: HandshakeMessage = serde_json::from_str(&confirm_text)
        .map_err(|e| CoreError::AuthFailed(format!("malformed auth_confirm: {e}")))?;

    let client_tag_hex = match confirm {
        HandshakeMessage::AuthConfirm { client_tag } => client_tag,
        _ => {
            return Err(CoreError::AuthFailed(
                "expected auth_confirm handshake message".into(),
            ));
        }
    };

    let client_tag = decode_hex_32(&client_tag_hex)?;
    if !verify_auth_tag(&keys.auth_key, "client-confirm", &transcript, &client_tag) {
        return Err(CoreError::AuthFailed(
            "client_tag verification failed".into(),
        ));
    }

    Ok((client_device_id, FrameCipher::new_server(&keys)))
}

struct SessionOutcome {
    peer_id: Option<String>,
    closed_as_duplicate: bool,
    authenticated: bool,
}

async fn run_peer_session<S>(
    state: Arc<MeshState>,
    mut ws: WebSocketStream<S>,
    is_outbound: bool,
    transport_kind: TransportKind,
) -> SessionOutcome
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let hs_result = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        if is_outbound {
            run_client_handshake(&mut ws, &state.config.device_id, &state.psk).await
        } else {
            run_server_handshake(&mut ws, &state.config.device_id, &state.psk).await
        }
    })
    .await;

    let (peer_id, cipher) = match hs_result {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => {
            warn!(local = %state.config.device_id, error = %err, "handshake failed");
            send_ws_close(&mut ws, CLOSE_CODE_AUTH_FAILED, "authentication failed").await;
            return SessionOutcome {
                peer_id: None,
                closed_as_duplicate: false,
                authenticated: false,
            };
        }
        Err(_) => {
            warn!(local = %state.config.device_id, "handshake timed out");
            send_ws_close(&mut ws, CLOSE_CODE_AUTH_FAILED, "handshake timeout").await;
            return SessionOutcome {
                peer_id: None,
                closed_as_duplicate: false,
                authenticated: false,
            };
        }
    };

    let conn_id = state.next_conn_id();
    let (out_tx, mut out_rx) = mpsc::channel::<OutboundFrame>(PEER_OUTBOUND_CHANNEL_CAP);
    let video_pending = Arc::new(AtomicUsize::new(0));

    if let Err(close_code) = state
        .register_peer_connection(
            peer_id.clone(),
            conn_id,
            is_outbound,
            transport_kind,
            out_tx.clone(),
            Arc::clone(&video_pending),
        )
        .await
    {
        debug!(local = %state.config.device_id, peer = %peer_id, "closing duplicate peer link");
        send_ws_close(&mut ws, close_code, "duplicate peer link").await;
        return SessionOutcome {
            peer_id: Some(peer_id),
            closed_as_duplicate: true,
            authenticated: true,
        };
    }

    info!(
        local = %state.config.device_id,
        peer = %peer_id,
        outbound = is_outbound,
        transport = transport_kind.as_str(),
        "authenticated Bifrost v2 peer session"
    );

    let (mut ws_sink, mut ws_stream) = ws.split();
    let (mut sealer, mut opener): (FrameSealer, FrameOpener) = cipher.into_split();
    let video_pending_writer = Arc::clone(&video_pending);

    let writer_handle = tokio::spawn(async move {
        let mut batch: Vec<OutboundFrame> = Vec::with_capacity(WRITER_MAX_COALESCE_FRAMES);
        while let Some(first) = out_rx.recv().await {
            batch.clear();
            batch.push(first);
            while batch.len() < WRITER_MAX_COALESCE_FRAMES {
                match out_rx.try_recv() {
                    Ok(next) => batch.push(next),
                    Err(_) => break,
                }
            }

            let mut should_break = false;
            for frame in batch.drain(..) {
                match frame {
                    OutboundFrame::Control(body) => {
                        match sealer.seal_frame(FRAME_KIND_CONTROL, &body) {
                            Ok(wire) => {
                                if ws_sink.feed(Message::Binary(wire)).await.is_err() {
                                    should_break = true;
                                    break;
                                }
                            }
                            Err(_) => {
                                let _ = ws_sink
                                    .send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Library(CLOSE_CODE_PROTOCOL_VIOLATION),
                                        reason: Cow::Borrowed("tx encryption error"),
                                    })))
                                    .await;
                                should_break = true;
                                break;
                            }
                        }
                    }
                    OutboundFrame::FileChunk(body) => {
                        match sealer.seal_frame(FRAME_KIND_FILE_CHUNK, &body) {
                            Ok(wire) => {
                                if ws_sink.feed(Message::Binary(wire)).await.is_err() {
                                    should_break = true;
                                    break;
                                }
                            }
                            Err(_) => {
                                let _ = ws_sink
                                    .send(Message::Close(Some(CloseFrame {
                                        code: CloseCode::Library(CLOSE_CODE_PROTOCOL_VIOLATION),
                                        reason: Cow::Borrowed("tx chunk encryption error"),
                                    })))
                                    .await;
                                should_break = true;
                                break;
                            }
                        }
                    }
                    OutboundFrame::ScreenFrame(body) => {
                        video_pending_writer.fetch_sub(1, Ordering::AcqRel);
                        match sealer.seal_frame(FRAME_KIND_SCREEN_FRAME, &body) {
                            Ok(wire) => {
                                if ws_sink.feed(Message::Binary(wire)).await.is_err() {
                                    should_break = true;
                                    break;
                                }
                            }
                            Err(_) => {
                                should_break = true;
                                break;
                            }
                        }
                    }
                    OutboundFrame::CameraFrame(body) => {
                        video_pending_writer.fetch_sub(1, Ordering::AcqRel);
                        match sealer.seal_frame(FRAME_KIND_CAMERA_FRAME, &body) {
                            Ok(wire) => {
                                if ws_sink.feed(Message::Binary(wire)).await.is_err() {
                                    should_break = true;
                                    break;
                                }
                            }
                            Err(_) => {
                                should_break = true;
                                break;
                            }
                        }
                    }
                    OutboundFrame::WsPing(payload) => {
                        if ws_sink.feed(Message::Ping(payload)).await.is_err() {
                            should_break = true;
                            break;
                        }
                    }
                    OutboundFrame::WsPong(payload) => {
                        if ws_sink.feed(Message::Pong(payload)).await.is_err() {
                            should_break = true;
                            break;
                        }
                    }
                    OutboundFrame::Close(code, reason) => {
                        let close_code = if code == 1000 {
                            CloseCode::Normal
                        } else if code == 1001 {
                            CloseCode::Away
                        } else {
                            CloseCode::Library(code)
                        };
                        let _ = ws_sink
                            .send(Message::Close(Some(CloseFrame {
                                code: close_code,
                                reason: Cow::Owned(reason),
                            })))
                            .await;
                        let _ = ws_sink.flush().await;
                        should_break = true;
                        break;
                    }
                }
            }
            if should_break || ws_sink.flush().await.is_err() {
                break;
            }
        }
    });

    let hb_interval = if state.config.heartbeat_interval.is_zero() {
        DEFAULT_HEARTBEAT_INTERVAL
    } else {
        state.config.heartbeat_interval
    };
    let mut hb_ticker = tokio::time::interval(hb_interval);
    hb_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    hb_ticker.tick().await; // Skip immediate first tick.

    let mut pending_ping_deadline: Option<tokio::time::Instant> = None;
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let mut disconnect_reason = "connection_closed".to_string();
    let mut closed_as_duplicate = false;

    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    disconnect_reason = "shutdown".into();
                    let _ = out_tx.send(OutboundFrame::Close(1000, "shutdown".into())).await;
                    break;
                }
            }
            _ = hb_ticker.tick() => {
                let seq = state.ping_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let sent_at_ms = current_unix_ms();
                let lamport = state.lamport_atomic.load(Ordering::Acquire);
                let _ = out_tx.send(OutboundFrame::WsPing(seq.to_be_bytes().to_vec())).await;
                let ping = PacketEnvelope::new_unicast(
                    &state.config.device_id,
                    &peer_id,
                    lamport,
                    PacketPayload::Ping { seq, sent_at_ms },
                );
                if let Ok(bytes) = serde_json::to_vec(&ping) {
                    let _ = out_tx.send(OutboundFrame::Control(bytes)).await;
                }
                if pending_ping_deadline.is_none() {
                    pending_ping_deadline = Some(tokio::time::Instant::now() + PONG_TIMEOUT);
                }
            }
            _ = async {
                if let Some(deadline) = pending_ping_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                warn!(peer = %peer_id, "peer pong/activity timeout (15s); closing dead connection");
                disconnect_reason = "heartbeat_timeout".into();
                let _ = out_tx.send(OutboundFrame::Close(1001, "heartbeat timeout".into())).await;
                break;
            }
            next_msg = ws_stream.next() => {
                match next_msg {
                    Some(Ok(Message::Binary(wire))) => {
                        if wire.len() > MAX_FRAME_BYTES {
                            disconnect_reason = "frame_too_large".into();
                            let _ = out_tx
                                .send(OutboundFrame::Close(
                                    CLOSE_CODE_PROTOCOL_VIOLATION,
                                    "frame exceeds MAX_FRAME_BYTES".into(),
                                ))
                                .await;
                            break;
                        }
                        match opener.open_frame(&wire) {
                            Ok((FRAME_KIND_CONTROL, body)) => {
                                pending_ping_deadline = None;
                                if let Err(err) = state
                                    .handle_control_frame(&peer_id, conn_id, &out_tx, &body)
                                    .await
                                {
                                    warn!(peer = %peer_id, error = %err, "control frame protocol violation");
                                    disconnect_reason = "protocol_violation".into();
                                    let _ = out_tx
                                        .send(OutboundFrame::Close(
                                            CLOSE_CODE_PROTOCOL_VIOLATION,
                                            err.to_string(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                            Ok((FRAME_KIND_FILE_CHUNK, body)) => {
                                pending_ping_deadline = None;
                                if let Err(err) = state
                                    .handle_file_chunk_frame(&peer_id, conn_id, body)
                                    .await
                                {
                                    warn!(peer = %peer_id, error = %err, "file chunk protocol violation");
                                    disconnect_reason = "protocol_violation".into();
                                    let _ = out_tx
                                        .send(OutboundFrame::Close(
                                            CLOSE_CODE_PROTOCOL_VIOLATION,
                                            err.to_string(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                            Ok((kind @ (FRAME_KIND_SCREEN_FRAME | FRAME_KIND_CAMERA_FRAME), body)) => {
                                pending_ping_deadline = None;
                                if let Err(err) = state
                                    .handle_video_frame(&peer_id, conn_id, kind, body)
                                    .await
                                {
                                    warn!(peer = %peer_id, error = %err, "video frame protocol violation");
                                    disconnect_reason = "protocol_violation".into();
                                    let _ = out_tx
                                        .send(OutboundFrame::Close(
                                            CLOSE_CODE_PROTOCOL_VIOLATION,
                                            err.to_string(),
                                        ))
                                        .await;
                                    break;
                                }
                            }
                            Ok((other, _)) => {
                                disconnect_reason = format!("unknown_frame_kind_{other}");
                                let _ = out_tx
                                    .send(OutboundFrame::Close(
                                        CLOSE_CODE_PROTOCOL_VIOLATION,
                                        "unknown frame kind".into(),
                                    ))
                                    .await;
                                break;
                            }
                            Err(err) => {
                                warn!(peer = %peer_id, error = %err, "failed opening encrypted frame");
                                disconnect_reason = "crypto_or_seq_violation".into();
                                let _ = out_tx
                                    .send(OutboundFrame::Close(
                                        CLOSE_CODE_PROTOCOL_VIOLATION,
                                        err.to_string(),
                                    ))
                                    .await;
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Text(_))) => {
                        warn!(peer = %peer_id, "received post-handshake text frame; closing with 4002");
                        disconnect_reason = "unexpected_text_frame".into();
                        let _ = out_tx
                            .send(OutboundFrame::Close(
                                CLOSE_CODE_PROTOCOL_VIOLATION,
                                "text frames forbidden post-handshake".into(),
                            ))
                            .await;
                        break;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        pending_ping_deadline = None;
                        let _ = out_tx.send(OutboundFrame::WsPong(payload)).await;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        pending_ping_deadline = None;
                    }
                    Some(Ok(Message::Close(frame_opt))) => {
                        if let Some(frame) = frame_opt {
                            if frame.code == CloseCode::Library(CLOSE_CODE_DUPLICATE_PEER) {
                                closed_as_duplicate = true;
                            }
                        }
                        break;
                    }
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(err)) => {
                        debug!(peer = %peer_id, error = %err, "websocket read error");
                        break;
                    }
                    None => {
                        break;
                    }
                }
            }
        }
    }

    state
        .unregister_peer_connection(&peer_id, conn_id, disconnect_reason)
        .await;

    drop(out_tx);
    let writer_abort = writer_handle.abort_handle();
    if tokio::time::timeout(Duration::from_secs(1), writer_handle)
        .await
        .is_err()
    {
        writer_abort.abort();
    }

    SessionOutcome {
        peer_id: Some(peer_id),
        closed_as_duplicate,
        authenticated: true,
    }
}

fn spawn_listener_task(state: Arc<MeshState>, listener: TcpListener) {
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, peer_addr)) => {
                            configure_tcp_stream(&stream);
                            let transport_kind = classify_ip_transport(peer_addr.ip());
                            let st = Arc::clone(&state);
                            tokio::spawn(async move {
                                let callback = |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
                                    let path = req.uri().path();
                                    if path == WS_PATH || path == WS_PATH_V2 || path == "/" {
                                        Ok(response)
                                    } else {
                                        let mut err = ErrorResponse::new(Some("Not Found".into()));
                                        *err.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::NOT_FOUND;
                                        Err(err)
                                    }
                                };
                                match accept_hdr_async_with_config(stream, callback, Some(ws_config())).await {
                                    Ok(ws) => {
                                        let _ = run_peer_session(st, ws, false, transport_kind).await;
                                    }
                                    Err(err) => {
                                        debug!(error = %err, "inbound websocket upgrade rejected");
                                    }
                                }
                            });
                        }
                        Err(err) => {
                            warn!(error = %err, "TCP listener accept error");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
    });
}

fn spawn_dialer_task(state: Arc<MeshState>, url: String, initial_delay: Duration) {
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    let transport_kind = classify_endpoint_transport(&url);
    tokio::spawn(async move {
        if !initial_delay.is_zero() {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        return;
                    }
                }
                _ = tokio::time::sleep(initial_delay) => {}
            }
        }

        let mut backoff_ms: u64 = 250;
        let mut known_peer_id: Option<String> = None;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            // If we already know the peer behind this URL and have an active connection
            // of equal or better transport priority, pause dialing until peer state changes.
            if let Some(ref pid) = known_peer_id {
                let already_connected = {
                    let router = state.router.lock().await;
                    router.direct_peers.get(pid).is_some_and(|existing| {
                        transport_priority(existing.transport_kind)
                            <= transport_priority(transport_kind)
                    })
                };
                if already_connected {
                    tokio::select! {
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                break;
                            }
                        }
                        _ = state.peer_change_notify.notified() => {}
                    }
                    continue;
                }
            }

            let session_outcome = if let Some((host, port)) = parse_ws_tcp_target(&url) {
                let dial_fut = async {
                    let tcp = tokio::time::timeout(
                        TCP_CONNECT_TIMEOUT,
                        TcpStream::connect((host.as_str(), port)),
                    )
                    .await
                    .map_err(|_| "TCP connect timeout".to_string())?
                    .map_err(|e| e.to_string())?;
                    configure_tcp_stream(&tcp);
                    let (ws, _resp) = client_async_with_config(url.as_str(), tcp, Some(ws_config()))
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>(ws)
                };
                let res = tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                    r = dial_fut => r,
                };
                match res {
                    Ok(ws) => Some(run_peer_session(Arc::clone(&state), ws, true, transport_kind).await),
                    Err(err) => {
                        debug!(url = %url, error = %err, "outbound peer connect failed");
                        None
                    }
                }
            } else {
                let connect_fut = connect_async_with_config(&url, Some(ws_config()), true);
                let connect_res = tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                    res = connect_fut => res,
                };
                match connect_res {
                    Ok((ws, _resp)) => {
                        Some(run_peer_session(Arc::clone(&state), ws, true, transport_kind).await)
                    }
                    Err(err) => {
                        debug!(url = %url, error = %err, "outbound peer connect failed");
                        None
                    }
                }
            };

            if let Some(outcome) = session_outcome {
                if let Some(pid) = outcome.peer_id {
                    known_peer_id = Some(pid);
                }
                if outcome.authenticated {
                    backoff_ms = 250;
                }
                if outcome.closed_as_duplicate {
                    continue;
                }
            }

            if *shutdown_rx.borrow() {
                break;
            }

            // Fast jittered reconnect backoff: 250ms -> 500ms -> 1s -> 2s -> 5s cap (±20% jitter).
            let min_ms = (backoff_ms * 80) / 100;
            let max_ms = (backoff_ms * 120) / 100;
            let jittered_ms: u64 = {
                let mut rng = rand::thread_rng();
                rng.gen_range(min_ms..=max_ms.max(min_ms))
            };
            let sleep_dur = Duration::from_millis(jittered_ms);
            backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);

            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }
    });
}

pub struct MeshNode;

impl MeshNode {
    pub async fn start(
        config: MeshNodeConfig,
    ) -> Result<(MeshNodeHandle, broadcast::Receiver<MeshEvent>), CoreError> {
        if config.device_id.trim().is_empty() {
            return Err(CoreError::InvalidConfig("device_id cannot be empty".into()));
        }
        if config.pairing_key.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "pairing_key cannot be empty".into(),
            ));
        }

        tokio::fs::create_dir_all(&config.download_dir).await?;

        let listener = match config.listen_addr {
            Some(addr) => Some(TcpListener::bind(addr).await?),
            None => None,
        };
        let bound_addr = match &listener {
            Some(l) => Some(l.local_addr()?),
            None => None,
        };

        let psk = derive_psk(&config.pairing_key);
        let (event_tx, event_rx) = broadcast::channel(EVENT_CHANNEL_CAP);
        let (shutdown_tx, _) = watch::channel(false);

        let mut peer_urls = config.peer_urls.clone();
        peer_urls.sort_by_key(|u| transport_priority(classify_endpoint_transport(u)));
        let has_fast_local_url = peer_urls.iter().any(|u| {
            matches!(
                classify_endpoint_transport(u),
                TransportKind::WifiDirect | TransportKind::Lan
            )
        });

        let download_dir = config.download_dir.clone();
        let device_id = config.device_id.clone();
        let max_clipboard_bytes = if config.max_clipboard_bytes == 0 {
            DEFAULT_MAX_CLIPBOARD_BYTES
        } else {
            config.max_clipboard_bytes.min(MAX_CLIPBOARD_BYTES)
        };

        let state = Arc::new(MeshState {
            config,
            psk,
            listen_addr: bound_addr,
            event_tx,
            shutdown_tx,
            peer_change_notify: Notify::new(),
            conn_id_seq: AtomicU64::new(0),
            ping_seq: AtomicU64::new(0),
            lamport_atomic: AtomicU64::new(0),
            sync_paused: AtomicBool::new(false),
            local_status: Mutex::new(LocalStatus {
                battery_percent: None,
                is_charging: None,
                screen_on: true,
            }),
            clipboard: Mutex::new(ClipboardTracker::with_max_bytes(
                device_id,
                max_clipboard_bytes,
            )),
            transfers: Mutex::new(IncomingTransferManager::new(
                download_dir,
                DEFAULT_MAX_FILE_BYTES,
            )),
            cancelled_outgoing: Mutex::new(HashSet::new()),
            router: Mutex::new(RouterState::new()),
        });

        if let Some(l) = listener {
            spawn_listener_task(Arc::clone(&state), l);
        }
        for url in peer_urls {
            let kind = classify_endpoint_transport(&url);
            let stagger = if has_fast_local_url && kind == TransportKind::Tailscale {
                TAILSCALE_STAGGER_DELAY
            } else {
                Duration::ZERO
            };
            spawn_dialer_task(Arc::clone(&state), url, stagger);
        }

        Ok((MeshNodeHandle { state }, event_rx))
    }
}

#[derive(Clone)]
pub struct MeshNodeHandle {
    state: Arc<MeshState>,
}

impl MeshNodeHandle {
    pub fn local_listen_addr(&self) -> Option<SocketAddr> {
        self.state.listen_addr
    }

    pub fn device_id(&self) -> &str {
        &self.state.config.device_id
    }

    pub fn current_lamport(&self) -> u64 {
        self.state.lamport_atomic.load(Ordering::Acquire)
    }

    pub async fn connected_peers(&self) -> Vec<PeerInfo> {
        let router = self.state.router.lock().await;
        let mut peers: Vec<PeerInfo> = router.known_peers.values().cloned().collect();
        peers.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        peers
    }

    pub async fn set_sync_paused(&self, paused: bool) -> Result<(), CoreError> {
        self.state.sync_paused.store(paused, Ordering::Release);
        let payload = self.state.build_local_presence_payload(None).await;
        let ts = self.state.tick_lamport().await;
        let env = PacketEnvelope::new_broadcast(&self.state.config.device_id, ts, payload);
        self.state.send_originated_envelope(env).await
    }

    pub async fn is_sync_paused(&self) -> bool {
        self.state.sync_paused.load(Ordering::Acquire)
    }

    pub async fn set_max_clipboard_bytes(&self, max_bytes: usize) {
        let mut tracker = self.state.clipboard.lock().await;
        tracker.set_max_bytes(max_bytes);
    }

    pub async fn update_local_battery(
        &self,
        battery_percent: Option<u8>,
        is_charging: Option<bool>,
        screen_on: bool,
    ) -> Result<(), CoreError> {
        {
            let mut status = self.state.local_status.lock().await;
            status.battery_percent = battery_percent.map(|b| b.min(100));
            status.is_charging = is_charging;
            status.screen_on = screen_on;
        }
        let payload = self.state.build_local_presence_payload(None).await;
        let ts = self.state.tick_lamport().await;
        let env = PacketEnvelope::new_broadcast(&self.state.config.device_id, ts, payload);
        self.state.send_originated_envelope(env).await
    }

    pub async fn publish_local_clipboard(
        &self,
        mime: ClipboardMime,
        bytes: Vec<u8>,
    ) -> Result<bool, CoreError> {
        self.publish_local_clipboard_with_alias(mime, bytes, None)
            .await
    }

    pub async fn publish_local_clipboard_with_alias(
        &self,
        mime: ClipboardMime,
        bytes: Vec<u8>,
        pixel_alias_hash: Option<String>,
    ) -> Result<bool, CoreError> {
        if self.state.sync_paused.load(Ordering::Acquire) {
            return Ok(false);
        }

        let produced = {
            let mut tracker = self.state.clipboard.lock().await;
            let res =
                tracker.on_local_change_with_alias(mime, bytes, pixel_alias_hash.as_deref());
            self.state
                .lamport_atomic
                .store(tracker.current_lamport(), Ordering::Release);
            res
        };

        let Some((lamport_ts, payload)) = produced else {
            return Ok(false);
        };

        let env = PacketEnvelope::new_broadcast(&self.state.config.device_id, lamport_ts, payload);
        self.state.send_originated_envelope(env).await?;
        Ok(true)
    }

    pub async fn register_clipboard_alias_hash(&self, alias_sha256_hex: String) {
        let mut tracker = self.state.clipboard.lock().await;
        tracker.register_os_pixel_alias(alias_sha256_hex);
    }

    pub async fn send_payload(
        &self,
        target_device_id: Option<String>,
        payload: PacketPayload,
    ) -> Result<(), CoreError> {
        let ts = self.state.tick_lamport().await;
        let env = match target_device_id {
            Some(target) => {
                PacketEnvelope::new_unicast(&self.state.config.device_id, target, ts, payload)
            }
            None => PacketEnvelope::new_broadcast(&self.state.config.device_id, ts, payload),
        };
        self.state.send_originated_envelope(env).await
    }

    pub async fn send_screen_frame(
        &self,
        target_device_id: Option<String>,
        frame: VideoStreamFrame,
    ) -> Result<(), CoreError> {
        let body = frame.encode_body();
        if body.len() > MAX_FRAME_BYTES {
            return Err(CoreError::PayloadTooLarge {
                size: body.len(),
                max: MAX_FRAME_BYTES,
            });
        }
        let targets = {
            let router = self.state.router.lock().await;
            router.resolve_video_targets_for_originated(target_device_id.as_deref())
        };
        for (tx, pending) in targets {
            send_video_frame_bounded(&tx, &pending, FRAME_KIND_SCREEN_FRAME, body.clone());
        }
        Ok(())
    }

    pub async fn send_camera_frame(
        &self,
        target_device_id: Option<String>,
        frame: VideoStreamFrame,
    ) -> Result<(), CoreError> {
        let body = frame.encode_body();
        if body.len() > MAX_FRAME_BYTES {
            return Err(CoreError::PayloadTooLarge {
                size: body.len(),
                max: MAX_FRAME_BYTES,
            });
        }
        let targets = {
            let router = self.state.router.lock().await;
            router.resolve_video_targets_for_originated(target_device_id.as_deref())
        };
        for (tx, pending) in targets {
            send_video_frame_bounded(&tx, &pending, FRAME_KIND_CAMERA_FRAME, body.clone());
        }
        Ok(())
    }

    pub async fn send_file(
        &self,
        file_path: PathBuf,
        target_device_id: Option<String>,
    ) -> Result<String, CoreError> {
        self.send_file_with_name(file_path, None, target_device_id)
            .await
    }

    pub async fn send_file_with_name(
        &self,
        file_path: PathBuf,
        override_file_name: Option<String>,
        target_device_id: Option<String>,
    ) -> Result<String, CoreError> {
        self.send_file_with_progress(
            file_path,
            override_file_name,
            target_device_id,
            |_, _, _, _| {},
        )
        .await
    }

    pub async fn send_file_with_progress<F>(
        &self,
        file_path: PathBuf,
        override_file_name: Option<String>,
        target_device_id: Option<String>,
        mut on_progress: F,
    ) -> Result<String, CoreError>
    where
        F: FnMut(&str, &str, u64, u64) + Send,
    {
        let (transfer_id, mut offer) = prepare_file_offer(&file_path, DEFAULT_CHUNK_SIZE).await?;
        let tid_str = transfer_id.to_string();

        if let Some(override_name) = override_file_name {
            if let PacketPayload::FileOffer {
                ref mut file_name, ..
            } = offer
            {
                *file_name = sanitize_filename(&override_name, &tid_str);
            }
        }

        let (final_file_name, total_bytes, total_chunks) = match &offer {
            PacketPayload::FileOffer {
                file_name,
                total_bytes,
                total_chunks,
                ..
            } => (file_name.clone(), *total_bytes, *total_chunks),
            _ => (String::new(), 0, 0),
        };

        let targets = {
            let router = self.state.router.lock().await;
            router.resolve_targets_for_originated(target_device_id.as_deref())
        };

        on_progress(&tid_str, &final_file_name, 0, total_bytes);

        // Send FileOffer control envelope.
        let offer_ts = self.state.tick_lamport().await;
        let offer_env = match &target_device_id {
            Some(target) => {
                PacketEnvelope::new_unicast(&self.state.config.device_id, target, offer_ts, offer)
            }
            None => PacketEnvelope::new_broadcast(&self.state.config.device_id, offer_ts, offer),
        };
        let offer_bytes = serde_json::to_vec(&offer_env)?;
        {
            let mut router = self.state.router.lock().await;
            router.seen_msg_ids.insert(offer_env.msg_id);
        }
        for tx in &targets {
            let _ = tx.send(OutboundFrame::Control(offer_bytes.clone())).await;
        }

        // Stream file in DEFAULT_CHUNK_SIZE (64 KiB) chunks.
        let mut file = tokio::fs::File::open(&file_path).await?;
        let mut buf = vec![0u8; DEFAULT_CHUNK_SIZE as usize];
        let mut sent_bytes: u64 = 0;
        for chunk_index in 0..total_chunks {
            let is_cancelled = {
                let mut cancelled = self.state.cancelled_outgoing.lock().await;
                cancelled.remove(&tid_str)
            };
            if is_cancelled {
                return Err(CoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "Transfer cancelled",
                )));
            }

            let mut filled = 0usize;
            while filled < buf.len() {
                let n = file.read(&mut buf[filled..]).await?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            let slice = &buf[..filled];
            let chunk_frame = FileChunkFrame {
                transfer_id,
                chunk_index,
                chunk_sha256: sha256_bytes(slice),
                data: Bytes::copy_from_slice(slice),
            };
            let body = chunk_frame.encode_body();
            for tx in &targets {
                let _ = tx.send(OutboundFrame::FileChunk(body.clone())).await;
            }
            sent_bytes = sent_bytes.saturating_add(filled as u64);
            on_progress(&tid_str, &final_file_name, sent_bytes, total_bytes);
        }

        // Send FileComplete control envelope.
        let complete_ts = self.state.tick_lamport().await;
        let complete_payload = PacketPayload::FileComplete {
            transfer_id: tid_str.clone(),
        };
        let complete_env = match &target_device_id {
            Some(target) => PacketEnvelope::new_unicast(
                &self.state.config.device_id,
                target,
                complete_ts,
                complete_payload,
            ),
            None => PacketEnvelope::new_broadcast(
                &self.state.config.device_id,
                complete_ts,
                complete_payload,
            ),
        };
        let complete_bytes = serde_json::to_vec(&complete_env)?;
        {
            let mut router = self.state.router.lock().await;
            router.seen_msg_ids.insert(complete_env.msg_id);
        }
        for tx in &targets {
            let _ = tx.send(OutboundFrame::Control(complete_bytes.clone())).await;
        }

        Ok(tid_str)
    }

    pub async fn cancel_transfer(
        &self,
        transfer_id: String,
        reason: String,
    ) -> Result<(), CoreError> {
        {
            let mut mgr = self.state.transfers.lock().await;
            let _ = mgr.handle_cancel(&transfer_id).await;
        }
        {
            let mut cancelled = self.state.cancelled_outgoing.lock().await;
            cancelled.insert(transfer_id.clone());
        }
        self.send_payload(
            None,
            PacketPayload::FileCancel {
                transfer_id,
                reason,
            },
        )
        .await
    }

    pub async fn post_notification(
        &self,
        notif_key: String,
        app_package: String,
        app_name: String,
        title: String,
        body: String,
        ongoing: bool,
        dismissible: bool,
    ) -> Result<(), CoreError> {
        let ts = self.state.tick_lamport().await;
        let env = PacketEnvelope::new_broadcast(
            &self.state.config.device_id,
            ts,
            PacketPayload::NotificationPost {
                notif_key,
                app_package,
                app_name,
                title,
                body,
                posted_at_ms: current_unix_ms(),
                ongoing,
                dismissible,
                can_reply: false,
            },
        );
        self.state.send_originated_envelope(env).await
    }

    pub async fn dismiss_notification(&self, notif_key: String) -> Result<(), CoreError> {
        let ts = self.state.tick_lamport().await;
        let env = PacketEnvelope::new_broadcast(
            &self.state.config.device_id,
            ts,
            PacketPayload::NotificationDismiss { notif_key },
        );
        self.state.send_originated_envelope(env).await
    }

    pub async fn force_disconnect_all(&self) {
        let senders: Vec<mpsc::Sender<OutboundFrame>> = {
            let router = self.state.router.lock().await;
            router.direct_peers.values().map(|p| p.tx.clone()).collect()
        };
        for tx in senders {
            let _ = tx
                .send(OutboundFrame::Close(1000, "forced_reconnect".into()))
                .await;
        }
        self.state.peer_change_notify.notify_waiters();
    }

    pub async fn shutdown(&self) {
        let _ = self.state.shutdown_tx.send(true);
        self.state.peer_change_notify.notify_waiters();
        let senders: Vec<mpsc::Sender<OutboundFrame>> = {
            let mut router = self.state.router.lock().await;
            let txs = router.direct_peers.values().map(|p| p.tx.clone()).collect();
            router.direct_peers.clear();
            txs
        };
        for tx in senders {
            let _ = tx
                .send(OutboundFrame::Close(1000, "shutdown".into()))
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::VideoCodec;

    fn test_config(
        device_id: &str,
        pairing_key: &str,
        listen: bool,
        peer_urls: Vec<String>,
        download_dir: PathBuf,
    ) -> MeshNodeConfig {
        MeshNodeConfig {
            device_id: device_id.to_string(),
            device_name: format!("Name-{device_id}"),
            platform: PlatformKind::Linux,
            app_version: "2.0.0".to_string(),
            pairing_key: pairing_key.to_string(),
            listen_addr: if listen {
                Some("127.0.0.1:0".parse().unwrap())
            } else {
                None
            },
            peer_urls,
            download_dir,
            heartbeat_interval: Duration::from_secs(15),
            clipboard_mode: "test_mode".to_string(),
            max_clipboard_bytes: DEFAULT_MAX_CLIPBOARD_BYTES,
        }
    }

    async fn wait_for_event<F>(
        rx: &mut broadcast::Receiver<MeshEvent>,
        timeout_dur: Duration,
        mut pred: F,
    ) -> MeshEvent
    where
        F: FnMut(&MeshEvent) -> bool,
    {
        tokio::time::timeout(timeout_dur, async {
            loop {
                match rx.recv().await {
                    Ok(ev) if pred(&ev) => return ev,
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(e) => panic!("event channel closed: {e}"),
                }
            }
        })
        .await
        .expect("timed out waiting for expected MeshEvent")
    }

    #[tokio::test]
    async fn three_node_hub_mesh_presence_clipboard_file_and_notifications() {
        let dir_hub = tempfile::tempdir().unwrap();
        let dir_a = tempfile::tempdir().unwrap();
        let dir_c = tempfile::tempdir().unwrap();
        let src_dir = tempfile::tempdir().unwrap();

        let psk = "bifrost-test-psk-2026";
        let (hub, mut hub_rx) = MeshNode::start(test_config(
            "dev-hub",
            psk,
            true,
            vec![],
            dir_hub.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let hub_url = format!("ws://{}{}", hub.local_listen_addr().unwrap(), WS_PATH);

        let (node_a, mut a_rx) = MeshNode::start(test_config(
            "dev-a",
            psk,
            false,
            vec![hub_url.clone()],
            dir_a.path().to_path_buf(),
        ))
        .await
        .unwrap();

        wait_for_event(&mut hub_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-a" && p.transport_kind == TransportKind::Lan)
        })
        .await;
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-hub" && p.transport_kind == TransportKind::Lan)
        })
        .await;

        // Join Node C; verify presence replay lets C discover A and A discover C.
        let (node_c, mut c_rx) = MeshNode::start(test_config(
            "dev-c",
            psk,
            false,
            vec![hub_url],
            dir_c.path().to_path_buf(),
        ))
        .await
        .unwrap();

        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-a")
        })
        .await;
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-c")
        })
        .await;

        assert_eq!(node_a.connected_peers().await.len(), 2);
        assert_eq!(node_c.connected_peers().await.len(), 2);

        // Clipboard broadcast A -> Hub -> C
        let published = node_a
            .publish_local_clipboard(ClipboardMime::PlainText, b"hello across hub".to_vec())
            .await
            .unwrap();
        assert!(published);

        let ev_hub = wait_for_event(&mut hub_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ClipboardReceived(_))
        })
        .await;
        let ev_c = wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ClipboardReceived(_))
        })
        .await;
        match ev_hub {
            MeshEvent::ClipboardReceived(clip) => assert_eq!(clip.bytes, b"hello across hub"),
            _ => unreachable!(),
        }
        match ev_c {
            MeshEvent::ClipboardReceived(clip) => assert_eq!(clip.bytes, b"hello across hub"),
            _ => unreachable!(),
        }

        // Unicast file transfer A -> Hub (O(1) relay) -> C
        let big_file = src_dir.path().join("relayed.bin");
        let file_bytes: Vec<u8> = (0..(DEFAULT_CHUNK_SIZE as usize * 3 + 777))
            .map(|i| (i % 199) as u8)
            .collect();
        tokio::fs::write(&big_file, &file_bytes).await.unwrap();

        let tid = node_a
            .send_file(big_file, Some("dev-c".into()))
            .await
            .unwrap();

        let received = wait_for_event(&mut c_rx, Duration::from_secs(10), |e| {
            matches!(e, MeshEvent::FileReceived(f) if f.transfer_id == tid)
        })
        .await;
        match received {
            MeshEvent::FileReceived(done) => {
                assert_eq!(done.origin_id, "dev-a");
                assert_eq!(done.total_bytes, file_bytes.len() as u64);
                assert_eq!(tokio::fs::read(&done.final_path).await.unwrap(), file_bytes);
            }
            _ => unreachable!(),
        }

        // Verify A receives unicast FileAck relayed back from C through Hub
        let ack = wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::FileAckReceived { transfer_id, .. } if transfer_id == &tid)
        })
        .await;
        match ack {
            MeshEvent::FileAckReceived {
                from_device_id,
                verified,
                error,
                ..
            } => {
                assert_eq!(from_device_id, "dev-c");
                assert!(verified);
                assert!(error.is_none());
            }
            _ => unreachable!(),
        }

        // Notification post & dismiss across hub
        node_c
            .post_notification(
                "notif-1".into(),
                "com.example".into(),
                "Example".into(),
                "Title".into(),
                "Body".into(),
                false,
                true,
            )
            .await
            .unwrap();
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::NotificationPosted { notif_key, from_device_id, .. } if notif_key == "notif-1" && from_device_id == "dev-c")
        })
        .await;

        node_a.dismiss_notification("notif-1".into()).await.unwrap();
        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::NotificationDismissed { notif_key } if notif_key == "notif-1")
        })
        .await;

        // v2 features: ScreenControl + ScreenFrame relay (C -> Hub -> A) + Ring + OpenUrl
        let sid = Uuid::new_v4();
        node_a
            .send_payload(
                Some("dev-c".into()),
                PacketPayload::ScreenControl {
                    session_id: sid.to_string(),
                    action: "start".into(),
                    max_width: 1080,
                    fps: 20,
                    quality: 70,
                    active: true,
                    error: None,
                },
            )
            .await
            .unwrap();
        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ScreenControlReceived { session_id, action, .. } if session_id == &sid.to_string() && action == "start")
        })
        .await;

        let screen_frame = VideoStreamFrame {
            session_id: sid,
            frame_seq: 1,
            timestamp_ms: 1765613214000,
            width: 1080,
            height: 2400,
            codec: VideoCodec::Jpeg,
            flags: 0x01,
            data: Bytes::from_static(&[0xFF, 0xD8, 0xFF, 0xD9]),
        };
        node_c
            .send_screen_frame(Some("dev-a".into()), screen_frame.clone())
            .await
            .unwrap();
        let ev_frame = wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ScreenFrameReceived { .. })
        })
        .await;
        match ev_frame {
            MeshEvent::ScreenFrameReceived { frame, .. } => assert_eq!(frame, screen_frame),
            _ => unreachable!(),
        }

        node_a
            .send_payload(
                Some("dev-c".into()),
                PacketPayload::RingDevice {
                    enable: true,
                    reason: "Find My Device".into(),
                },
            )
            .await
            .unwrap();
        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::RingRequested { enable: true, .. })
        })
        .await;

        node_a
            .send_payload(
                Some("dev-c".into()),
                PacketPayload::OpenUrl {
                    url: "https://example.com".into(),
                },
            )
            .await
            .unwrap();
        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::OpenUrlRequested { url, .. } if url == "https://example.com")
        })
        .await;

        // Battery update propagates through hub
        node_c
            .update_local_battery(Some(72), Some(true), true)
            .await
            .unwrap();
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(
                e,
                MeshEvent::PeerPresenceUpdated(p)
                    if p.device_id == "dev-c"
                        && p.battery_percent == Some(72)
                        && p.is_charging == Some(true)
            )
        })
        .await;

        // Pause sync suppresses clipboard broadcast on C
        node_c.set_sync_paused(true).await.unwrap();
        assert!(node_c.is_sync_paused().await);
        assert!(!node_c
            .publish_local_clipboard(ClipboardMime::PlainText, b"paused".to_vec())
            .await
            .unwrap());

        // Shutting down C propagates PeerDisconnected through Hub to A
        node_c.shutdown().await;
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerDisconnected { device_id, .. } if device_id == "dev-c")
        })
        .await;
        assert_eq!(node_a.connected_peers().await.len(), 1);

        node_a.shutdown().await;
        hub.shutdown().await;
    }

    #[tokio::test]
    async fn offline_outbound_queue_and_state_sync_reconciliation_on_reconnect() {
        let dir_s = tempfile::tempdir().unwrap();
        let dir_c = tempfile::tempdir().unwrap();
        let psk = "resync-test-psk";

        let (server, mut s_rx) = MeshNode::start(test_config(
            "dev-server",
            psk,
            true,
            vec![],
            dir_s.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let url = format!("ws://{}{}", server.local_listen_addr().unwrap(), WS_PATH);

        // Publish clipboard on server BEFORE client connects (tests StateSyncRequest reconciliation!)
        assert!(server
            .publish_local_clipboard(ClipboardMime::PlainText, b"server-before-connect".to_vec())
            .await
            .unwrap());

        let (client, mut c_rx) = MeshNode::start(test_config(
            "dev-client",
            psk,
            false,
            vec![url],
            dir_c.path().to_path_buf(),
        ))
        .await
        .unwrap();

        // Client receives server's cached clipboard automatically via StateSyncRequest!
        let ev = wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ClipboardReceived(_))
        })
        .await;
        match ev {
            MeshEvent::ClipboardReceived(c) => assert_eq!(c.bytes, b"server-before-connect"),
            _ => unreachable!(),
        }

        // Now force disconnect all peers and immediately publish an OpenUrl while disconnected
        // to test fast reconnect + offline outbound queue replay!
        client.force_disconnect_all().await;
        wait_for_event(&mut c_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerDisconnected { device_id, .. } if device_id == "dev-server")
        })
        .await;

        client
            .send_payload(
                None,
                PacketPayload::OpenUrl {
                    url: "https://bifrost.local/reconnected".into(),
                },
            )
            .await
            .unwrap();

        // Client fast-reconnects (~250ms) and flushes the queued OpenUrl to server!
        wait_for_event(&mut s_rx, Duration::from_secs(5), |e| {
            matches!(
                e,
                MeshEvent::OpenUrlRequested { url, .. }
                    if url == "https://bifrost.local/reconnected"
            )
        })
        .await;

        client.shutdown().await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn post_handshake_text_frame_closes_with_4002() {
        let dir_s = tempfile::tempdir().unwrap();
        let psk_str = "close-code-test-psk";
        let (server, _s_rx) = MeshNode::start(test_config(
            "dev-server",
            psk_str,
            true,
            vec![],
            dir_s.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let url = format!("ws://{}{}", server.local_listen_addr().unwrap(), WS_PATH);

        let (mut ws, _) = connect_async_with_config(&url, Some(ws_config()), true)
            .await
            .unwrap();
        let (_peer_id, _cipher) =
            run_client_handshake(&mut ws, "dev-raw-client", &derive_psk(psk_str))
                .await
                .unwrap();

        // Send illegal post-handshake Text frame
        ws.send(Message::Text("illegal".into())).await.unwrap();

        let close_code = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Close(Some(frame)) = msg {
                    return Some(frame.code);
                }
            }
            None
        })
        .await
        .unwrap();

        assert_eq!(
            close_code,
            Some(CloseCode::Library(CLOSE_CODE_PROTOCOL_VIOLATION))
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn wrong_psk_is_rejected() {
        let dir_s = tempfile::tempdir().unwrap();
        let dir_c = tempfile::tempdir().unwrap();

        let (server, mut s_rx) = MeshNode::start(test_config(
            "dev-server",
            "correct-psk",
            true,
            vec![],
            dir_s.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let url = format!("ws://{}{}", server.local_listen_addr().unwrap(), WS_PATH);

        let (client, _c_rx) = MeshNode::start(test_config(
            "dev-client",
            "wrong-psk",
            false,
            vec![url],
            dir_c.path().to_path_buf(),
        ))
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(server.connected_peers().await.is_empty());
        assert!(client.connected_peers().await.is_empty());
        assert!(s_rx.try_recv().is_err());

        client.shutdown().await;
        server.shutdown().await;
    }

    #[tokio::test]
    async fn simultaneous_mutual_dial_tie_breaks_cleanly() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let psk = "mutual-dial-psk";

        let (node_a, mut a_rx) = MeshNode::start(test_config(
            "dev-a",
            psk,
            true,
            vec![],
            dir_a.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let url_a = format!("ws://{}{}", node_a.local_listen_addr().unwrap(), WS_PATH);

        let (node_b, mut b_rx) = MeshNode::start(test_config(
            "dev-b",
            psk,
            true,
            vec![url_a.clone()],
            dir_b.path().to_path_buf(),
        ))
        .await
        .unwrap();
        let url_b = format!("ws://{}{}", node_b.local_listen_addr().unwrap(), WS_PATH);

        // Wait until B -> A is up
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-b")
        })
        .await;
        wait_for_event(&mut b_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-a")
        })
        .await;

        // Now force A to also dial B simultaneously (creating a duplicate link in the preferred direction A -> B)
        spawn_dialer_task(Arc::clone(&node_a.state), url_b, Duration::ZERO);
        tokio::time::sleep(Duration::from_millis(400)).await;

        // Both nodes must STILL be connected cleanly via the single surviving link
        assert_eq!(node_a.connected_peers().await.len(), 1);
        assert_eq!(node_b.connected_peers().await.len(), 1);

        // Verify traffic flows over the surviving link after tie-breaking
        assert!(node_a
            .publish_local_clipboard(ClipboardMime::PlainText, b"after-tie-break".to_vec())
            .await
            .unwrap());
        let ev = wait_for_event(&mut b_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::ClipboardReceived(_))
        })
        .await;
        match ev {
            MeshEvent::ClipboardReceived(c) => assert_eq!(c.bytes, b"after-tie-break"),
            _ => unreachable!(),
        }

        node_a.shutdown().await;
        node_b.shutdown().await;
    }
}
