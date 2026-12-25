# Bifrost v2 — Project Context & Handoff Guide

> **Purpose:** Single-file onboarding map for future AI/developer sessions working in `g:\Antigravity Projects\bifrost`. Read this first instead of scanning the whole repository.

---

## 1. Operating Rules & Environment

- **Repo Root:** `g:\Antigravity Projects\bifrost` (Windows 11, PowerShell 5.1 — no `&&`/`||`, use `;` + `$LASTEXITCODE`).
- **Git Policy:** Local commits ONLY on `main` (0 remotes configured). **NEVER** `git push`, add remotes, or modify global git config.
- **Safety:** Only modify/delete files inside the project root (except user-approved install runs via `scripts/windows/install-windows.ps1`).
- **Sandboxed Toolchain Wrappers (ALWAYS USE THESE):**
  - **Rust** (`rustc 1.100.1`, MSVC via `vcvars64.bat`, cached crates in `.toolchain\cargo`):
    ```powershell
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" check --workspace --all-targets
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" test --workspace
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" build --release -p bifrost-desktop
    ```
    *Note:* `cargo test --workspace` binds loopback TCP sockets and requires `BypassSandbox: true` on Windows; `cargo check` and `cargo build` run cleanly inside the sandbox.
  - **Desktop Frontend (`desktop/ui`):**
    ```powershell
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-npm.ps1" --prefix "desktop\ui" test
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-npm.ps1" --prefix "desktop\ui" run build
    ```
  - **Android Gradle** (`JAVA_HOME = G:\Program Files\Android\Android Studio\jbr`, `ANDROID_HOME = G:\AppData\Local\Android\SDK`, cache in `.toolchain\gradle`):
    ```powershell
    powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-gradle.ps1" testDebugUnitTest assembleDebug
    ```
    *Note:* Gradle forks a single-use loopback daemon (`-Xmx2048m`) and requires `BypassSandbox: true` on Windows.
- **Rust 1.100.1 Gotchas:**
  - `float_literal_f32_fallback` warns on `Stroke::new(1.0, ...)` — always use `1.0_f32`.
  - Keep `Cargo.toml` free of unused dependencies and dead code (`cargo check --workspace --all-targets` currently passes with **0 warnings**).

---

## 2. Repository Map

| Path | Role | Key Files |
|---|---|---|
| `Cargo.toml` | Rust workspace root (`core`, `desktop`, `tests`) | Uses `tauri 2` (`custom-protocol`) for `bifrost-desktop` on OS built-in WebView (Edge WebView2 / WebKitGTK). |
| `docs/` | Architecture, wire protocol, and handoff | `ARCHITECTURE.md`, `PROTOCOL.md` (locked v2 byte-exact contract), `HANDOFF.md` (this file). |
| `core/` | Shared Rust library (`bifrost-core`) | `protocol.rs` (21 payloads, QR URI, transport classification), `crypto.rs` (X25519+PSK+HKDF-SHA256, directional AES-256-GCM), `clipboard.rs` (SHA-256 + Lamport + origin dedup, 16 MiB cap), `transfer.rs` (64 KiB streaming chunked file drop), `mesh.rs` (multi-device hub/relay router, Ping/Pong dead-peer detection, offline replay queue). |
| `desktop/` | Windows + Linux daemon & Tauri v2 OS-WebView GUI (`bifrost-desktop`) | `main.rs` (Windows GUI subsystem + `AttachConsole` for CLI flags + Tokio daemon thread), `tauri_gui.rs` (Tauri v2 IPC bridge, destroy-on-close WebView lifecycle, Rust SVG QR, binary frame responses), `ui/` (lightweight React 18 + TypeScript + Tailwind 3.4 6-view Obsidian Glass frontend embedded into binary via `tauri.conf.json`), `state.rs` (`AppSharedState`, zero-copy `EncodedVideoFrame`, `window_open`-gated push events), `config.rs`, `logging.rs` (rotating file log `%LOCALAPPDATA%\bifrost\bifrost.log`), `e2e_control.rs`, `platform/windows.rs` (Win32 `AddClipboardFormatListener`, tray icon, WinRT Toast + SMTC), `platform/linux.rs` (Wayland `wlr-data-control`/X11 `XFixes`, D-Bus notify, MPRIS, `ksni` tray). |
| `android/` | Kotlin + Jetpack Compose Android app (`com.bifrost.app`) | `service/BifrostForegroundService.kt` (single battery-optimized `LifecycleService`), `service/BifrostWebSocketClient.kt` (OkHttp + X25519/AES-GCM + LAN/Tailscale racing + NetworkCallback), `service/BifrostRepository.kt` (DataStore + `StateFlow`s), `service/BifrostNotificationListenerService.kt`, `service/RingAlertManager.kt`, `clipboard/` (LSPosed -> Root `su`+`app_process` -> Fallback + `ScreenshotObserver` for HyperOS), `media/` (`ScreenMirrorStreamer`, `RemoteInputInjector`, `RemoteCameraController`, `BifrostInputAccessibilityService`), `ui/` (`BifrostApp.kt`, `MeshTab.kt`, `PairingTab.kt`, `SetupTab.kt`, `QrScannerDialog.kt`). |
| `tests/` | Multi-node Rust integration suite (`bifrost-tests`) | `tests/multi_node_mesh.rs` (12 integration tests covering 3-node mesh, text/PNG/12 MiB clipboard, zero loops, chunked file relay, v2 streaming/media/call/ring/URL/QR/reconnect). |
| `scripts/` | Installers & E2E runner | `scripts/windows/install-windows.ps1` (installs to `%LOCALAPPDATA%\Bifrost\bifrost-desktop.exe`, registers HKCU Run `--minimized` + AUMID), `scripts/linux/`, `scripts/test-e2e-emulator.ps1`. |

---

## 3. Wire Protocol & Architecture Summary (`docs/PROTOCOL.md`)

- **Transport:** WebSocket (`/v1/bifrost`, `/v2/bifrost`, or `/`), default port `9477`. Explicit LAN + Tailscale URLs (zero mDNS spam).
- **Handshake (3-step JSON Text frames):** `hello` -> `hello_ack` -> `auth_confirm` using ephemeral X25519 + 32-byte PSK + HKDF-SHA256 + HMAC transcript tags. Post-handshake Text frames are forbidden (close `4002`).
- **Encrypted Binary Framing (AES-256-GCM with directional strict monotonic `u64` seq):**
  - `0x01`: Control envelope (`PacketEnvelope` JSON — 21 payload variants)
  - `0x02`: File chunk (`FileChunkFrame`, 64 KiB chunks, SHA-256 verified)
  - `0x03`: Screen mirror frame (`VideoStreamFrame`, JPEG)
  - `0x04`: Remote camera frame (`VideoStreamFrame`, JPEG)
- **Clipboard Dedup & Loop Prevention:** SHA-256 content hash + RGBA pixel-alias hash (for Windows `CF_DIB` re-encoding) + Lamport timestamp + origin `device_id`. Default max payload: **16 MiB** (configurable 1..=32 MiB).
- **Reliability & Timeouts:**
  - Dual-path LAN-first racing (`TAILSCALE_STAGGER = 750ms`).
  - Heartbeat: `20s` screen-on / `60s` screen-off on Android, `20s` default (or `heartbeat_secs` from `bifrost.toml`) on Desktop; `15s` pong/activity timeout; OkHttp `.pingInterval(25s)` answered by `tokio-tungstenite` `WsPong`.
  - Outbound replay buffer: 64 envelopes (30s TTL) + automatic `StateSyncRequest` on reconnect.
  - Same-direction reconnects in `core/src/mesh.rs` atomically replace `router.direct_peers` **before** closing the superseded socket so the peer never drops to 0 devices online during handoff.

---

## 4. Key Bugs Already Solved (Do Not Regress!)

1. **Windows Console Window Eliminated:**
   - `desktop/src/main.rs` uses `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` + `AttachConsole(ATTACH_PARENT_PROCESS)` when CLI flags (`--help`, `--init-config`, `--generate-key`, `--headless`) are passed.
   - Always verify release binary PE header `SUBSYSTEM == 2` (`WINDOWS_GUI`).
   - All `tracing` logs go to `%LOCALAPPDATA%\bifrost\bifrost.log` (rotating).

2. **Windows Black Flickering / Tearing Fixed (`d2077d7`):**
   - Switched `eframe` from `glow` (OpenGL) to `wgpu` (`DX12 | VULKAN` on Windows, `VULKAN | GL` on Linux) with `PresentMode::AutoVsync`.
   - `AppSharedState::request_repaint()` is gated on `gui_visible` (0 Hz idle when hidden to tray), transfer progress repaints throttled to 80 ms, and `BifrostApp::update()` schedules a 1 Hz housekeeping repaint only while visible.

3. **Windows Startup Blank Rectangle & Unresponsive Tray Icon Fixed (`aba30ba`, `2a70a74`):**
   - **`eframe 0.29.1` quirk:** `EpiIntegration::post_rendering()` unconditionally calls `window.set_visible(true)` at the end of Frame 1 right *before* `handle_viewport_output`. Returning early from Frame 1 without painting popped up a blank `#0D0F14` window.
   - **Fix:** `BifrostApp::pending_initial_hide` emits `ViewportCommand::Visible(false)` *inside* Frame 1's `update()` (so `handle_viewport_output` hides it right after `post_rendering`) AND still renders Frame 1's UI.
   - **Hidden HWND wake quirk:** On Windows, `egui::Context::request_repaint()` does not wake a hidden Win32 window. `BifrostApp` caches its own `HWND` (`find_own_gui_hwnd()`), and `AppSharedState::toggle_window()` / `request_quit()` directly call Win32 `ShowWindow(SW_SHOW | SW_RESTORE)` + `SetForegroundWindow` + `InvalidateRect` (or `SW_HIDE` / `PostMessageW(WM_CLOSE)`) before sending `ViewportCommand` + `request_repaint()`.
   - Tray left-click in `desktop/src/platform/windows.rs` handles `WM_LBUTTONUP` only (avoiding 3x toggles on double-click).

4. **Android Flashlight Locked While in Bifrost Fixed (`18b3608`):**
   - `QrScannerDialog.kt` previously bound `CameraSelector.DEFAULT_BACK_CAMERA` to `MainActivity`'s lifecycle without calling `unbindAll()` on dismiss/dispose.
   - **Fix:** `QrScannerDialog.kt` now guards async binding with `isDisposed`, unbinds on scan success, and calls `cameraProvider.unbindAll()` + `executor.shutdownNow()` in `DisposableEffect(lifecycleOwner)`. `RemoteCameraController.kt` also checks `activeSessionId == uuid` in its async provider listener and `BifrostForegroundService.kt` stops remote camera preview on WebSocket disconnect.

5. **Android ↔ Desktop Connection Flapping Fixed (`d2077d7`, `18b3608`):**
   - **Post-handshake `seq=1` drop race:** `BifrostWebSocketClient.kt` now installs `(activeSocketGen, activeWebSocket, activeCipher)` under `txLock` **before** sending `AuthConfirm`, preventing early server `PresenceUpdate` (`seq=1`) frames from being dropped and desyncing `FrameCipher` (`4002` loop).
   - **`onCapabilitiesChanged` Tailscale drop loop:** Tracked `lastWifiUpgradeAttemptNetwork` so RSSI/bandwidth updates on a Wi-Fi network where LAN is unreachable never repeatedly kill a healthy Tailscale link.
   - **Duplicate `start()` calls:** Serialized `onCreate()` + `onStartCommand(ACTION_START / ACTION_RECONNECT)` via `scheduleConnect()` in `BifrostForegroundService.kt` and `lifecycleLock` + idempotent `start(..., forceReconnect)` in `BifrostWebSocketClient.kt`.
   - **Stale socket UI flashes:** Monotonic `socketGenSeq` / `activeSocketGen` ensures superseded sockets' `onClosed`/`onFailure` never flip `ConnectionState` to `Disconnected`.

---

## 5. Current Verification & Installed State

- **Latest Commit:** `2a70a74` on `main` (clean except untracked `.agents/`).
- **Test Status (all passing):**
  - `cargo check --workspace --all-targets`: 0 errors, 0 warnings.
  - `cargo test --workspace`: 57/57 passed (`27` core + `18` desktop + `12` multi-node integration).
  - `desktop/ui` Vitest: 4/4 passed; Vite production bundle ~72 KB gzipped.
  - `cargo build --release -p bifrost-desktop`: `target\release\bifrost-desktop.exe` (14.21 MB, `SUBSYSTEM=2`, Tauri v2 OS WebView2, 0 MB WebView RAM when minimized to tray).
  - `./gradlew --no-daemon testDebugUnitTest assembleDebug`: `BUILD SUCCESSFUL`, APK at `android/app/build/outputs/apk/debug/app-debug.apk`.
- **Installed Desktop Binary:** `%LOCALAPPDATA%\Bifrost\bifrost-desktop.exe` (installed via `.\scripts\windows\install-windows.ps1 -SkipBuild`), config at `%APPDATA%\Bifrost\bifrost.toml`, logs at `%LOCALAPPDATA%\bifrost\bifrost.log`.

---

## 6. Commit History Reference

```text
2a70a74 fix(desktop): prevent eframe first-frame post_rendering blank window on --minimized
aba30ba fix(desktop): fix Windows startup black rectangle and hidden-window tray toggle
18b3608 fix(android,core): release CameraX on close and stop WebSocket seq-race/Wi-Fi flapping
d2077d7 fix(v2): switch desktop GUI to wgpu AutoVsync, stop connection flapping, and polish UI
da53948 feat(v2): complete Bifrost v2 GUI, HyperConnect suite, and verified emulator E2E
db543e4 test(e2e): expand v2 multi-node integration suite and add live Android emulator E2E runner
742bd56 feat(android): add HyperConnect v2 mirroring, CameraX, QR scanner, screenshot auto-sync, and E2E hooks
dcaaefa feat(desktop): add silent Windows GUI daemon, egui 6-view dashboard, SMTC/MPRIS, and E2E control
abb54e6 feat(core): upgrade to Bifrost v2 protocol, streaming frames, and fast failover
742bd2e docs(v2): lock Bifrost v2 protocol, streaming frames, and GUI contracts
3302bda feat: complete v1 multi-device Bifrost suite with verified tests
```
