# Bifrost v1

**Bifrost** is a lightweight, zero-polling, ultra-low-battery, multi-device interconnectivity suite for **Windows**, **Linux (Wayland/X11)**, and **Android** — built to replace bloated, polling-heavy tools with an event-driven encrypted mesh/relay system.

---

## Key Architecture & Features

- **Encrypted WebSocket Mesh & Multi-Hop Relay (3+ Simultaneous Devices)**
  - Mutual ephemeral **X25519 + Pre-Shared Key (PSK) + RFC 5869 HKDF-SHA256 + directional AES-256-GCM** transport over WebSocket (`ws://<host>:9477/v1/bifrost`) with strict monotonic 64-bit sequence counters and AAD authentication (`docs/PROTOCOL.md`).
  - Explicit LAN and Tailscale/VPN peering (`peer_urls`) with **zero mDNS/SSDP broadcast spam** and exponential backoff reconnect (`1s..60s` desktop, `2s..120s` network-gated Android).
  - Any desktop daemon can act simultaneously as a Hub/Relay and Peer, forwarding control packets (`hop_count < max_hops`) with a `4,096`-entry `msg_id` dedup ring and relaying binary file chunks in **`O(1)` RAM**.
- **Zero-Polling Native OS Hooks (`0%` Idle CPU)**
  - **Windows**: Dedicated `HWND_MESSAGE` window using `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`), native WinRT Toast notifications with bi-directional dismiss sync (plus `Shell_NotifyIconW` fallback), pure Win32 System Tray UI with native `GetOpenFileNameW` file picker, and `GetSystemPowerStatus` battery telemetry.
  - **Linux**: Native Wayland `zwlr_data_control_manager_v1` (`wayland-client` + `wayland-protocols-wlr`) with automatic pure-Rust X11 `XFixes` (`x11rb`) fallback, native D-Bus `org.freedesktop.Notifications` (`zbus`) with `NotificationClosed` dismiss sync, `ksni` StatusNotifierItem tray, and `/sys/class/power_supply` battery telemetry.
  - **Android (Kotlin + Jetpack Compose)**: Single persistent `BifrostForegroundService` (`connectedDevice|dataSync`) with adaptive keepalive (`60s` screen-on / `120s` screen-off), dynamic unregistering of `ACTION_BATTERY_CHANGED` while screen is OFF (Doze-friendly), `BifrostNotificationListenerService`, and dual-mode **Privileged/Root + Non-Root** clipboard engines.
- **Strict 3-Layer Clipboard Loop Prevention**
  - Bi-directional **UTF-8 text** and **PNG image** sync (up to `8 MiB`).
  - Prevents infinite sync loops via **SHA-256 payload hashing**, **decoded RGBA8 pixel alias hashing** (eliminating OS PNG re-encoding echo loops), a 5-second echo suppression window, and deterministic **`(lamport_ts, origin_id)` total-order conflict resolution**.
- **Chunked, Hash-Verified Streaming File Drop**
  - Streams files in `64 KiB` binary frames (`0x02`) directly to `<downloads>/<sanitized>.<transfer_id>.bifrost.part` in constant RAM, verifying per-chunk and full-file SHA-256 before atomic rename (with path-traversal sanitization and `0-byte` file support).
- **Android-to-Desktop Notification Mirroring & Live Presence**
  - Mirrors Android notifications to all connected desktops with **bi-directional dismiss sync**, plus live device presence & battery/charging indicators in the desktop tray and Android app.

---

## Repository Layout

```text
bifrost/
├── Cargo.toml            # Rust workspace root (`core`, `desktop`, `tests`)
├── docs/
│   ├── ARCHITECTURE.md   # System architecture & locked `bifrost-core` Rust API
│   └── PROTOCOL.md       # Byte-exact wire protocol & Section 7 crypto test vector
├── core/                 # `bifrost-core`: crypto, protocol, dedup, transfer, mesh
├── desktop/              # `bifrost-desktop`: Windows + Linux daemon & system tray
├── tests/                # `bifrost-tests`: 3+ node real-socket integration suite
├── android/              # Kotlin + Jetpack Compose app (`com.bifrost.app`) + `:xposed-stub`
└── scripts/              # Windows/Linux installers, systemd unit, build helpers
```

---

## Building & Testing

### Desktop (Windows & Linux — Rust)
Requires Rust stable (`1.80+`, MSVC Build Tools on Windows).

```bash
# Check entire workspace (core, desktop, tests)
cargo check --workspace --all-targets

# Run all unit tests + live 3+ node multi-device mesh integration tests
cargo test --workspace

# Build release desktop binary
cargo build --release -p bifrost-desktop
```

Or use the cross-platform helpers:
- **Windows**: `.\scripts\build-all.ps1`
- **Linux**: `./scripts/build-all.sh`

### Android (Kotlin + Jetpack Compose)
Requires JDK 17/21 and Android SDK (`compileSdk = 35`).

```bash
cd android
# Run JUnit crypto, protocol, and clipboard state-machine unit tests
./gradlew testDebugUnitTest

# Build debug APK (outputs to android/app/build/outputs/apk/debug/app-debug.apk)
./gradlew assembleDebug

# Run Android Lint verification
./gradlew lintDebug
```

---

## Installation & Configuration

### Windows
```powershell
# Builds release binary, installs to %LOCALAPPDATA%\Bifrost, generates %APPDATA%\Bifrost\bifrost.toml,
# registers HKCU logon autorun and WinRT AUMID (Bifrost.Desktop) for native toast notifications.
.\scripts\windows\install-windows.ps1

# Uninstall (add -PurgeConfig to also delete %APPDATA%\Bifrost)
.\scripts\windows\uninstall-windows.ps1
```

### Linux (systemd User Service)
```bash
# Builds release binary, installs ~/.local/bin/bifrost-desktop, creates ~/.config/bifrost/bifrost.toml,
# installs and enables ~/.config/systemd/user/bifrost.service.
./scripts/linux/install-linux.sh
```

### Pairing 3+ Devices (LAN & Tailscale/VPN)
1. Generate a shared 64-character hex pairing key on any desktop:
   ```bash
   bifrost-desktop --generate-key
   ```
2. Configure `bifrost.toml` on each desktop (`%APPDATA%\Bifrost\bifrost.toml` on Windows, `~/.config/bifrost/bifrost.toml` on Linux):
   ```toml
   device_id = "dev-win-hub"
   device_name = "Workstation"
   pairing_key = "<paste-64-hex-pairing-key>"
   listen_addr = "0.0.0.0:9477"
   download_dir = "C:\\Users\\you\\Downloads\\Bifrost"
   heartbeat_secs = 60
   enable_notifications = true
   enable_tray = true

   # Explicit LAN and/or Tailscale peer endpoints (zero mDNS spam):
   peer_urls = [
     "ws://100.64.0.12:9477/v1/bifrost",
     "ws://192.168.1.42:9477/v1/bifrost",
   ]
   ```
3. On a second desktop (e.g. Linux laptop), set a unique `device_id`, the **same `pairing_key`**, and point `peer_urls` to the Windows hub's LAN and Tailscale IPs (`ws://<ip>:9477/v1/bifrost`).
4. On Android, open **Bifrost -> Pairing**, enter the same `pairing_key`, add both your LAN and Tailscale hub WebSocket URLs (Bifrost fails over automatically across endpoints), and tap **Save & Connect**.

---

## Android 14/15+ Setup Guide

### 1. Privileged / Root Clipboard Mode (Invisible Background Sync on Android 14+)
Android 10–15 restricts non-foreground apps from reading the system clipboard. Bifrost supports **two zero-polling privileged backends** in **Setup -> Clipboard Mode**:

- **Option A — Root (`su` + `app_process` Binder Daemon) [Magisk / KernelSU / APatch]**:
  1. Select **Auto** or **Privileged Root (`su` + `app_process`)** in the **Setup** tab.
  2. Grant superuser access when prompted.
  3. Bifrost runs `cmd appops set com.bifrost.app READ_CLIPBOARD allow` and starts a single persistent, zero-polling `app_process` helper (`com.bifrost.app.clipboard.PrivilegedClipboardMain`) that attaches an `IOnPrimaryClipChangedListener` Binder callback directly to `IClipboard` and streams clipboard events over an abstract `LocalSocket` (`bifrost_priv_clip`).
- **Option B — Built-in LSPosed / Xposed Module**:
  1. Enable **Bifrost** inside **LSPosed Manager** with scope **`System Framework` (`android`)**.
  2. Reboot the device.
  3. Bifrost's built-in hook (`com.bifrost.app.clipboard.xposed.BifrostXposedInit`) whitelists `com.bifrost.app` inside `ClipboardService.clipboardAccessAllowed`, allowing native background `ClipboardManager` sync without spawning a root helper process.

### 2. Clean Non-Root Fallback Mode
Even without root or LSPosed:
- **Desktop -> Android** clipboard sync works **automatically in the background** via `ClipboardManager.setPrimaryClip`.
- **Android -> Desktop** clipboard sync works via 4 zero-friction triggers:
  1. **Automatic Window Focus Sync** whenever Bifrost is opened.
  2. **Quick Settings Tile** (`Push to Bifrost`) — add the tile to Android's notification shade for 1-tap background capture via a transparent focus trampoline.
  3. **Foreground Notification Action** (`Sync Clipboard` button).
  4. **Android Share Sheet** (`Share -> Bifrost`) for text, images, and file drops.

### 3. Notification Mirroring & Battery Optimization
In the **Setup** tab:
1. Tap **Notification Access** and enable **Bifrost Notification Mirror** (required for Android-to-Desktop notification mirroring and remote dismissal).
2. Tap **Unrestricted Battery** so Android does not kill the single persistent `BifrostForegroundService` during long idle sessions (Bifrost automatically drops to a 120s heartbeat and unregisters battery broadcasts whenever the screen is OFF).
