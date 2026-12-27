use crate::config::DesktopConfig;
use crate::platform::WifiDirectStatus;
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::PeerInfo;
use bifrost_core::protocol::{PacketPayload, VideoCodec};
use bytes::Bytes;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

pub const MAX_CLIPBOARD_HISTORY: usize = 50;
pub const MAX_TRANSFER_HISTORY: usize = 50;
pub const MAX_NOTIFICATIONS: usize = 100;

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct ClipboardHistoryItem {
    pub id: u64,
    pub mime: ClipboardMime,
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub text_preview: Option<String>,
    pub from_device: String,
    pub captured_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferState {
    InProgress,
    Completed,
    Cancelled(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct TransferRecord {
    pub transfer_id: String,
    pub file_name: String,
    pub direction: TransferDirection,
    pub peer_name: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    pub started_at: Instant,
    pub last_speed_sample_at: Instant,
    pub last_speed_sample_bytes: u64,
    pub state: TransferState,
    pub final_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct MirroredNotification {
    pub notif_key: String,
    pub from_device_id: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub dismissible: bool,
    pub can_reply: bool,
    pub received_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct ActiveCallState {
    pub from_device_id: String,
    pub call_id: String,
    pub state: String,
    pub caller_name: String,
    pub caller_number: String,
}

#[derive(Debug, Clone)]
pub struct RemoteMediaState {
    pub from_device_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub volume_percent: Option<u8>,
}

/// Zero-copy compressed video frame (JPEG/PNG) forwarded directly to the OS WebView's
/// hardware-accelerated `createImageBitmap` pipeline without CPU RGBA decoding.
#[derive(Debug, Clone)]
pub struct EncodedVideoFrame {
    pub width: u16,
    pub height: u16,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct ScreenSessionState {
    pub peer_device_id: String,
    pub session_id: String,
    pub active: bool,
    pub max_width: u16,
    pub fps: u8,
    pub quality: u8,
    pub frame_counter: u64,
    pub last_frame: Option<EncodedVideoFrame>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CameraSessionState {
    pub peer_device_id: String,
    pub session_id: String,
    pub active: bool,
    pub facing: String,
    pub quality: u8,
    pub frame_counter: u64,
    pub last_frame: Option<EncodedVideoFrame>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct StateUpdatedPayload {
    revision: u64,
}

#[derive(Debug, Clone, Serialize)]
struct StreamFramePayload<'a> {
    kind: &'a str,
    session_id: &'a str,
    frame_seq: u64,
    width: u16,
    height: u16,
    codec: &'a str,
}

pub struct AppSharedState {
    pub config: DesktopConfig,
    pub listen_addr: Option<String>,
    pub sync_paused: bool,
    pub peers: Vec<PeerInfo>,

    pub clipboard_next_id: u64,
    pub clipboard_history: VecDeque<ClipboardHistoryItem>,
    pub last_clipboard_sha256: Option<String>,
    pub last_clipboard_mime: Option<String>,
    pub last_clipboard_text: Option<String>,
    pub clipboard_count: u64,

    pub active_transfers: HashMap<String, TransferRecord>,
    pub transfer_history: VecDeque<TransferRecord>,
    pub received_files: Vec<String>,
    pub received_acks: Vec<String>,

    pub notifications: VecDeque<MirroredNotification>,
    pub active_call: Option<ActiveCallState>,
    pub remote_media: Option<RemoteMediaState>,

    pub screen_session: Option<ScreenSessionState>,
    pub camera_session: Option<CameraSessionState>,

    pub ring_active: bool,
    pub last_opened_url: Option<String>,
    pub status_banner: Option<String>,
    pub wifi_direct: WifiDirectStatus,

    pub revision: u64,
    pub last_progress_repaint: Option<Instant>,
    pub window_open: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
    pub frontend_ready_count: Arc<AtomicU64>,
    pub app_handle: Option<AppHandle>,
}

impl AppSharedState {
    pub fn new(config: DesktopConfig) -> Self {
        Self {
            config,
            listen_addr: None,
            sync_paused: false,
            peers: Vec::new(),
            clipboard_next_id: 1,
            clipboard_history: VecDeque::new(),
            last_clipboard_sha256: None,
            last_clipboard_mime: None,
            last_clipboard_text: None,
            clipboard_count: 0,
            active_transfers: HashMap::new(),
            transfer_history: VecDeque::new(),
            received_files: Vec::new(),
            received_acks: Vec::new(),
            notifications: VecDeque::new(),
            active_call: None,
            remote_media: None,
            screen_session: None,
            camera_session: None,
            ring_active: false,
            last_opened_url: None,
            status_banner: None,
            wifi_direct: WifiDirectStatus::default(),
            revision: 0,
            last_progress_repaint: None,
            window_open: Arc::new(AtomicBool::new(false)),
            quit_requested: Arc::new(AtomicBool::new(false)),
            frontend_ready_count: Arc::new(AtomicU64::new(0)),
            app_handle: None,
        }
    }

    pub fn is_window_open(&self) -> bool {
        self.window_open.load(Ordering::Acquire)
    }

    pub fn set_window_open(&self, open: bool) {
        self.window_open.store(open, Ordering::Release);
    }

    pub fn set_app_handle(&mut self, handle: AppHandle) {
        self.app_handle = Some(handle);
    }

    /// Notifies the React frontend ONLY when the WebView window is currently open.
    /// Does zero IPC serialization when minimized to tray (WebView destroyed).
    pub fn notify_state_changed(&mut self) {
        self.revision = self.revision.saturating_add(1);
        if self.is_window_open() {
            if let Some(handle) = &self.app_handle {
                let _ = handle.emit(
                    "bifrost://state-updated",
                    StateUpdatedPayload {
                        revision: self.revision,
                    },
                );
            }
        }
    }

    /// Emits a tiny metadata ping for a new video frame ONLY when the WebView window is open.
    pub fn notify_stream_frame(
        &self,
        kind: &str,
        session_id: &str,
        frame_seq: u64,
        width: u16,
        height: u16,
        codec: VideoCodec,
    ) {
        if !self.is_window_open() {
            return;
        }
        let codec_str = match codec {
            VideoCodec::Jpeg => "jpeg",
            VideoCodec::Png => "png",
            VideoCodec::H264AnnexB => return,
        };
        if let Some(handle) = &self.app_handle {
            let _ = handle.emit(
                "bifrost://stream-frame",
                StreamFramePayload {
                    kind,
                    session_id,
                    frame_seq,
                    width,
                    height,
                    codec: codec_str,
                },
            );
        }
    }

    pub fn push_clipboard_entry(
        &mut self,
        mime: ClipboardMime,
        sha256: String,
        bytes: Vec<u8>,
        from_device: String,
    ) {
        let text_preview = if mime == ClipboardMime::PlainText {
            Some(String::from_utf8_lossy(&bytes).to_string())
        } else {
            None
        };

        self.last_clipboard_sha256 = Some(sha256.clone());
        self.last_clipboard_mime = Some(mime.as_str().to_string());
        self.last_clipboard_text = text_preview.clone();
        self.clipboard_count = self.clipboard_count.saturating_add(1);

        if let Some(front) = self.clipboard_history.front() {
            if front.sha256 == sha256 {
                self.notify_state_changed();
                return;
            }
        }

        let id = self.clipboard_next_id;
        self.clipboard_next_id = self.clipboard_next_id.saturating_add(1);

        self.clipboard_history.push_front(ClipboardHistoryItem {
            id,
            mime,
            sha256,
            bytes,
            text_preview,
            from_device,
            captured_at_ms: now_epoch_ms(),
        });
        while self.clipboard_history.len() > MAX_CLIPBOARD_HISTORY {
            self.clipboard_history.pop_back();
        }
        self.notify_state_changed();
    }

    pub fn upsert_incoming_progress(
        &mut self,
        transfer_id: String,
        file_name: String,
        received_bytes: u64,
        total_bytes: u64,
    ) {
        self.upsert_transfer_progress(
            transfer_id,
            file_name,
            TransferDirection::Incoming,
            "Peer".to_string(),
            received_bytes,
            total_bytes,
            None,
        );
    }

    pub fn upsert_outgoing_progress(
        &mut self,
        transfer_id: String,
        file_name: String,
        peer_name: String,
        sent_bytes: u64,
        total_bytes: u64,
        final_path: Option<PathBuf>,
    ) {
        self.upsert_transfer_progress(
            transfer_id,
            file_name,
            TransferDirection::Outgoing,
            peer_name,
            sent_bytes,
            total_bytes,
            final_path,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_transfer_progress(
        &mut self,
        transfer_id: String,
        file_name: String,
        direction: TransferDirection,
        peer_name: String,
        transferred_bytes: u64,
        total_bytes: u64,
        final_path: Option<PathBuf>,
    ) {
        let now = Instant::now();
        let is_new = !self.active_transfers.contains_key(&transfer_id);
        let entry = self
            .active_transfers
            .entry(transfer_id.clone())
            .or_insert_with(|| TransferRecord {
                transfer_id,
                file_name: file_name.clone(),
                direction,
                peer_name: peer_name.clone(),
                transferred_bytes: 0,
                total_bytes,
                speed_mbps: 0.0,
                started_at: now,
                last_speed_sample_at: now,
                last_speed_sample_bytes: 0,
                state: TransferState::InProgress,
                final_path: final_path.clone(),
            });

        entry.file_name = file_name;
        entry.transferred_bytes = transferred_bytes;
        entry.total_bytes = total_bytes;
        if final_path.is_some() {
            entry.final_path = final_path;
        }

        let sample_dt = now.duration_since(entry.last_speed_sample_at).as_secs_f64();
        if sample_dt >= 0.15 {
            let delta_bytes = transferred_bytes.saturating_sub(entry.last_speed_sample_bytes);
            let instant_mbps = (delta_bytes as f64) / (1024.0 * 1024.0) / sample_dt;
            entry.speed_mbps = if entry.speed_mbps <= 0.001 {
                instant_mbps
            } else {
                entry.speed_mbps * 0.45 + instant_mbps * 0.55
            };
            entry.last_speed_sample_at = now;
            entry.last_speed_sample_bytes = transferred_bytes;
        } else if entry.speed_mbps <= 0.001 && transferred_bytes > 0 {
            let elapsed = now.duration_since(entry.started_at).as_secs_f64().max(0.02);
            entry.speed_mbps = (transferred_bytes as f64) / (1024.0 * 1024.0) / elapsed;
        }

        let is_boundary = is_new || transferred_bytes == 0 || transferred_bytes >= total_bytes;
        let should_notify = is_boundary
            || self
                .last_progress_repaint
                .map(|prev| now.duration_since(prev) >= std::time::Duration::from_millis(80))
                .unwrap_or(true);
        if should_notify {
            self.last_progress_repaint = Some(now);
            self.notify_state_changed();
        }
    }

    pub fn complete_transfer(
        &mut self,
        transfer_id: &str,
        file_name: String,
        direction: TransferDirection,
        peer_name: String,
        total_bytes: u64,
        final_path: Option<PathBuf>,
        state: TransferState,
    ) {
        let now = Instant::now();
        let mut rec = self
            .active_transfers
            .remove(transfer_id)
            .unwrap_or_else(|| TransferRecord {
                transfer_id: transfer_id.to_string(),
                file_name,
                direction,
                peer_name: peer_name.clone(),
                transferred_bytes: total_bytes,
                total_bytes,
                speed_mbps: 0.0,
                started_at: now,
                last_speed_sample_at: now,
                last_speed_sample_bytes: total_bytes,
                state: state.clone(),
                final_path: final_path.clone(),
            });
        rec.peer_name = peer_name;
        rec.transferred_bytes = total_bytes;
        rec.total_bytes = total_bytes;
        rec.final_path = final_path;
        rec.state = state;
        let elapsed = rec.started_at.elapsed().as_secs_f64().max(0.01);
        rec.speed_mbps = (total_bytes as f64) / (1024.0 * 1024.0) / elapsed;

        self.transfer_history.push_front(rec);
        while self.transfer_history.len() > MAX_TRANSFER_HISTORY {
            self.transfer_history.pop_back();
        }
        self.notify_state_changed();
    }

    pub fn push_notification(&mut self, notif: MirroredNotification) {
        self.notifications
            .retain(|existing| existing.notif_key != notif.notif_key);
        self.notifications.push_front(notif);
        while self.notifications.len() > MAX_NOTIFICATIONS {
            self.notifications.pop_back();
        }
        self.notify_state_changed();
    }

    pub fn remove_notification(&mut self, notif_key: &str) {
        self.notifications.retain(|n| n.notif_key != notif_key);
        self.notify_state_changed();
    }
}

pub type SharedState = Arc<Mutex<AppSharedState>>;

#[derive(Debug)]
pub enum UiAction {
    TogglePause,
    StopLocalRing,
    CopyLocalText(String),
    CopyClipboardEntry {
        mime: ClipboardMime,
        bytes: Vec<u8>,
    },
    ClearClipboardHistory,
    SendFile {
        path: PathBuf,
        target_device_id: Option<String>,
    },
    CancelTransfer {
        transfer_id: String,
    },
    OpenDownloads,
    StartScreenMirror {
        target_device_id: String,
        max_width: u16,
        fps: u8,
        quality: u8,
    },
    StopScreenMirror {
        target_device_id: String,
        session_id: String,
    },
    ConfigureScreenMirror {
        target_device_id: String,
        session_id: String,
        max_width: u16,
        fps: u8,
        quality: u8,
    },
    SendInputEvent {
        target_device_id: String,
        payload: PacketPayload,
    },
    StartCamera {
        target_device_id: String,
        facing: String,
        quality: u8,
    },
    StopCamera {
        target_device_id: String,
        session_id: String,
    },
    SwitchCamera {
        target_device_id: String,
        session_id: String,
        facing: String,
    },
    CapturePhoto {
        target_device_id: String,
        session_id: String,
    },
    RingPeer {
        target_device_id: String,
        enable: bool,
        reason: String,
    },
    OpenUrlOnPeer {
        target_device_id: String,
        url: String,
    },
    DismissNotification {
        notif_key: String,
    },
    ClearAllNotifications,
    ReplyNotification {
        target_device_id: String,
        notif_key: String,
        reply_text: String,
    },
    SendCallAction {
        target_device_id: String,
        call_id: String,
        state: String,
        caller_name: String,
        caller_number: String,
    },
    SendMediaCommand {
        target_device_id: Option<String>,
        command: String,
        volume_percent: Option<u8>,
    },
    SaveSettings(DesktopConfig),
    SetWifiDirectEnabled {
        enabled: bool,
        reply: Option<tokio::sync::oneshot::Sender<WifiDirectStatus>>,
    },
    RefreshWifiDirect,
    Quit,
}
