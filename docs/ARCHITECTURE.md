# Bifrost v2 — System Architecture & Crate Contracts

## 1. Overview

**Bifrost v2** upgrades Bifrost into a Xiaomi HyperConnect-class cross-OS interconnectivity suite for **Windows**, **Linux (Wayland/X11)**, and **Android**, retaining 0% idle CPU/GPU and near-zero Android battery drain while adding a native dark-mode desktop GUI, bulletproof LAN/Tailscale failover, screen mirroring + remote input, remote camera, media/call sync, Find My Device, URL handoff, QR pairing, and HyperOS screenshot auto-sync.

---

## 2. Desktop Daemon & Native GUI (`desktop/`)

### 2.1 Zero-Console Windows Daemon & Rotating File Logging
- `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` ensures release builds compile with PE subsystem `2` (`WINDOWS_GUI`), spawning **zero** `cmd`/`conhost` window on launch or logon autostart.
- When CLI flags (`--generate-key`, `--init-config`, `--help`, `--version`, `--headless`) are passed from an existing terminal, `desktop/src/main.rs` checks `GetStdHandle(STD_OUTPUT_HANDLE)` — preserving redirected pipes while calling `AttachConsole(ATTACH_PARENT_PROCESS)` when interactive so CLI output prints cleanly.
- `desktop/src/logging.rs`: Rotating file logger writing to `%LOCALAPPDATA%\bifrost\bifrost.log` (Windows) or `~/.local/state/bifrost/bifrost.log` (Linux), rotating to `.log.1` at `5 MiB` (overridable via `--log-file <path>`).

### 2.2 Tauri v2 OS-WebView Dark-Mode GUI (`desktop/src/tauri_gui.rs` + `desktop/ui/`)
- Built with **Tauri v2** (`wry` + `tao`) using the OS built-in WebView (Microsoft Edge WebView2 on Windows, WebKitGTK on Linux — zero bundled Chromium) with a lightweight React 18 + TypeScript + Tailwind CSS frontend embedded into `bifrost-desktop` (~72 KB gzipped).
- **Destroy-on-Close System Tray Lifecycle**: Closing the window destroys the `WebviewWindow` and its OS WebView child processes (`0` `msedgewebview2.exe` processes / `0 MB` WebView RAM while minimized to tray), automatically stops active screen/camera streams, and keeps the daemon alive via `RunEvent::ExitRequested` (`api.prevent_exit()`). Left-clicking the system tray icon toggles a fresh WebView window on demand; only `"Quit Bifrost"` exits the daemon cleanly.
- `--minimized` starts in the tray with 0 WebView windows spawned; `--headless` runs without GUI (servers/CI/E2E).
- **6 Built-In Views**:
  1. **Mesh Hub (Devices)**: Live cards with OS, battery %, charging state, LAN/Tailscale transport badge, RTT `ms`, and quick actions (Mirror Screen, Send File, Remote Camera, Find/Ring Device, Open URL).
  2. **Clipboard Hub**: Bidirectional text + PNG image thumbnail history with 1-click re-copy, clear, and pause toggle.
  3. **File Transfer**: Native window drag-and-drop, peer selector / broadcast, live progress bars, speed (`MB/s`), cancel, history, and "Open Downloads Folder".
  4. **Screen Mirroring Viewer (Home Screen+)**: Resizable interactive canvas decoding `0x03` JPEG/PNG frames with click/drag-to-touch (`tap`/`swipe`), scroll wheel, keyboard text input, and quick nav bar (Back, Home, Recents, Lock/Unlock, FPS/Quality selector).
  5. **Notifications & Calls (+ Media Bar)**: Mirrored notifications with dismiss & inline quick-reply (`notification_action`), active/incoming call banner (Mute/Decline/Dismiss), and cross-device Media Session controller.
  6. **Settings & QR Pairing**: Crisp vector QR code (`qrcode` crate) encoding local LAN + Tailscale `ws://` endpoints and PSK (`QrPairingPayload`), max clipboard size setting (default `16 MiB`), autostart toggle, and download directory.

### 2.3 OS Media, Ring & URL Adapters
- **Windows (`desktop/src/platform/windows.rs`)**: Win32 `AddClipboardFormatListener`, WinRT Toast notifications + `Shell_NotifyIconW` fallback, Win32 System Tray (left-click toggles GUI), `GetSystemPowerStatus`, WinRT SMTC (`GlobalSystemMediaTransportControlsSessionManager` + `SendInput` fallback), `Beep`/`MessageBeep` ring thread, and `http://`/`https://`-validated browser opener.
- **Linux (`desktop/src/platform/linux.rs`)**: Wayland `wlr-data-control` + X11 `XFixes` fallback, D-Bus `org.freedesktop.Notifications` (`zbus`), `ksni` tray, `/sys/class/power_supply`, D-Bus MPRIS (`org.mpris.MediaPlayer2.Player`), ring bell/notification, and `http://`/`https://`-validated `xdg-open`.

### 2.4 Loopback E2E Control Server (`desktop/src/e2e_control.rs`)
- Activated ONLY when `--e2e-control-port <port>` is explicitly passed on CLI.
- Binds `127.0.0.1:<port>` HTTP JSON control API: `GET /status`, `POST /clipboard`, `POST /send-file`, `POST /ring`, `POST /open-url`, `POST /screen-control`, `POST /drop-peers`, `POST /shutdown`.

---

## 3. Android App (`android/` — `com.bifrost.app`)

- **Clipboard & HyperOS Screenshot Auto-Sync**:
  - `ClipboardController` + `PrivilegedClipboardMain` resolve `content://` `image/*` URIs into PNG bytes (up to `16 MiB` default cap) with RGBA8 pixel alias hashing.
  - `ScreenshotObserver` (`MediaStore.Images.Media.EXTERNAL_CONTENT_URI` `ContentObserver`, enabled by default) detects finalized `Screenshots/` images (ignoring `IS_PENDING=1`) and syncs them immediately with SHA-256 deduplication.
- **Screen Mirroring & Input Injection**:
  - `ScreenCapturePermissionActivity` + `ScreenMirrorStreamer` (`MediaProjection` `VirtualDisplay` + `ImageReader` adaptive JPEG `0x03` stream, plus optional Root `su` `screencap` path).
  - `RemoteInputInjector` (Root `su` `input` shell primary + optional `BifrostInputAccessibilityService` `dispatchGesture`/`performGlobalAction` fallback).
- **Remote Camera (`RemoteCameraController`)**: CameraX `ImageAnalysis` preview (`0x04` JPEG frames), front/back camera toggle, and `ImageCapture` 1-click "Capture Photo to PC".
- **Media, Calls, Quick-Reply, Ring, URL & QR Scanner**:
  - `BifrostNotificationListenerService`: `RemoteInput` quick-reply, `MediaSessionManager` state & commands, `CATEGORY_CALL` + `TelephonyCallback` call mirroring.
  - `RingAlertManager` (`STREAM_ALARM`), validated `http://`/`https://` `OpenUrl` handler, and CameraX + pure-Java ZXing (`com.google.zxing:core:3.5.3`) QR scanner in `PairingTab`.
- **Debug E2E Automation (`BifrostDebugReceiver`, `BuildConfig.DEBUG` only)**:
  - Explicit debug broadcasts (`DEBUG_CONFIGURE`, `DEBUG_PUSH_CLIPBOARD_TEXT`, `DEBUG_PUSH_CLIPBOARD_PNG`, `DEBUG_SEND_FILE`, `DEBUG_DROP_CONNECTION`, `DEBUG_DUMP_STATE`) writing JSON state to `context.filesDir/e2e_state.json`.

---

## 4. Locked `bifrost-core` v2 Public Rust API Contract

All v1 public items in `bifrost_core::{error, protocol, crypto, clipboard, transfer, mesh}` remain preserved, with the following v2 additions:

### 4.1 `bifrost_core::protocol`
- Constants:
  - `pub const PROTOCOL_VERSION: u32 = 2;`
  - `pub const FRAME_KIND_SCREEN_FRAME: u8 = 0x03;`
  - `pub const FRAME_KIND_CAMERA_FRAME: u8 = 0x04;`
  - `pub const DEFAULT_MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;`
  - `pub const MAX_CLIPBOARD_BYTES: usize = 32 * 1024 * 1024;`
  - `pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;`
  - `pub const VIDEO_FRAME_HEADER_LEN: usize = 34;`
- Types:
  - `#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)] #[serde(rename_all = "snake_case")] pub enum TransportKind { #[default] Lan, Tailscale, Wan, Relay }`
  - `pub fn classify_endpoint_transport(url_or_host: &str) -> TransportKind`
  - `pub fn enumerate_local_pairing_urls(port: u16) -> Vec<String>`
  - `#[repr(u8)] #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum VideoCodec { Jpeg = 1, Png = 2, H264AnnexB = 3 }`
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct VideoStreamFrame { pub session_id: Uuid, pub frame_seq: u32, pub timestamp_ms: u64, pub width: u16, pub height: u16, pub codec: VideoCodec, pub flags: u8, pub data: Bytes }`
    - `VideoStreamFrame::encode_body(&self) -> Vec<u8>`
    - `VideoStreamFrame::decode_body(body: &[u8]) -> Result<Self, CoreError>`
  - `#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)] pub struct QrPairingPayload { pub v: u32, pub id: String, pub name: String, pub psk: String, pub urls: Vec<String> }`
    - `QrPairingPayload::encode_json(&self) -> Result<String, CoreError>`
    - `QrPairingPayload::encode_uri(&self) -> Result<String, CoreError>`
    - `QrPairingPayload::decode_str(input: &str) -> Result<Self, CoreError>`
  - `PacketPayload`: all 21 variants in `docs/PROTOCOL.md` Section 4.2 (with `#[serde(default)]` on new optional fields `transport_kind`, `rtt_ms`, `can_reply`, `active`, `error`, `end_norm_x`, `end_norm_y`, `duration_ms`, `scroll_dx`, `scroll_dy`, `key_code`, `text`, `volume_percent`).

### 4.2 `bifrost_core::clipboard`
- `ClipboardTracker::with_max_bytes(local_device_id: impl Into<String>, max_bytes: usize) -> Self`
- `ClipboardTracker::set_max_bytes(&mut self, max_bytes: usize)`
- `ClipboardTracker::max_bytes(&self) -> usize`
- `ClipboardTracker::current_payload(&self) -> Option<&ClipboardPayload>`

### 4.3 `bifrost_core::mesh`
- `MeshNodeConfig` adds `pub max_clipboard_bytes: usize` (use `DEFAULT_MAX_CLIPBOARD_BYTES` = `16 MiB`).
- `PeerInfo` adds `pub transport_kind: TransportKind` and `pub rtt_ms: Option<u32>`.
- `MeshEvent` adds:
  - `NotificationActionRequested { from_device_id: String, notif_key: String, action_id: String, reply_text: Option<String> }`
  - `ScreenControlReceived { from_device_id: String, session_id: String, action: String, max_width: u16, fps: u8, quality: u8, active: bool, error: Option<String> }`
  - `ScreenFrameReceived { from_device_id: String, frame: VideoStreamFrame }`
  - `InputEventReceived { from_device_id: String, session_id: String, kind: String, norm_x: f32, norm_y: f32, end_norm_x: f32, end_norm_y: f32, duration_ms: u32, scroll_dx: f32, scroll_dy: f32, key_code: Option<i32>, text: Option<String> }`
  - `CameraControlReceived { from_device_id: String, session_id: String, action: String, facing: String, quality: u8, active: bool, error: Option<String> }`
  - `CameraFrameReceived { from_device_id: String, frame: VideoStreamFrame }`
  - `MediaStateUpdated { from_device_id: String, title: String, artist: String, album: String, is_playing: bool, volume_percent: Option<u8> }`
  - `MediaCommandReceived { from_device_id: String, command: String, volume_percent: Option<u8> }`
  - `CallStateUpdated { from_device_id: String, call_id: String, state: String, caller_name: String, caller_number: String }`
  - `RingRequested { from_device_id: String, enable: bool, reason: String }`
  - `OpenUrlRequested { from_device_id: String, url: String }`
- `MeshNodeHandle` adds:
  - `send_payload(&self, target_device_id: Option<String>, payload: PacketPayload) -> Result<(), CoreError>`
  - `send_screen_frame(&self, target_device_id: Option<String>, frame: VideoStreamFrame) -> Result<(), CoreError>`
  - `send_camera_frame(&self, target_device_id: Option<String>, frame: VideoStreamFrame) -> Result<(), CoreError>`
  - `set_max_clipboard_bytes(&self, max_bytes: usize)`
  - `cancel_transfer(&self, transfer_id: String, reason: String) -> Result<(), CoreError>`
  - `force_disconnect_all(&self)`
