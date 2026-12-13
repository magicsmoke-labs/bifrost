# Bifrost v1 — System Architecture & Crate Contracts

## 1. Design Philosophy

**Bifrost** is a lightweight, zero-polling, ultra-low-battery multi-device interconnectivity suite for **Windows**, **Linux (Wayland/X11)**, and **Android**.

Core architectural invariants:
- **0% Idle CPU**: Every platform uses native OS event-driven primitives (Win32 `AddClipboardFormatListener`, Wayland `wlr-data-control`, X11 `XFixes`, Android `IClipboard` Binder listener / `NotificationListenerService`). No polling loops.
- **Multi-Device (3+) Mesh / Relay**: Any desktop daemon can simultaneously listen as a Hub/Relay (`0.0.0.0:9477`) and dial configured LAN or Tailscale/VPN peers with exponential backoff. Relays forward control envelopes (`hop_count < max_hops`) and stream binary file chunks (`0x02`) in `O(1)` RAM.
- **Zero mDNS Spam**: Peering uses explicit LAN and Tailscale/VPN WebSocket URLs (`ws://<ip>:9477/v1/bifrost`).
- **End-to-End Authenticated Encryption**: Ephemeral X25519 + Pre-Shared Key (PSK) + HKDF-SHA256 + directional AES-256-GCM with strict monotonic 64-bit sequence counters (see `docs/PROTOCOL.md`).
- **Strict Clipboard Loop Prevention**: Three-layer protection combining SHA-256 payload hashing, decoded RGBA8 pixel alias hashing (preventing OS PNG re-encoding loops), and deterministic `(lamport_ts, origin_id)` total ordering.
- **Near-Zero Android Battery Drain**: Single persistent `BifrostForegroundService` (`connectedDevice|dataSync`) using adaptive heartbeat (`60s` screen-on, `120s` screen-off), pausing `ACTION_BATTERY_CHANGED` broadcasts when screen is OFF, and gating reconnects on `ConnectivityManager.NetworkCallback`.

---

## 2. Monorepo Layout

```text
bifrost/
├── Cargo.toml                  # Rust workspace root (core, desktop, tests)
├── docs/
│   ├── ARCHITECTURE.md         # This file (architecture + locked Rust APIs)
│   └── PROTOCOL.md             # Byte-exact wire contract (Rust <-> Kotlin)
├── core/                       # `bifrost-core`: protocol, crypto, dedup, transfer, mesh
├── desktop/                    # `bifrost-desktop`: Windows + Linux daemon, OS hooks, tray
├── tests/                      # `bifrost-tests`: 3+ node real-socket integration suite
├── android/                    # Kotlin + Jetpack Compose app (`com.bifrost.app`) + :xposed-stub
│   ├── app/
│   └── xposed-stub/
└── scripts/                    # Installers (Linux systemd, Windows startup), build scripts
```

---

## 3. Platform Architecture

### 3.1 Windows (`desktop/src/platform/windows.rs`)
- **Clipboard**: Dedicated Win32 thread with message-only window (`HWND_MESSAGE`) + `AddClipboardFormatListener(hwnd)` blocking in `GetMessageW`. Reads `CF_UNICODETEXT`, registered `"PNG"`, and `CF_DIB` (converted via `image` crate). Writes `CF_UNICODETEXT` or both `"PNG"` and `CF_DIB` with RGBA pixel alias hash registration.
- **Notifications**: WinRT `ToastNotificationManager` / `ToastNotification` (AUMID `Bifrost.Desktop`) with `Dismissed` callback (`ToastDismissalReason::UserCanceled` -> sends `NotificationDismiss` back to mesh) and `History().RemoveWithTag(...)` on remote dismiss; graceful fallback to `Shell_NotifyIconW` `NIF_INFO` if AUMID is not registered.
- **System Tray & Power**: Pure Win32 `Shell_NotifyIconW` + dynamic `CreatePopupMenu` (live peers + battery %, pause/resume sync toggle, native `GetOpenFileNameW` "Send File..." picker, open downloads, quit) + `GetSystemPowerStatus`.

### 3.2 Linux (`desktop/src/platform/linux.rs`)
- **Clipboard**:
  1. Primary: Native Wayland `zwlr_data_control_manager_v1` / `zwlr_data_control_device_v1` via pure-Rust `wayland-client` + `wayland-protocols-wlr`, event-driven on the compositor socket FD (`0%` idle CPU).
  2. Automatic Fallback: Pure-Rust `x11rb` X11 `XFixes` (`SelectionEventMask::SET_SELECTION_OWNER`) blocking on `conn.wait_for_event()` (`0%` idle CPU).
- **Notifications**: Pure-Rust `zbus` speaking `org.freedesktop.Notifications` (`Notify`, `CloseNotification`, and `NotificationClosed` signal listening for user dismiss `reason == 2`).
- **System Tray & Power**: Pure-Rust `ksni` (StatusNotifierItem over D-Bus) + `/sys/class/power_supply/BAT*` battery telemetry.

### 3.3 Android (`android/` — `com.bifrost.app`)
- **Privileged / Root Clipboard Mode (Android 14/15+)**:
  1. **Root `app_process` Binder Daemon (`PrivilegedClipboardMain.kt` + `RootClipboardBridge.kt`)**: Runs `cmd appops set com.bifrost.app READ_CLIPBOARD allow` and spawns ONE persistent event-driven process via `su`: `CLASSPATH=$(pm path com.bifrost.app | cut -d: -f2) app_process /system/bin com.bifrost.app.clipboard.PrivilegedClipboardMain <token>`. Uses reflection on `ServiceManager.getService("clipboard")` -> `IClipboard` to register an `IOnPrimaryClipChangedListener` Binder callback (`0%` idle CPU) and streams clipboard updates over an abstract `LocalSocket` (`bifrost_priv_clip`).
  2. **Built-in LSPosed Hook (`BifrostXposedInit.kt`)**: Compiled against local `:xposed-stub` (`compileOnly(project(":xposed-stub"))`). Hooks `com.android.server.clipboard.ClipboardService` (`clipboardAccessAllowed`) so `com.bifrost.app` can read/write clipboard in background directly via `ClipboardManager` when LSPosed is active.
- **Clean Non-Root Fallback Mode**:
  - Incoming remote clipboard (`Desktop -> Android`) writes natively via `ClipboardManager.setPrimaryClip`.
  - Outgoing clipboard (`Android -> Desktop`) triggers automatically on window focus (`MainActivity.onWindowFocusChanged`), via Quick Settings Tile (`BifrostQuickTileService` + transparent focus trampoline `ClipboardCaptureActivity`), Android Share Sheet (`ShareReceiveActivity` for text/image/files), and Foreground Notification action button.
- **Notification Mirroring**: `BifrostNotificationListenerService` forwards user notifications (`notification_post`) and syncs dismissals bi-directionally (`notification_dismiss` <-> `cancelNotification`).

---

## 4. Locked `bifrost-core` Public Rust API Contract

All Rust workspace crates (`core`, `desktop`, `tests`) MUST adhere strictly to these public module paths and signatures.

### 4.1 `bifrost_core::error`
```rust
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Cryptographic error: {0}")]
    Crypto(String),
    #[error("Authentication failed: {0}")]
    AuthFailed(String),
    #[error("Protocol violation: {0}")]
    ProtocolViolation(String),
    #[error("Payload too large: {size} bytes (max {max})")]
    PayloadTooLarge { size: usize, max: usize },
    #[error("Hash mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("Transfer not found: {0}")]
    TransferNotFound(String),
    #[error("Channel closed")]
    ChannelClosed,
    #[error("Invalid configuration: {0}")]
    InvalidConfig(String),
}
```

### 4.2 `bifrost_core::protocol`
- Constants:
  - `pub const PROTOCOL_VERSION: u32 = 1;`
  - `pub const DEFAULT_PORT: u16 = 9477;`
  - `pub const WS_PATH: &str = "/v1/bifrost";`
  - `pub const FRAME_KIND_CONTROL: u8 = 0x01;`
  - `pub const FRAME_KIND_FILE_CHUNK: u8 = 0x02;`
  - `pub const DEFAULT_CHUNK_SIZE: u32 = 65_536;`
  - `pub const MAX_CHUNK_SIZE: u32 = 262_144;`
  - `pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;`
  - `pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;`
- Types:
  - `HandshakeMessage` (`Hello`, `HelloAck`, `AuthConfirm`)
  - `PlatformKind` (`Windows`, `Linux`, `Android`)
  - `PacketEnvelope` with:
    - `PacketEnvelope::new_broadcast(origin_id: impl Into<String>, lamport_ts: u64, payload: PacketPayload) -> Self`
    - `PacketEnvelope::new_unicast(origin_id: impl Into<String>, target_id: impl Into<String>, lamport_ts: u64, payload: PacketPayload) -> Self`
  - `PacketPayload` (all 11 variants in `docs/PROTOCOL.md`)
  - `FileChunkFrame` (`transfer_id: uuid::Uuid`, `chunk_index: u32`, `chunk_sha256: [u8; 32]`, `data: bytes::Bytes`) with:
    - `FileChunkFrame::encode_body(&self) -> Vec<u8>`
    - `FileChunkFrame::decode_body(body: &[u8]) -> Result<Self, CoreError>`

### 4.3 `bifrost_core::crypto`
- `pub fn derive_psk(pairing_key: &str) -> [u8; 32]`
- `pub fn sha256_bytes(data: &[u8]) -> [u8; 32]`
- `pub fn sha256_hex(data: &[u8]) -> String`
- `pub struct SessionKeys { pub c2s_key: [u8; 32], pub s2c_key: [u8; 32], pub auth_key: [u8; 32] }`
- `pub fn derive_session_keys(ecdh_shared: &[u8; 32], psk: &[u8; 32], client_nonce: &[u8; 32], server_nonce: &[u8; 32]) -> SessionKeys`
- `pub fn compute_transcript_hash(client_id: &str, server_id: &str, client_pub: &[u8; 32], server_pub: &[u8; 32], client_nonce: &[u8; 32], server_nonce: &[u8; 32]) -> [u8; 32]`
- `pub fn compute_auth_tag(auth_key: &[u8; 32], label: &str, transcript: &[u8; 32]) -> [u8; 32]`
- `pub fn verify_auth_tag(auth_key: &[u8; 32], label: &str, transcript: &[u8; 32], expected_tag: &[u8; 32]) -> bool`
- `pub struct FrameCipher` with:
  - `FrameCipher::new_client(keys: &SessionKeys) -> Self`
  - `FrameCipher::new_server(keys: &SessionKeys) -> Self`
  - `seal_frame(&mut self, frame_kind: u8, body: &[u8]) -> Result<Vec<u8>, CoreError>`
  - `open_frame(&mut self, wire_bytes: &[u8]) -> Result<(u8, Vec<u8>), CoreError>`

### 4.4 `bifrost_core::clipboard`
- `pub enum ClipboardMime { PlainText, ImagePng }` (with `as_str(&self) -> &'static str` and `from_mime(s: &str) -> Option<Self>`)
- `pub struct ClipboardPayload { pub mime: ClipboardMime, pub bytes: Vec<u8>, pub sha256_hex: String }`
- `pub struct ClipboardStateEntry { pub sha256: String, pub lamport_ts: u64, pub origin_id: String }`
- `pub fn compute_rgba_pixel_hash(width: u32, height: u32, rgba8: &[u8]) -> String`
- `pub struct ClipboardTracker` with:
  - `ClipboardTracker::new(local_device_id: impl Into<String>) -> Self`
  - `current_lamport(&self) -> u64`
  - `current_state(&self) -> Option<&ClipboardStateEntry>`
  - `tick_lamport(&mut self) -> u64`
  - `observe_remote_lamport(&mut self, remote_ts: u64) -> u64`
  - `register_os_pixel_alias(&mut self, alias_sha256_hex: String)`
  - `on_local_change(&mut self, mime: ClipboardMime, bytes: Vec<u8>) -> Option<(u64, PacketPayload)>`
  - `on_local_change_with_alias(&mut self, mime: ClipboardMime, bytes: Vec<u8>, pixel_alias_hash: Option<&str>) -> Option<(u64, PacketPayload)>`
  - `on_remote_update(&mut self, origin_id: &str, remote_lamport_ts: u64, payload: &PacketPayload) -> Result<Option<ClipboardPayload>, CoreError>`

### 4.5 `bifrost_core::transfer`
- `pub struct TransferProgress { pub transfer_id: String, pub file_name: String, pub received_bytes: u64, pub total_bytes: u64 }`
- `pub struct CompletedFile { pub transfer_id: String, pub origin_id: String, pub final_path: PathBuf, pub file_name: String, pub total_bytes: u64, pub sha256_hex: String }`
- `pub fn sanitize_filename(raw: &str, fallback_id: &str) -> String`
- `pub async fn prepare_file_offer(path: &Path, chunk_size: u32) -> Result<(uuid::Uuid, PacketPayload), CoreError>`
- `pub struct IncomingTransferManager` with:
  - `IncomingTransferManager::new(download_dir: PathBuf, max_file_bytes: u64) -> Self`
  - `handle_offer(&mut self, origin_id: &str, offer: &PacketPayload) -> Result<(), CoreError>`
  - `handle_chunk(&mut self, chunk: FileChunkFrame) -> Result<TransferProgress, CoreError>`
  - `handle_complete(&mut self, transfer_id: &str) -> Result<CompletedFile, CoreError>`
  - `handle_cancel(&mut self, transfer_id: &str) -> Result<(), CoreError>`

### 4.6 `bifrost_core::mesh`
- `pub struct MeshNodeConfig` (`device_id`, `device_name`, `platform`, `app_version`, `pairing_key`, `listen_addr: Option<SocketAddr>`, `peer_urls: Vec<String>`, `download_dir: PathBuf`, `heartbeat_interval: Duration`, `clipboard_mode: String`)
- `pub struct PeerInfo` (`device_id`, `device_name`, `platform`, `app_version`, `battery_percent`, `is_charging`, `screen_on`, `clipboard_mode`, `sync_paused`)
- `pub enum MeshEvent` (`PeerConnected`, `PeerPresenceUpdated`, `PeerDisconnected`, `ClipboardReceived`, `FileProgress`, `FileReceived`, `FileAckReceived`, `NotificationPosted`, `NotificationDismissed`)
- `pub struct MeshNode` with `pub async fn start(config: MeshNodeConfig) -> Result<(MeshNodeHandle, tokio::sync::broadcast::Receiver<MeshEvent>), CoreError>`
- `#[derive(Clone)] pub struct MeshNodeHandle` with:
  - `local_listen_addr(&self) -> Option<SocketAddr>`
  - `device_id(&self) -> &str`
  - `current_lamport(&self) -> u64`
  - `connected_peers(&self) -> Vec<PeerInfo>`
  - `set_sync_paused(&self, paused: bool) -> Result<(), CoreError>`
  - `is_sync_paused(&self) -> bool`
  - `update_local_battery(&self, battery_percent: Option<u8>, is_charging: Option<bool>, screen_on: bool) -> Result<(), CoreError>`
  - `publish_local_clipboard(&self, mime: ClipboardMime, bytes: Vec<u8>) -> Result<bool, CoreError>`
  - `publish_local_clipboard_with_alias(&self, mime: ClipboardMime, bytes: Vec<u8>, pixel_alias_hash: Option<String>) -> Result<bool, CoreError>`
  - `register_clipboard_alias_hash(&self, alias_sha256_hex: String)`
  - `send_file(&self, file_path: PathBuf, target_device_id: Option<String>) -> Result<String, CoreError>`
  - `send_file_with_name(&self, file_path: PathBuf, override_file_name: Option<String>, target_device_id: Option<String>) -> Result<String, CoreError>`
  - `post_notification(&self, notif_key: String, app_package: String, app_name: String, title: String, body: String, ongoing: bool, dismissible: bool) -> Result<(), CoreError>`
  - `dismiss_notification(&self, notif_key: String) -> Result<(), CoreError>`
  - `shutdown(&self)`
