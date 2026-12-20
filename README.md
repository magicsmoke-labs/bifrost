# Bifrost v2

**Bifrost v2** is a lightweight, zero-polling, ultra-low-battery, Xiaomi HyperConnect-class cross-OS interconnectivity suite for **Windows**, **Linux (Wayland/X11)**, and **Android** — combining a native dark-mode Rust GUI (`eframe`/`egui`), a silent zero-console background daemon, bulletproof LAN/Tailscale failover, and full cross-device screen mirroring, camera, media, call, clipboard, notification, and file-drop parity.

---

## What's New in v2

- **True Zero-Console Background Daemon (Windows & Linux)**
  - Compiled on Windows with `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (verified PE subsystem `2` / `WINDOWS_GUI`) — spawns **zero** `cmd`/`conhost` window on launch or logon autostart.
  - CLI invocations (`--generate-key`, `--init-config`, `--help`, `--version`, `--headless`) automatically attach to the parent console (`AttachConsole(ATTACH_PARENT_PROCESS)`) while preserving redirected pipes.
  - All `tracing` logs rotate cleanly on disk (`%LOCALAPPDATA%\bifrost\bifrost.log` on Windows, `~/.local/state/bifrost/bifrost.log` on Linux; `5 MiB` rotation).
  - Closing the desktop GUI hides it to the system tray (`0%` idle CPU/GPU). Only clicking **Quit Bifrost** in the tray menu exits the daemon.
- **Native Dark-Mode Desktop GUI (`eframe` / `egui` — 6 Built-In Views)**
  - Left-clicking the system tray icon toggles the dashboard open/hidden (`--minimized` starts hidden in tray; `--headless` runs daemon-only):
  1. **Mesh Hub (Devices)**: Live peer cards with OS, battery %, charging state, **LAN vs Tailscale** transport pill, live RTT (`ms`), and quick actions (**Mirror Screen**, **Send File**, **Remote Camera**, **Find / Ring Device**, **Open URL**).
  2. **Clipboard Hub**: Bidirectional UTF-8 text & PNG image thumbnail history (up to 50 items) with 1-click Re-Copy, Clear, and Pause Sync.
  3. **File Transfer**: Native window drag-and-drop onto the GUI, peer selector / broadcast, live progress bars with `MB/s` speed, Cancel, transfer history, and **Open Downloads Folder**.
  4. **Screen Mirroring (Home Screen+) & Remote Camera**: Resizable interactive canvas decoding live `0x03`/`0x04` binary JPEG/PNG frames with mouse click/drag-to-touch (`tap`/`swipe`), scroll wheel, keyboard text input, quick nav bar (**Back**, **Home**, **Recents**, **Lock/Unlock**, FPS/Quality selector), plus **Remote Camera** front/rear toggle and 1-click **Capture Photo to PC**.
  5. **Notifications, Calls & Media**: Mirrored Android notifications with **Dismiss** and inline **Quick Reply**, incoming/active call banner (**Mute Ring / Decline / Dismiss**), and bidirectional **Media Session** controller (Windows SMTC / Linux MPRIS D-Bus).
  6. **Settings & QR Pairing**: Crisp vector-rendered scannable **QR code** encoding the desktop's auto-detected LAN + Tailscale `ws://` endpoints and PSK (`QrPairingPayload`), plus settings for Max Clipboard Size (default `16 MiB`), Autostart, Download Directory, and Peer URLs.
- **Bulletproof Connection Reliability**
  - **Dual-Path LAN / Tailscale Racing**: Automatically prefers LAN (`0ms`) over Tailscale (`300ms` stagger) for high-bandwidth streams and fails over seamlessly when off-LAN.
  - **Fast Dead-Peer Detection**: TCP `SO_KEEPALIVE` + `TCP_NODELAY`, `15s` active / `60s` idle `Ping`/`Pong` with a strict **`5s` pong timeout**, and live `rtt_ms` telemetry.
  - **Zero-Loss Outbound Queue & Instant Resync**: Buffers up to `64` control/clipboard envelopes during brief drops, reconnects with jittered exponential backoff (`250ms..5s` cap), and reconciles state automatically via `state_sync_request`.
  - **Android Network Transition Resilience**: `ConnectivityManager.NetworkCallback` re-evaluates endpoints immediately on Wi-Fi/5G switches without waking during Doze.
- **HyperConnect Feature Parity on Android (`com.bifrost.app`)**
  - **16 MiB Image Clipboard & HyperOS Screenshot Auto-Sync**: Resolves `content://` `image/*` URIs to PNG bytes (up to `16 MiB`) and watches `MediaStore.Images.Media.EXTERNAL_CONTENT_URI` (`Screenshots/`, enabled by default) to auto-sync HyperOS screenshots to desktops with SHA-256 deduplication.
  - **Screen Mirroring & Remote Input**: `MediaProjection` `VirtualDisplay` adaptive JPEG streamer (plus Root `su` `screencap` fallback) and Root `su` `input` / optional `BifrostInputAccessibilityService` gesture injector.
  - **Cross-Device CameraX**: Live camera preview (`0x04`) + 1-click photo capture to desktop clipboard & Downloads.
  - **QR Code Pairing Scanner**: Built-in CameraX + pure-Java ZXing QR scanner in the **Pairing** tab — scan the desktop QR to pair in one step.
  - **Find My Device (Ring)**, **URL Handoff** (`http://`/`https://` validated), **Notification Quick-Reply**, **MediaSession**, and **Call State** mirroring.

---

## Repository Layout

```text
bifrost/
├── Cargo.toml            # Rust workspace root (`core`, `desktop`, `tests`)
├── docs/
│   ├── ARCHITECTURE.md   # v2 architecture, GUI design, & locked `bifrost-core` API
│   └── PROTOCOL.md       # Byte-exact v2 wire protocol, 0x03/0x04 frames, QR schema & vectors
├── core/                 # `bifrost-core`: crypto, v2 protocol, dedup, transfer, mesh/relay
├── desktop/              # `bifrost-desktop`: silent Windows/Linux daemon, egui GUI, SMTC/MPRIS
├── tests/                # `bifrost-tests`: 12 real-socket multi-node integration tests
├── android/              # Kotlin + Jetpack Compose app (`com.bifrost.app`) + `:xposed-stub`
└── scripts/              # Windows/Linux installers, systemd unit, build helpers, Emulator E2E runner
```

---

## Building, Testing & Live Emulator E2E

### Desktop (Windows & Linux — Rust)
```bash
# Check entire workspace (0 warnings)
cargo check --workspace --all-targets

# Run all unit tests + 12 live 3+ node mesh integration tests
cargo test --workspace

# Build silent release desktop binary (WINDOWS_GUI subsystem on Windows)
cargo build --release -p bifrost-desktop
```

### Android (Kotlin + Jetpack Compose)
```bash
cd android
# Run JUnit crypto, protocol v2, QR, and clipboard unit tests
./gradlew --no-daemon testDebugUnitTest

# Build debug APK (android/app/build/outputs/apk/debug/app-debug.apk) and verify lint
./gradlew --no-daemon assembleDebug lintDebug
```

### Live Android Studio Emulator End-to-End Test (Windows)
```powershell
# Verifies WINDOWS_GUI PE subsystem, boots an available Android AVD headless, installs app-debug.apk,
# forwards tcp:9477 via adb reverse, and verifies live encrypted handshake, bidirectional text+PNG clipboard,
# bidirectional 300 KiB SHA-256 file drops, forced disconnect/reconnect recovery, RingDevice, and OpenUrl.
.\scripts\test-e2e-emulator.ps1
```

---

## Installation & Quick-Start Pairing

### Windows
```powershell
# Builds release bifrost-desktop.exe, installs to %LOCALAPPDATA%\Bifrost, initializes %APPDATA%\Bifrost\bifrost.toml,
# registers silent HKCU logon autostart (--minimized), and registers WinRT Toast AUMID (Bifrost.Desktop).
.\scripts\windows\install-windows.ps1

# Uninstall (add -PurgeConfig to also remove %APPDATA%\Bifrost)
.\scripts\windows\uninstall-windows.ps1
```

### Linux (systemd User Service)
```bash
./scripts/linux/install-linux.sh
```

### 1-Scan QR Pairing (Desktop <-> Android)
1. Left-click the **Bifrost** system tray icon on Windows or Linux to open the dashboard.
2. Open **Settings & QR Pairing** — Bifrost automatically lists your LAN and Tailscale `ws://<ip>:9477/v1/bifrost` endpoints and renders a scannable QR code.
3. On Android, open **Bifrost -> Pairing -> Scan Desktop QR**, point at the QR code, and tap **Save & Connect**.

### GUI & Tray Shortcuts
- **Left-click Tray Icon**: Toggle Bifrost dashboard visible / hidden.
- **Close Window (`X`)**: Hides dashboard to tray (`0%` idle GPU/CPU); daemon keeps syncing.
- **Drag & Drop Files**: Drop any file directly onto the **File Transfer** view to stream it to the selected peer or all devices.
- **Right-click Tray -> Quit Bifrost**: Gracefully shuts down the daemon.

---

## Android 14/15/16+ Setup Guide

- **Privileged / Root Clipboard Mode (`Setup -> Clipboard Mode`)**:
  - **Root (`su` + `app_process` Binder Daemon)** [Magisk / KernelSU / APatch]: Grants `READ_CLIPBOARD` appops and runs a single zero-polling `IClipboard` Binder listener over `LocalSocket("bifrost_priv_clip")`, plus enables root `input` injection for Screen Mirroring.
  - **Built-in LSPosed Module**: Enable **Bifrost** in LSPosed Manager with scope **`System Framework` (`android`)** and reboot.
- **Non-Root Fallback Mode**: Background Desktop->Android clipboard writes work natively; Android->Desktop syncs via window focus, the **Push to Bifrost** Quick Settings Tile, Foreground Notification action, **Share -> Bifrost**, and automatic **HyperOS Screenshot Auto-Sync** (`MediaStore` observer).
- **Optional Permissions (`Setup` tab)**: Grant **Notification Access** (notification mirroring, quick-reply, media & call sync), **Unrestricted Battery**, **Accessibility Service** (non-root Screen Mirror remote touch), and **Camera** (QR scanner & Remote Camera).
