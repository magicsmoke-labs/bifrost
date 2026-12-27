use crate::config::{generate_pairing_key, DesktopConfig, APP_VERSION};
use crate::platform::{pick_file_dialog, validate_web_url, WifiDirectStatus};
use crate::state::{
    ActiveCallState, AppSharedState, CameraSessionState, ClipboardHistoryItem,
    MirroredNotification, RemoteMediaState, ScreenSessionState, SharedState, TransferDirection,
    TransferRecord, TransferState, UiAction,
};
use anyhow::Result;
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::PeerInfo;
use bifrost_core::protocol::{
    enumerate_local_pairing_urls, PacketPayload, PlatformKind, QrPairingPayload, TransportKind,
    WifiDirectCredentials, DEFAULT_PORT, PROTOCOL_VERSION,
};
use qrcode::{Color as QrColor, QrCode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{
    AppHandle, DragDropEvent, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder,
    WindowEvent,
};
use tokio::sync::mpsc;
use tracing::{info, warn};

pub const MAIN_WINDOW_LABEL: &str = "main";

static WINDOW_SPAWNING: AtomicBool = AtomicBool::new(false);

pub struct TauriBridgeState {
    pub shared: SharedState,
    pub action_tx: mpsc::UnboundedSender<UiAction>,
}

// ============================================================================
// Serializable DTOs for React Frontend
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct PeerDto {
    pub device_id: String,
    pub device_name: String,
    pub platform: &'static str,
    pub app_version: String,
    pub battery_percent: Option<u8>,
    pub is_charging: Option<bool>,
    pub screen_on: bool,
    pub clipboard_mode: String,
    pub sync_paused: bool,
    pub transport_kind: &'static str,
    pub rtt_ms: Option<u32>,
}

impl From<&PeerInfo> for PeerDto {
    fn from(p: &PeerInfo) -> Self {
        Self {
            device_id: p.device_id.clone(),
            device_name: p.device_name.clone(),
            platform: match p.platform {
                PlatformKind::Windows => "windows",
                PlatformKind::Linux => "linux",
                PlatformKind::Android => "android",
            },
            app_version: p.app_version.clone(),
            battery_percent: p.battery_percent,
            is_charging: p.is_charging,
            screen_on: p.screen_on,
            clipboard_mode: p.clipboard_mode.clone(),
            sync_paused: p.sync_paused,
            transport_kind: match p.transport_kind {
                TransportKind::WifiDirect => "wifi_direct",
                TransportKind::Lan => "lan",
                TransportKind::Tailscale => "tailscale",
                TransportKind::Wan => "wan",
                TransportKind::Relay => "relay",
            },
            rtt_ms: p.rtt_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipboardItemDto {
    pub id: u64,
    pub mime: &'static str,
    pub sha256: String,
    pub byte_len: usize,
    pub text_preview: Option<String>,
    pub from_device: String,
    pub captured_at_ms: u64,
}

impl From<&ClipboardHistoryItem> for ClipboardItemDto {
    fn from(item: &ClipboardHistoryItem) -> Self {
        Self {
            id: item.id,
            mime: item.mime.as_str(),
            sha256: item.sha256.clone(),
            byte_len: item.bytes.len(),
            text_preview: item
                .text_preview
                .as_ref()
                .map(|s| s.chars().take(2000).collect()),
            from_device: item.from_device.clone(),
            captured_at_ms: item.captured_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TransferDto {
    pub transfer_id: String,
    pub file_name: String,
    pub direction: &'static str,
    pub peer_name: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    pub state: &'static str,
    pub error: Option<String>,
    pub final_path: Option<String>,
}

impl From<&TransferRecord> for TransferDto {
    fn from(tr: &TransferRecord) -> Self {
        let (state, error) = match &tr.state {
            TransferState::InProgress => ("in_progress", None),
            TransferState::Completed => ("completed", None),
            TransferState::Cancelled(msg) => ("cancelled", Some(msg.clone())),
            TransferState::Failed(msg) => ("failed", Some(msg.clone())),
        };
        Self {
            transfer_id: tr.transfer_id.clone(),
            file_name: tr.file_name.clone(),
            direction: match tr.direction {
                TransferDirection::Outgoing => "outgoing",
                TransferDirection::Incoming => "incoming",
            },
            peer_name: tr.peer_name.clone(),
            transferred_bytes: tr.transferred_bytes,
            total_bytes: tr.total_bytes,
            speed_mbps: tr.speed_mbps,
            state,
            error,
            final_path: tr
                .final_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct NotificationDto {
    pub notif_key: String,
    pub from_device_id: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub dismissible: bool,
    pub can_reply: bool,
    pub received_at_ms: u64,
}

impl From<&MirroredNotification> for NotificationDto {
    fn from(n: &MirroredNotification) -> Self {
        Self {
            notif_key: n.notif_key.clone(),
            from_device_id: n.from_device_id.clone(),
            app_name: n.app_name.clone(),
            title: n.title.clone(),
            body: n.body.clone(),
            dismissible: n.dismissible,
            can_reply: n.can_reply,
            received_at_ms: n.received_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveCallDto {
    pub from_device_id: String,
    pub call_id: String,
    pub state: String,
    pub caller_name: String,
    pub caller_number: String,
}

impl From<&ActiveCallState> for ActiveCallDto {
    fn from(c: &ActiveCallState) -> Self {
        Self {
            from_device_id: c.from_device_id.clone(),
            call_id: c.call_id.clone(),
            state: c.state.clone(),
            caller_name: c.caller_name.clone(),
            caller_number: c.caller_number.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteMediaDto {
    pub from_device_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub volume_percent: Option<u8>,
}

impl From<&RemoteMediaState> for RemoteMediaDto {
    fn from(m: &RemoteMediaState) -> Self {
        Self {
            from_device_id: m.from_device_id.clone(),
            title: m.title.clone(),
            artist: m.artist.clone(),
            album: m.album.clone(),
            is_playing: m.is_playing,
            volume_percent: m.volume_percent,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenSessionDto {
    pub peer_device_id: String,
    pub session_id: String,
    pub active: bool,
    pub max_width: u16,
    pub fps: u8,
    pub quality: u8,
    pub frame_counter: u64,
    pub frame_width: Option<u16>,
    pub frame_height: Option<u16>,
    pub error: Option<String>,
}

impl From<&ScreenSessionState> for ScreenSessionDto {
    fn from(s: &ScreenSessionState) -> Self {
        Self {
            peer_device_id: s.peer_device_id.clone(),
            session_id: s.session_id.clone(),
            active: s.active,
            max_width: s.max_width,
            fps: s.fps,
            quality: s.quality,
            frame_counter: s.frame_counter,
            frame_width: s.last_frame.as_ref().map(|f| f.width),
            frame_height: s.last_frame.as_ref().map(|f| f.height),
            error: s.error.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraSessionDto {
    pub peer_device_id: String,
    pub session_id: String,
    pub active: bool,
    pub facing: String,
    pub quality: u8,
    pub frame_counter: u64,
    pub frame_width: Option<u16>,
    pub frame_height: Option<u16>,
    pub error: Option<String>,
}

impl From<&CameraSessionState> for CameraSessionDto {
    fn from(c: &CameraSessionState) -> Self {
        Self {
            peer_device_id: c.peer_device_id.clone(),
            session_id: c.session_id.clone(),
            active: c.active,
            facing: c.facing.clone(),
            quality: c.quality,
            frame_counter: c.frame_counter,
            frame_width: c.last_frame.as_ref().map(|f| f.width),
            frame_height: c.last_frame.as_ref().map(|f| f.height),
            error: c.error.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PairingInfoDto {
    pub pairing_uri: String,
    pub qr_svg: String,
    pub pairing_urls: Vec<String>,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopSettingsDto {
    pub device_id: String,
    pub device_name: String,
    pub pairing_key: String,
    pub listen_addr: String,
    pub peer_urls: Vec<String>,
    pub download_dir: String,
    pub heartbeat_secs: u64,
    pub max_clipboard_mb: u32,
    pub autostart: bool,
    pub enable_notifications: bool,
    pub enable_tray: bool,
    #[serde(default)]
    pub wifi_direct_enabled: bool,
}

impl From<&DesktopConfig> for DesktopSettingsDto {
    fn from(cfg: &DesktopConfig) -> Self {
        Self {
            device_id: cfg.device_id.clone(),
            device_name: cfg.device_name.clone(),
            pairing_key: cfg.pairing_key.clone(),
            listen_addr: cfg.listen_addr.clone().unwrap_or_default(),
            peer_urls: cfg.peer_urls.clone(),
            download_dir: cfg.download_dir.to_string_lossy().to_string(),
            heartbeat_secs: cfg.heartbeat_secs,
            max_clipboard_mb: cfg.max_clipboard_mb,
            autostart: cfg.autostart,
            enable_notifications: cfg.enable_notifications,
            enable_tray: cfg.enable_tray,
            wifi_direct_enabled: cfg.wifi_direct_enabled,
        }
    }
}

impl DesktopSettingsDto {
    pub fn to_desktop_config(&self) -> Result<DesktopConfig, String> {
        let trimmed_listen = self.listen_addr.trim();
        let listen_addr = if trimmed_listen.is_empty() {
            None
        } else {
            Some(trimmed_listen.to_string())
        };
        let cfg = DesktopConfig {
            device_id: self.device_id.trim().to_string(),
            device_name: self.device_name.trim().to_string(),
            pairing_key: self.pairing_key.trim().to_string(),
            listen_addr,
            peer_urls: self
                .peer_urls
                .iter()
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty())
                .collect(),
            download_dir: PathBuf::from(self.download_dir.trim()),
            heartbeat_secs: self.heartbeat_secs,
            max_clipboard_mb: self.max_clipboard_mb,
            autostart: self.autostart,
            enable_notifications: self.enable_notifications,
            enable_tray: self.enable_tray,
            wifi_direct_enabled: self.wifi_direct_enabled,
        };
        cfg.validate().map_err(|e| e.to_string())?;
        Ok(cfg)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DashboardSnapshotDto {
    pub revision: u64,
    pub app_version: String,
    pub protocol_version: u32,
    pub local_device_id: String,
    pub local_device_name: String,
    pub listen_addr: Option<String>,
    pub sync_paused: bool,
    pub ring_active: bool,
    pub last_opened_url: Option<String>,
    pub status_banner: Option<String>,
    pub peers: Vec<PeerDto>,
    pub clipboard_history: Vec<ClipboardItemDto>,
    pub active_transfers: Vec<TransferDto>,
    pub transfer_history: Vec<TransferDto>,
    pub notifications: Vec<NotificationDto>,
    pub active_call: Option<ActiveCallDto>,
    pub remote_media: Option<RemoteMediaDto>,
    pub screen_session: Option<ScreenSessionDto>,
    pub camera_session: Option<CameraSessionDto>,
    pub wifi_direct: WifiDirectStatus,
    pub pairing: PairingInfoDto,
    pub settings: DesktopSettingsDto,
}

#[derive(Debug, Clone, Serialize)]
struct FileDropPayload {
    phase: &'static str,
    paths: Vec<String>,
}

// ============================================================================
// QR SVG & Snapshot Builders
// ============================================================================

pub fn render_qr_svg(uri: &str) -> String {
    let Ok(code) = QrCode::new(uri.as_bytes()) else {
        return String::new();
    };
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;

    let mut path_data = String::with_capacity(width * width * 4);
    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == QrColor::Dark {
                let px = x + quiet;
                let py = y + quiet;
                path_data.push_str(&format!("M{px},{py}h1v1h-1z"));
            }
        }
    }

    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\"><rect width=\"{total}\" height=\"{total}\" fill=\"#FFFFFF\"/><path d=\"{path_data}\" fill=\"#0B0E14\"/></svg>"
    )
}

pub fn build_pairing_info(
    cfg: &DesktopConfig,
    listen_addr: Option<&str>,
    wifi_direct: Option<&WifiDirectStatus>,
) -> PairingInfoDto {
    let port = listen_addr
        .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
        .map(|a| a.port())
        .or_else(|| cfg.parsed_listen_addr().ok().flatten().map(|a| a.port()))
        .unwrap_or(DEFAULT_PORT);
    let mut pairing_urls = enumerate_local_pairing_urls(port);
    let wifi_direct_creds = wifi_direct.and_then(|wfd| {
        if !wfd.active {
            return None;
        }
        let ssid = wfd.ssid.clone()?;
        let passphrase = wfd.passphrase.clone()?;
        let host = wfd.host_ip.clone()?;
        let wfd_url = WifiDirectStatus::build_endpoint_url(&host, wfd.port);
        if !pairing_urls.contains(&wfd_url) {
            pairing_urls.insert(0, wfd_url);
        }
        Some(WifiDirectCredentials {
            ssid,
            passphrase,
            host,
            port: wfd.port,
        })
    });
    let payload = QrPairingPayload {
        v: PROTOCOL_VERSION,
        id: cfg.device_id.clone(),
        name: cfg.device_name.clone(),
        psk: cfg.pairing_key.clone(),
        urls: pairing_urls.clone(),
        wifi_direct: wifi_direct_creds,
    };
    let pairing_uri = payload.encode_uri().unwrap_or_default();
    let qr_svg = render_qr_svg(&pairing_uri);
    PairingInfoDto {
        pairing_uri,
        qr_svg,
        pairing_urls,
        device_id: cfg.device_id.clone(),
        device_name: cfg.device_name.clone(),
    }
}

pub fn build_dashboard_snapshot(state: &AppSharedState) -> DashboardSnapshotDto {
    DashboardSnapshotDto {
        revision: state.revision,
        app_version: APP_VERSION.to_string(),
        protocol_version: PROTOCOL_VERSION,
        local_device_id: state.config.device_id.clone(),
        local_device_name: state.config.device_name.clone(),
        listen_addr: state.listen_addr.clone(),
        sync_paused: state.sync_paused,
        ring_active: state.ring_active,
        last_opened_url: state.last_opened_url.clone(),
        status_banner: state.status_banner.clone(),
        peers: state.peers.iter().map(PeerDto::from).collect(),
        clipboard_history: state
            .clipboard_history
            .iter()
            .map(ClipboardItemDto::from)
            .collect(),
        active_transfers: state
            .active_transfers
            .values()
            .map(TransferDto::from)
            .collect(),
        transfer_history: state
            .transfer_history
            .iter()
            .map(TransferDto::from)
            .collect(),
        notifications: state
            .notifications
            .iter()
            .map(NotificationDto::from)
            .collect(),
        active_call: state.active_call.as_ref().map(ActiveCallDto::from),
        remote_media: state.remote_media.as_ref().map(RemoteMediaDto::from),
        screen_session: state.screen_session.as_ref().map(ScreenSessionDto::from),
        camera_session: state.camera_session.as_ref().map(CameraSessionDto::from),
        wifi_direct: state.wifi_direct.clone(),
        pairing: build_pairing_info(
            &state.config,
            state.listen_addr.as_deref(),
            Some(&state.wifi_direct),
        ),
        settings: DesktopSettingsDto::from(&state.config),
    }
}

// ============================================================================
// Destroy-on-Close WebView Window Lifecycle Controller
// ============================================================================

/// Stops any active Screen Mirror or Remote Camera sessions and drops cached frame buffers
/// whenever the dashboard window closes so zero network/battery/RAM is wasted in tray mode.
pub fn stop_active_streams_on_window_close(
    shared: &SharedState,
    action_tx: &mpsc::UnboundedSender<UiAction>,
) {
    let Ok(mut guard) = shared.lock() else {
        return;
    };
    if let Some(screen) = guard.screen_session.as_mut() {
        screen.last_frame = None;
        if screen.active {
            screen.active = false;
            let _ = action_tx.send(UiAction::StopScreenMirror {
                target_device_id: screen.peer_device_id.clone(),
                session_id: screen.session_id.clone(),
            });
        }
    }
    if let Some(camera) = guard.camera_session.as_mut() {
        camera.last_frame = None;
        if camera.active {
            camera.active = false;
            let _ = action_tx.send(UiAction::StopCamera {
                target_device_id: camera.peer_device_id.clone(),
                session_id: camera.session_id.clone(),
            });
        }
    }
}

fn resolve_webview_data_dir() -> Option<PathBuf> {
    if let Some(val) = std::env::var_os("BIFROST_WEBVIEW_DATA_DIR") {
        if !val.is_empty() {
            return Some(PathBuf::from(val));
        }
    }
    None
}

/// Spawns a fresh OS WebView window (`"main"`) or focuses it if already open.
/// Safe to invoke from the background Tokio daemon thread (avoids Windows WebView2 main-thread deadlock).
pub fn open_or_focus_dashboard_window(shared: &SharedState) {
    let app_handle = match shared.lock().ok().and_then(|g| g.app_handle.clone()) {
        Some(h) => h,
        None => return,
    };

    if let Some(win) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Ok(guard) = shared.lock() {
            guard.set_window_open(true);
        }
        return;
    }

    if WINDOW_SPAWNING.swap(true, Ordering::AcqRel) {
        return;
    }

    let mut builder = WebviewWindowBuilder::new(
        &app_handle,
        MAIN_WINDOW_LABEL,
        WebviewUrl::App("index.html".into()),
    )
    .title("Bifrost Desktop")
    .inner_size(1120.0, 720.0)
    .min_inner_size(860.0, 560.0)
    .center()
    .visible(false)
    .background_color(tauri::window::Color(11, 14, 20, 255));

    if let Some(data_dir) = resolve_webview_data_dir() {
        let _ = std::fs::create_dir_all(&data_dir);
        builder = builder.data_directory(data_dir);
    }

    match builder.build() {
        Ok(win) => {
            if let Ok(guard) = shared.lock() {
                guard.set_window_open(true);
            }
            info!("Spawned fresh Bifrost Desktop OS WebView window");
            // Safety fallback: reveal window after 350ms if frontend_ready hasn't fired yet
            let win_fallback = win.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(350));
                if !win_fallback.is_visible().unwrap_or(true) {
                    let _ = win_fallback.show();
                    let _ = win_fallback.set_focus();
                }
            });
        }
        Err(err) => {
            warn!(error = %err, "Failed to build Bifrost Desktop WebView window");
        }
    }

    WINDOW_SPAWNING.store(false, Ordering::Release);
}

/// Closes and destroys the OS WebView window completely so WebView child processes exit
/// and RAM returns to baseline while the Bifrost daemon remains in the system tray.
pub fn close_and_destroy_dashboard_window(
    shared: &SharedState,
    action_tx: &mpsc::UnboundedSender<UiAction>,
) {
    stop_active_streams_on_window_close(shared, action_tx);
    let app_handle = match shared.lock() {
        Ok(guard) => {
            guard.set_window_open(false);
            guard.app_handle.clone()
        }
        Err(_) => None,
    };

    if let Some(handle) = app_handle {
        if let Some(win) = handle.get_webview_window(MAIN_WINDOW_LABEL) {
            info!("Closing Bifrost Desktop window and destroying OS WebView to free RAM");
            if let Err(err) = win.destroy() {
                warn!(error = %err, "WebviewWindow::destroy failed; falling back to close()");
                let _ = win.close();
            }
        }
    }
}

/// Toggles the dashboard window on tray icon left-click:
/// - If absent -> creates fresh OS WebView window.
/// - If minimized or hidden -> unminimizes & focuses.
/// - If open & visible -> destroys the WebView window (0 MB UI RAM in tray).
pub fn toggle_dashboard_window(
    shared: &SharedState,
    action_tx: &mpsc::UnboundedSender<UiAction>,
) {
    let app_handle = match shared.lock().ok().and_then(|g| g.app_handle.clone()) {
        Some(h) => h,
        None => return,
    };

    if let Some(win) = app_handle.get_webview_window(MAIN_WINDOW_LABEL) {
        let is_min = win.is_minimized().unwrap_or(false);
        let is_vis = win.is_visible().unwrap_or(true);
        if is_min || !is_vis {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
            if let Ok(guard) = shared.lock() {
                guard.set_window_open(true);
            }
        } else {
            close_and_destroy_dashboard_window(shared, action_tx);
        }
    } else {
        open_or_focus_dashboard_window(shared);
    }
}

/// Signals the Tauri main-thread event loop to exit cleanly after daemon shutdown completes.
pub fn request_app_exit(shared: &SharedState) {
    let app_handle = match shared.lock() {
        Ok(guard) => {
            guard.quit_requested.store(true, Ordering::Release);
            guard.set_window_open(false);
            guard.app_handle.clone()
        }
        Err(_) => None,
    };
    if let Some(handle) = app_handle {
        handle.exit(0);
    }
}

// ============================================================================
// Tauri v2 IPC Commands
// ============================================================================

#[tauri::command]
fn frontend_ready(app: AppHandle, bridge: State<'_, TauriBridgeState>) {
    if let Ok(guard) = bridge.shared.lock() {
        guard.set_window_open(true);
        guard.frontend_ready_count.fetch_add(1, Ordering::AcqRel);
    }
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[tauri::command]
fn get_dashboard_snapshot(bridge: State<'_, TauriBridgeState>) -> Result<DashboardSnapshotDto, String> {
    let guard = bridge
        .shared
        .lock()
        .map_err(|_| "Shared state mutex poisoned".to_string())?;
    Ok(build_dashboard_snapshot(&guard))
}

#[tauri::command]
fn toggle_sync_pause(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::TogglePause);
}

#[tauri::command]
fn stop_local_ring(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::StopLocalRing);
}

#[tauri::command]
fn recopy_clipboard_item(id: u64, bridge: State<'_, TauriBridgeState>) -> Result<(), String> {
    let entry = {
        let guard = bridge
            .shared
            .lock()
            .map_err(|_| "Shared state mutex poisoned".to_string())?;
        guard
            .clipboard_history
            .iter()
            .find(|item| item.id == id)
            .map(|item| (item.mime, item.bytes.clone()))
    };
    let Some((mime, bytes)) = entry else {
        return Err(format!("Clipboard entry #{id} not found"));
    };
    let _ = bridge
        .action_tx
        .send(UiAction::CopyClipboardEntry { mime, bytes });
    Ok(())
}

#[tauri::command]
fn push_text_clipboard(text: String, bridge: State<'_, TauriBridgeState>) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Clipboard text must not be empty".to_string());
    }
    let _ = bridge.action_tx.send(UiAction::CopyClipboardEntry {
        mime: ClipboardMime::PlainText,
        bytes: text.into_bytes(),
    });
    Ok(())
}

#[tauri::command]
fn clear_clipboard_history(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::ClearClipboardHistory);
}

#[tauri::command]
fn fetch_clipboard_image(
    id: u64,
    bridge: State<'_, TauriBridgeState>,
) -> Result<tauri::ipc::Response, String> {
    let guard = bridge
        .shared
        .lock()
        .map_err(|_| "Shared state mutex poisoned".to_string())?;
    let bytes = guard
        .clipboard_history
        .iter()
        .find(|item| item.id == id && item.mime == ClipboardMime::ImagePng)
        .map(|item| item.bytes.clone())
        .ok_or_else(|| format!("Clipboard image #{id} not found"))?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
async fn pick_and_send_file(
    target_device_id: Option<String>,
    bridge: State<'_, TauriBridgeState>,
) -> Result<Option<String>, String> {
    let chosen = tokio::task::spawn_blocking(pick_file_dialog)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(path) = chosen {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        let _ = bridge.action_tx.send(UiAction::SendFile {
            path,
            target_device_id,
        });
        Ok(Some(name))
    } else {
        Ok(None)
    }
}

#[tauri::command]
fn send_files_by_path(
    paths: Vec<String>,
    target_device_id: Option<String>,
    bridge: State<'_, TauriBridgeState>,
) {
    for raw in paths {
        let p = PathBuf::from(raw);
        if p.is_file() {
            let _ = bridge.action_tx.send(UiAction::SendFile {
                path: p,
                target_device_id: target_device_id.clone(),
            });
        }
    }
}

#[tauri::command]
fn cancel_transfer(transfer_id: String, bridge: State<'_, TauriBridgeState>) {
    let _ = bridge
        .action_tx
        .send(UiAction::CancelTransfer { transfer_id });
}

#[tauri::command]
fn open_downloads_folder(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::OpenDownloads);
}

#[tauri::command]
fn start_screen_mirror(
    target_device_id: String,
    max_width: u16,
    fps: u8,
    quality: u8,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::StartScreenMirror {
        target_device_id,
        max_width,
        fps,
        quality,
    });
}

#[tauri::command]
fn stop_screen_mirror(
    target_device_id: String,
    session_id: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::StopScreenMirror {
        target_device_id,
        session_id,
    });
}

#[tauri::command]
fn configure_screen_mirror(
    target_device_id: String,
    session_id: String,
    max_width: u16,
    fps: u8,
    quality: u8,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::ConfigureScreenMirror {
        target_device_id,
        session_id,
        max_width,
        fps,
        quality,
    });
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn send_remote_input(
    target_device_id: String,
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
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::SendInputEvent {
        target_device_id,
        payload: PacketPayload::InputEvent {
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
        },
    });
}

#[tauri::command]
fn start_remote_camera(
    target_device_id: String,
    facing: String,
    quality: u8,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::StartCamera {
        target_device_id,
        facing,
        quality,
    });
}

#[tauri::command]
fn stop_remote_camera(
    target_device_id: String,
    session_id: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::StopCamera {
        target_device_id,
        session_id,
    });
}

#[tauri::command]
fn switch_remote_camera(
    target_device_id: String,
    session_id: String,
    facing: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::SwitchCamera {
        target_device_id,
        session_id,
        facing,
    });
}

#[tauri::command]
fn capture_remote_photo(
    target_device_id: String,
    session_id: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::CapturePhoto {
        target_device_id,
        session_id,
    });
}

#[tauri::command]
fn fetch_stream_frame(
    kind: String,
    bridge: State<'_, TauriBridgeState>,
) -> Result<tauri::ipc::Response, String> {
    let guard = bridge
        .shared
        .lock()
        .map_err(|_| "Shared state mutex poisoned".to_string())?;
    let bytes = match kind.as_str() {
        "screen" => guard
            .screen_session
            .as_ref()
            .and_then(|s| s.last_frame.as_ref())
            .map(|f| f.data.to_vec())
            .unwrap_or_default(),
        "camera" => guard
            .camera_session
            .as_ref()
            .and_then(|c| c.last_frame.as_ref())
            .map(|f| f.data.to_vec())
            .unwrap_or_default(),
        other => return Err(format!("Unsupported stream kind '{other}'")),
    };
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
fn ring_peer(
    target_device_id: String,
    enable: bool,
    reason: Option<String>,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::RingPeer {
        target_device_id,
        enable,
        reason: reason.unwrap_or_else(|| "Find My Device".to_string()),
    });
}

#[tauri::command]
fn open_url_on_peer(
    target_device_id: String,
    url: String,
    bridge: State<'_, TauriBridgeState>,
) -> Result<(), String> {
    let validated = validate_web_url(&url).map_err(|e| e.to_string())?;
    let _ = bridge.action_tx.send(UiAction::OpenUrlOnPeer {
        target_device_id,
        url: validated,
    });
    Ok(())
}

#[tauri::command]
fn dismiss_notification(notif_key: String, bridge: State<'_, TauriBridgeState>) {
    let _ = bridge
        .action_tx
        .send(UiAction::DismissNotification { notif_key });
}

#[tauri::command]
fn clear_all_notifications(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::ClearAllNotifications);
}

#[tauri::command]
fn reply_notification(
    target_device_id: String,
    notif_key: String,
    reply_text: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::ReplyNotification {
        target_device_id,
        notif_key,
        reply_text,
    });
}

#[tauri::command]
fn send_call_action(
    target_device_id: String,
    call_id: String,
    action: String,
    caller_name: String,
    caller_number: String,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::SendCallAction {
        target_device_id,
        call_id,
        state: action,
        caller_name,
        caller_number,
    });
}

#[tauri::command]
fn send_media_command(
    target_device_id: Option<String>,
    command: String,
    volume_percent: Option<u8>,
    bridge: State<'_, TauriBridgeState>,
) {
    let _ = bridge.action_tx.send(UiAction::SendMediaCommand {
        target_device_id,
        command,
        volume_percent,
    });
}

#[tauri::command]
fn save_settings(
    settings: DesktopSettingsDto,
    bridge: State<'_, TauriBridgeState>,
) -> Result<PairingInfoDto, String> {
    let next_cfg = settings.to_desktop_config()?;
    let (listen_addr, wfd) = bridge
        .shared
        .lock()
        .ok()
        .map(|g| (g.listen_addr.clone(), g.wifi_direct.clone()))
        .unwrap_or_default();
    let pairing = build_pairing_info(&next_cfg, listen_addr.as_deref(), Some(&wfd));
    let _ = bridge.action_tx.send(UiAction::SaveSettings(next_cfg));
    Ok(pairing)
}

#[tauri::command]
async fn set_wifi_direct_enabled(
    enabled: bool,
    bridge: State<'_, TauriBridgeState>,
) -> Result<WifiDirectStatus, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    bridge
        .action_tx
        .send(UiAction::SetWifiDirectEnabled {
            enabled,
            reply: Some(tx),
        })
        .map_err(|_| "Daemon action channel closed".to_string())?;
    match tokio::time::timeout(Duration::from_secs(10), rx).await {
        Ok(Ok(status)) => Ok(status),
        Ok(Err(_)) => Err("Wi-Fi Direct operation cancelled".to_string()),
        Err(_) => Err("Timed out waiting for Wi-Fi Direct toggle".to_string()),
    }
}

#[tauri::command]
fn refresh_wifi_direct(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::RefreshWifiDirect);
}

#[tauri::command]
fn generate_new_pairing_key() -> String {
    generate_pairing_key()
}

#[tauri::command]
fn copy_text_local(text: String, bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::CopyLocalText(text));
}

#[tauri::command]
fn close_to_tray(bridge: State<'_, TauriBridgeState>) {
    let shared = Arc::clone(&bridge.shared);
    let tx = bridge.action_tx.clone();
    std::thread::spawn(move || {
        close_and_destroy_dashboard_window(&shared, &tx);
    });
}

#[tauri::command]
fn quit_app(bridge: State<'_, TauriBridgeState>) {
    let _ = bridge.action_tx.send(UiAction::Quit);
}

// ============================================================================
// Tauri v2 Main-Thread Entrypoint
// ============================================================================

pub fn run_gui(
    shared: SharedState,
    action_tx: mpsc::UnboundedSender<UiAction>,
    start_minimized: bool,
) -> Result<()> {
    let quit_requested = {
        let guard = shared
            .lock()
            .map_err(|_| anyhow::anyhow!("Shared state mutex poisoned"))?;
        Arc::clone(&guard.quit_requested)
    };

    let shared_setup = Arc::clone(&shared);
    let shared_win_event = Arc::clone(&shared);
    let action_tx_win_event = action_tx.clone();

    let app = tauri::Builder::default()
        .manage(TauriBridgeState {
            shared: Arc::clone(&shared),
            action_tx,
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            if let Ok(mut guard) = shared_setup.lock() {
                guard.set_app_handle(handle);
            }
            if !start_minimized {
                let shared_spawn = Arc::clone(&shared_setup);
                std::thread::Builder::new()
                    .name("bifrost-initial-window".to_string())
                    .spawn(move || {
                        open_or_focus_dashboard_window(&shared_spawn);
                    })?;
            } else {
                info!("Started with --minimized; zero WebView windows spawned (0 MB UI RAM)");
            }
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            WindowEvent::CloseRequested { .. } => {
                // Intentionally DO NOT call api.prevent_close():
                // Allow the WebviewWindow and its OS WebView processes to destroy completely.
                if let Ok(guard) = shared_win_event.lock() {
                    guard.set_window_open(false);
                }
                stop_active_streams_on_window_close(&shared_win_event, &action_tx_win_event);
            }
            WindowEvent::Destroyed => {
                if let Ok(guard) = shared_win_event.lock() {
                    guard.set_window_open(false);
                }
                info!(
                    label = window.label(),
                    "Dashboard window destroyed; OS WebView terminated (running in system tray)"
                );
            }
            WindowEvent::DragDrop(drop_ev) => {
                let payload = match drop_ev {
                    DragDropEvent::Enter { paths, .. } => Some(FileDropPayload {
                        phase: "enter",
                        paths: paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect(),
                    }),
                    DragDropEvent::Drop { paths, .. } => Some(FileDropPayload {
                        phase: "drop",
                        paths: paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect(),
                    }),
                    DragDropEvent::Leave => Some(FileDropPayload {
                        phase: "leave",
                        paths: Vec::new(),
                    }),
                    _ => None,
                };
                if let Some(p) = payload {
                    let _ = window.app_handle().emit("bifrost://file-drop", p);
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            frontend_ready,
            get_dashboard_snapshot,
            toggle_sync_pause,
            stop_local_ring,
            recopy_clipboard_item,
            push_text_clipboard,
            clear_clipboard_history,
            fetch_clipboard_image,
            pick_and_send_file,
            send_files_by_path,
            cancel_transfer,
            open_downloads_folder,
            start_screen_mirror,
            stop_screen_mirror,
            configure_screen_mirror,
            send_remote_input,
            start_remote_camera,
            stop_remote_camera,
            switch_remote_camera,
            capture_remote_photo,
            fetch_stream_frame,
            ring_peer,
            open_url_on_peer,
            dismiss_notification,
            clear_all_notifications,
            reply_notification,
            send_call_action,
            send_media_command,
            save_settings,
            set_wifi_direct_enabled,
            refresh_wifi_direct,
            generate_new_pairing_key,
            copy_text_local,
            close_to_tray,
            quit_app,
        ])
        .build(tauri::generate_context!())
        .map_err(|err| anyhow::anyhow!("Failed to build Tauri v2 application: {err}"))?;

    app.run(move |_app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !quit_requested.load(Ordering::Acquire) {
                api.prevent_exit();
            }
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EncodedVideoFrame;
    use bytes::Bytes;
    use std::sync::Mutex;

    #[test]
    fn render_qr_svg_produces_valid_svg_document() {
        let svg = render_qr_svg("bifrost://pair?v=2&id=test&name=PC&psk=deadbeef");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox=\"0 0 "));
        assert!(svg.contains("<path d=\"M"));
        assert!(svg.ends_with("</svg>"));
    }

    #[test]
    fn dashboard_snapshot_serializes_cleanly_from_shared_state() {
        let cfg = DesktopConfig::default();
        let mut state = AppSharedState::new(cfg.clone());
        state.listen_addr = Some("0.0.0.0:9477".to_string());
        state.push_clipboard_entry(
            ClipboardMime::PlainText,
            "sha-test".to_string(),
            b"hello bifrost".to_vec(),
            "Desktop".to_string(),
        );
        let snap = build_dashboard_snapshot(&state);
        assert_eq!(snap.local_device_id, cfg.device_id);
        assert_eq!(snap.clipboard_history.len(), 1);
        assert_eq!(snap.clipboard_history[0].byte_len, 13);
        assert!(snap.pairing.qr_svg.starts_with("<svg "));
    }

    #[test]
    fn window_close_stops_active_streams_and_frees_frame_buffers() {
        let shared: SharedState = Arc::new(Mutex::new(AppSharedState::new(DesktopConfig::default())));
        {
            let mut guard = shared.lock().unwrap();
            guard.screen_session = Some(ScreenSessionState {
                peer_device_id: "android-1".to_string(),
                session_id: "sess-screen".to_string(),
                active: true,
                max_width: 1080,
                fps: 20,
                quality: 70,
                frame_counter: 5,
                last_frame: Some(EncodedVideoFrame {
                    width: 1080,
                    height: 2400,
                    data: Bytes::from_static(b"fake-jpeg"),
                }),
                error: None,
            });
            guard.camera_session = Some(CameraSessionState {
                peer_device_id: "android-1".to_string(),
                session_id: "sess-cam".to_string(),
                active: true,
                facing: "back".to_string(),
                quality: 75,
                frame_counter: 3,
                last_frame: Some(EncodedVideoFrame {
                    width: 720,
                    height: 1280,
                    data: Bytes::from_static(b"fake-cam"),
                }),
                error: None,
            });
        }

        let (tx, mut rx) = mpsc::unbounded_channel();
        stop_active_streams_on_window_close(&shared, &tx);

        let guard = shared.lock().unwrap();
        assert!(!guard.screen_session.as_ref().unwrap().active);
        assert!(guard.screen_session.as_ref().unwrap().last_frame.is_none());
        assert!(!guard.camera_session.as_ref().unwrap().active);
        assert!(guard.camera_session.as_ref().unwrap().last_frame.is_none());

        let first = rx.try_recv().expect("expected StopScreenMirror");
        assert!(matches!(first, UiAction::StopScreenMirror { .. }));
        let second = rx.try_recv().expect("expected StopCamera");
        assert!(matches!(second, UiAction::StopCamera { .. }));
    }

    #[test]
    fn settings_dto_validates_and_converts() {
        let cfg = DesktopConfig::default();
        let mut dto = DesktopSettingsDto::from(&cfg);
        dto.max_clipboard_mb = 24;
        dto.peer_urls = vec!["ws://192.168.1.50:9477/v2/bifrost".to_string()];
        let converted = dto.to_desktop_config().expect("valid settings dto");
        assert_eq!(converted.max_clipboard_mb, 24);
        assert_eq!(converted.peer_urls.len(), 1);

        dto.peer_urls = vec!["http://invalid-scheme".to_string()];
        assert!(dto.to_desktop_config().is_err());
    }
}
