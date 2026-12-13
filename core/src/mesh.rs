use crate::clipboard::{ClipboardMime, ClipboardPayload, ClipboardTracker};
use crate::crypto::{
    compute_auth_tag, compute_transcript_hash, decode_hex_32, derive_psk, derive_session_keys,
    generate_ephemeral_keypair, generate_nonce, sha256_bytes, verify_auth_tag,
    x25519_diffie_hellman, FrameCipher, FrameOpener, FrameSealer,
};
use crate::error::CoreError;
use crate::protocol::{
    current_unix_ms, FileChunkFrame, HandshakeMessage, PacketEnvelope, PacketPayload, PlatformKind,
    CLOSE_CODE_AUTH_FAILED, CLOSE_CODE_DUPLICATE_PEER, CLOSE_CODE_PROTOCOL_VIOLATION,
    DEFAULT_CHUNK_SIZE, DEFAULT_MAX_HOPS, FILE_CHUNK_HEADER_LEN, FRAME_KIND_CONTROL,
    FRAME_KIND_FILE_CHUNK, MAX_FRAME_BYTES, PROTOCOL_VERSION, WS_PATH,
};
use crate::transfer::{prepare_file_offer, sanitize_filename, CompletedFile, IncomingTransferManager};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, watch, Mutex, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_hdr_async_with_config, connect_async_with_config, WebSocketStream};
use tracing::{debug, info, warn};
use uuid::Uuid;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const SEEN_MSG_CAPACITY: usize = 4096;
const FILE_RELAY_CAPACITY: usize = 1024;
const DEFAULT_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const PEER_OUTBOUND_CHANNEL_CAP: usize = 256;
const EVENT_CHANNEL_CAP: usize = 1024;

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
}

enum OutboundFrame {
    Control(Vec<u8>),
    FileChunk(Vec<u8>),
    WsPong(Vec<u8>),
    Close(u16, String),
}

struct DirectPeer {
    conn_id: u64,
    is_outbound: bool,
    tx: mpsc::Sender<OutboundFrame>,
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

struct RouterState {
    direct_peers: HashMap<String, DirectPeer>,
    known_peers: HashMap<String, PeerInfo>,
    routes: HashMap<String, String>,
    seen_msg_ids: SeenMsgRing,
    file_relay_routes: HashMap<Uuid, FileRelayEntry>,
    file_relay_order: VecDeque<Uuid>,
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
    router: Mutex<RouterState>,
}

impl MeshState {
    fn next_conn_id(&self) -> u64 {
        self.conn_id_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn build_local_presence_payload(&self) -> PacketPayload {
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
        let bytes = serde_json::to_vec(&env)?;
        let targets = {
            let mut router = self.router.lock().await;
            router.seen_msg_ids.insert(env.msg_id);
            router.resolve_targets_for_originated(target_id.as_deref())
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
        tx: mpsc::Sender<OutboundFrame>,
    ) -> Result<(), u16> {
        let (old_tx, existing_presence, replayed_peers) = {
            let mut router = self.router.lock().await;
            let mut replaced_tx = None;

            if let Some(existing) = router.direct_peers.get(&peer_id) {
                if existing.is_outbound != is_outbound {
                    let prefer_outbound = self.prefers_outbound(&peer_id);
                    let new_is_preferred = is_outbound == prefer_outbound;
                    if !new_is_preferred {
                        return Err(CLOSE_CODE_DUPLICATE_PEER);
                    }
                }
                replaced_tx = Some(existing.tx.clone());
            }

            router.direct_peers.insert(
                peer_id.clone(),
                DirectPeer {
                    conn_id,
                    is_outbound,
                    tx: tx.clone(),
                },
            );
            router.routes.insert(peer_id.clone(), peer_id.clone());

            let existing_presence = router.known_peers.get(&peer_id).cloned();
            let replayed_peers: Vec<PeerInfo> = router
                .known_peers
                .values()
                .filter(|p| p.device_id != peer_id && p.device_id != self.config.device_id)
                .cloned()
                .collect();

            (replaced_tx, existing_presence, replayed_peers)
        };

        if let Some(old) = old_tx {
            let _ = old
                .send(OutboundFrame::Close(
                    CLOSE_CODE_DUPLICATE_PEER,
                    "replaced by preferred duplicate link".into(),
                ))
                .await;
        } else {
            let _ = self.event_tx.send(MeshEvent::PeerConnected {
                device_id: peer_id.clone(),
                presence: existing_presence,
            });
        }

        // Send our own PresenceUpdate immediately to the newly connected peer.
        let local_presence = self.build_local_presence_payload().await;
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
                if !router.direct_peers.contains_key(&dest) && router.known_peers.remove(&dest).is_some()
                {
                    orphaned.push(dest);
                }
            }

            // Remove any file relay entries originated on this dropped connection.
            router
                .file_relay_routes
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
            PacketPayload::Pong { .. } => {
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
            } => {
                if device_id == &self.config.device_id {
                    return Ok(());
                }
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
                };
                {
                    let mut router = self.router.lock().await;
                    router.known_peers.insert(device_id.clone(), info.clone());
                    router
                        .routes
                        .insert(device_id.clone(), from_peer_id.to_string());
                }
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
}

fn ws_config() -> WebSocketConfig {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_FRAME_BYTES);
    cfg.max_frame_size = Some(MAX_FRAME_BYTES);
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

    if version != PROTOCOL_VERSION {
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

    if version != PROTOCOL_VERSION {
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

    if let Err(close_code) = state
        .register_peer_connection(peer_id.clone(), conn_id, is_outbound, out_tx.clone())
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
        "authenticated Bifrost peer session"
    );

    let (mut ws_sink, mut ws_stream) = ws.split();
    let (mut sealer, mut opener): (FrameSealer, FrameOpener) = cipher.into_split();

    let writer_handle = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            match frame {
                OutboundFrame::Control(body) => match sealer.seal_frame(FRAME_KIND_CONTROL, &body) {
                    Ok(wire) => {
                        if ws_sink.send(Message::Binary(wire)).await.is_err() {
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
                        break;
                    }
                },
                OutboundFrame::FileChunk(body) => {
                    match sealer.seal_frame(FRAME_KIND_FILE_CHUNK, &body) {
                        Ok(wire) => {
                            if ws_sink.send(Message::Binary(wire)).await.is_err() {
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
                            break;
                        }
                    }
                }
                OutboundFrame::WsPong(payload) => {
                    if ws_sink.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                OutboundFrame::Close(code, reason) => {
                    let close_code = if code == 1000 {
                        CloseCode::Normal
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
                    break;
                }
            }
        }
    });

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
                        let _ = out_tx.send(OutboundFrame::WsPong(payload)).await;
                    }
                    Some(Ok(Message::Pong(_))) => {}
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
                        Ok((stream, _peer_addr)) => {
                            let _ = stream.set_nodelay(true);
                            let st = Arc::clone(&state);
                            tokio::spawn(async move {
                                let callback = |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
                                    let path = req.uri().path();
                                    if path == WS_PATH || path == "/" {
                                        Ok(response)
                                    } else {
                                        let mut err = ErrorResponse::new(Some("Not Found".into()));
                                        *err.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::NOT_FOUND;
                                        Err(err)
                                    }
                                };
                                match accept_hdr_async_with_config(stream, callback, Some(ws_config())).await {
                                    Ok(ws) => {
                                        let _ = run_peer_session(st, ws, false).await;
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

fn spawn_dialer_task(state: Arc<MeshState>, url: String) {
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    tokio::spawn(async move {
        let mut backoff_secs: u64 = 1;
        let mut known_peer_id: Option<String> = None;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            // If we already know the peer behind this URL and have an active connection
            // (e.g., an inbound preferred connection), pause dialing until peer state changes.
            if let Some(ref pid) = known_peer_id {
                let already_connected = {
                    let router = state.router.lock().await;
                    router.direct_peers.contains_key(pid)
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
                    let outcome = run_peer_session(Arc::clone(&state), ws, true).await;
                    if let Some(pid) = outcome.peer_id {
                        known_peer_id = Some(pid);
                    }
                    if outcome.authenticated {
                        backoff_secs = 1;
                    }
                    if outcome.closed_as_duplicate {
                        continue;
                    }
                }
                Err(err) => {
                    debug!(url = %url, error = %err, "outbound peer connect failed");
                }
            }

            if *shutdown_rx.borrow() {
                break;
            }

            let jitter_ms: u64 = {
                let mut rng = rand::thread_rng();
                rng.gen_range(0..=(backoff_secs * 250).max(100))
            };
            let sleep_dur = Duration::from_secs(backoff_secs) + Duration::from_millis(jitter_ms);
            backoff_secs = (backoff_secs.saturating_mul(2)).min(60);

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

fn spawn_heartbeat_task(state: Arc<MeshState>) {
    let interval = if state.config.heartbeat_interval.is_zero() {
        Duration::from_secs(60)
    } else {
        state.config.heartbeat_interval
    };
    let mut shutdown_rx = state.shutdown_tx.subscribe();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ticker.tick().await; // Skip immediate first tick.

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let seq = state.ping_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    let sent_at_ms = current_unix_ms();
                    let lamport = state.lamport_atomic.load(Ordering::Acquire);
                    let peers: Vec<(String, mpsc::Sender<OutboundFrame>)> = {
                        let router = state.router.lock().await;
                        router
                            .direct_peers
                            .iter()
                            .map(|(pid, p)| (pid.clone(), p.tx.clone()))
                            .collect()
                    };
                    for (peer_id, tx) in peers {
                        let ping = PacketEnvelope::new_unicast(
                            &state.config.device_id,
                            &peer_id,
                            lamport,
                            PacketPayload::Ping { seq, sent_at_ms },
                        );
                        if let Ok(bytes) = serde_json::to_vec(&ping) {
                            let _ = tx.send(OutboundFrame::Control(bytes)).await;
                        }
                    }
                }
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

        let peer_urls = config.peer_urls.clone();
        let download_dir = config.download_dir.clone();
        let device_id = config.device_id.clone();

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
            clipboard: Mutex::new(ClipboardTracker::new(device_id)),
            transfers: Mutex::new(IncomingTransferManager::new(
                download_dir,
                DEFAULT_MAX_FILE_BYTES,
            )),
            router: Mutex::new(RouterState::new()),
        });

        if let Some(l) = listener {
            spawn_listener_task(Arc::clone(&state), l);
        }
        for url in peer_urls {
            spawn_dialer_task(Arc::clone(&state), url);
        }
        spawn_heartbeat_task(Arc::clone(&state));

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
        let payload = self.state.build_local_presence_payload().await;
        let ts = self.state.tick_lamport().await;
        let env = PacketEnvelope::new_broadcast(&self.state.config.device_id, ts, payload);
        self.state.send_originated_envelope(env).await
    }

    pub async fn is_sync_paused(&self) -> bool {
        self.state.sync_paused.load(Ordering::Acquire)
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
        let payload = self.state.build_local_presence_payload().await;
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

        let total_chunks = match &offer {
            PacketPayload::FileOffer { total_chunks, .. } => *total_chunks,
            _ => 0,
        };

        let targets = {
            let router = self.state.router.lock().await;
            router.resolve_targets_for_originated(target_device_id.as_deref())
        };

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
        for chunk_index in 0..total_chunks {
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
            app_version: "1.0.0".to_string(),
            pairing_key: pairing_key.to_string(),
            listen_addr: if listen {
                Some("127.0.0.1:0".parse().unwrap())
            } else {
                None
            },
            peer_urls,
            download_dir,
            heartbeat_interval: Duration::from_secs(30),
            clipboard_mode: "test_mode".to_string(),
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
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-a")
        })
        .await;
        wait_for_event(&mut a_rx, Duration::from_secs(5), |e| {
            matches!(e, MeshEvent::PeerPresenceUpdated(p) if p.device_id == "dev-hub")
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

        assert_eq!(close_code, Some(CloseCode::Library(CLOSE_CODE_PROTOCOL_VIOLATION)));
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

        // Bind A first to get port, then B dials A, and then test mutual link stability.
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
        spawn_dialer_task(Arc::clone(&node_a.state), url_b);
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
