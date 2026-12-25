use crate::config::DesktopConfig;
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::PeerInfo;
use bifrost_core::protocol::PacketPayload;
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MAX_CLIPBOARD_HISTORY: usize = 50;
pub const MAX_TRANSFER_HISTORY: usize = 50;
pub const MAX_NOTIFICATIONS: usize = 100;

#[derive(Debug, Clone)]
pub struct ClipboardHistoryItem {
    pub id: u64,
    pub mime: ClipboardMime,
    pub sha256: String,
    pub bytes: Vec<u8>,
    pub text_preview: Option<String>,
    pub from_device: String,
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

#[derive(Debug, Clone)]
pub struct DecodedVideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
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
    pub last_frame: Option<DecodedVideoFrame>,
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
    pub last_frame: Option<DecodedVideoFrame>,
    pub error: Option<String>,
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

    pub gui_visible: bool,
    pub gui_hwnd: isize,
    pub gui_pending_visibility: Option<bool>,
    pub gui_quit_requested: bool,
    pub last_progress_repaint: Option<Instant>,
    pub egui_ctx: Option<egui::Context>,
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
            gui_visible: false,
            gui_hwnd: 0,
            gui_pending_visibility: None,
            gui_quit_requested: false,
            last_progress_repaint: None,
            egui_ctx: None,
        }
    }

    /// Requests a UI repaint only when the GUI viewport is currently visible.
    pub fn request_repaint(&self) {
        if self.gui_visible {
            if let Some(ctx) = &self.egui_ctx {
                ctx.request_repaint();
            }
        }
    }

    /// Unconditionally wakes the GUI event loop (used for tray toggle / quit lifecycle signals).
    pub fn request_lifecycle_wake(&self) {
        if let Some(ctx) = &self.egui_ctx {
            ctx.request_repaint();
        }
    }

    /// Toggles GUI window visibility cleanly, using native Win32 ShowWindow/InvalidateRect
    /// on Windows because `ctx.request_repaint()` alone does not wake a hidden HWND.
    pub fn toggle_window(&mut self) {
        #[cfg(target_os = "windows")]
        let currently_visible = if self.gui_hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(
                    self.gui_hwnd as windows_sys::Win32::Foundation::HWND,
                ) != 0
            }
        } else {
            self.gui_visible
        };
        #[cfg(not(target_os = "windows"))]
        let currently_visible = self.gui_visible;

        let next_visible = !currently_visible;
        self.gui_visible = next_visible;
        self.gui_pending_visibility = Some(next_visible);
        tracing::info!(
            gui_hwnd = self.gui_hwnd,
            currently_visible,
            next_visible,
            "Toggling Bifrost Desktop GUI window"
        );

        #[cfg(target_os = "windows")]
        if self.gui_hwnd != 0 {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
            };
            let hwnd = self.gui_hwnd as HWND;
            unsafe {
                if next_visible {
                    ShowWindow(hwnd, SW_SHOW);
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
        }

        if let Some(ctx) = &self.egui_ctx {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(next_visible));
            if next_visible {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            ctx.request_repaint();
        }
    }

    /// Signals the GUI to exit cleanly, posting `WM_CLOSE` on Windows so even a hidden window wakes.
    pub fn request_quit(&mut self) {
        self.gui_quit_requested = true;
        self.gui_visible = false;
        #[cfg(target_os = "windows")]
        if self.gui_hwnd != 0 {
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
            unsafe {
                PostMessageW(self.gui_hwnd as HWND, WM_CLOSE, 0, 0);
            }
        }
        self.request_lifecycle_wake();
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

        // Avoid pushing consecutive exact duplicates into history list.
        if let Some(front) = self.clipboard_history.front() {
            if front.sha256 == sha256 {
                self.request_repaint();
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
        });
        while self.clipboard_history.len() > MAX_CLIPBOARD_HISTORY {
            self.clipboard_history.pop_back();
        }
        self.request_repaint();
    }

    pub fn upsert_incoming_progress(
        &mut self,
        transfer_id: String,
        file_name: String,
        received_bytes: u64,
        total_bytes: u64,
    ) {
        let entry = self
            .active_transfers
            .entry(transfer_id.clone())
            .or_insert_with(|| TransferRecord {
                transfer_id,
                file_name: file_name.clone(),
                direction: TransferDirection::Incoming,
                peer_name: "Peer".to_string(),
                transferred_bytes: 0,
                total_bytes,
                speed_mbps: 0.0,
                started_at: Instant::now(),
                state: TransferState::InProgress,
                final_path: None,
            });
        entry.transferred_bytes = received_bytes;
        entry.total_bytes = total_bytes;
        let elapsed = entry.started_at.elapsed().as_secs_f64().max(0.05);
        entry.speed_mbps = (received_bytes as f64) / (1024.0 * 1024.0) / elapsed;
        let now = Instant::now();
        let should_repaint = self
            .last_progress_repaint
            .map(|prev| now.duration_since(prev) >= std::time::Duration::from_millis(80))
            .unwrap_or(true);
        if should_repaint {
            self.last_progress_repaint = Some(now);
            self.request_repaint();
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
                started_at: Instant::now(),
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
        self.request_repaint();
    }

    pub fn push_notification(&mut self, notif: MirroredNotification) {
        self.notifications
            .retain(|existing| existing.notif_key != notif.notif_key);
        self.notifications.push_front(notif);
        while self.notifications.len() > MAX_NOTIFICATIONS {
            self.notifications.pop_back();
        }
        self.request_repaint();
    }

    pub fn remove_notification(&mut self, notif_key: &str) {
        self.notifications.retain(|n| n.notif_key != notif_key);
        self.request_repaint();
    }
}

pub type SharedState = Arc<Mutex<AppSharedState>>;

#[derive(Debug, Clone)]
pub enum UiAction {
    TogglePause,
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
    Quit,
}
