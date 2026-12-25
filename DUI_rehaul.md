# Bifrost Desktop UI Overhaul (`DUI_rehaul.md`)

> **Scope:** Full refactor of the **desktop application (`desktop/`)** from `eframe`/`egui`/`wgpu` to **Tauri v2** + a lightweight **React 18 + TypeScript + Tailwind CSS** frontend running on the **OS built-in WebView** (Microsoft Edge WebView2 on Windows 11, WebKitGTK on Linux — zero bundled Chromium), while keeping `bifrost-core`, `android/`, and `tests/` completely untouched and 100% protocol-compatible.

---

## 1. Executive Summary

- **Native OS WebView (Zero Bundled Chromium):** `bifrost-desktop` now links `tauri = "2"` (`wry` + `tao`) and embeds the compiled Vite production bundle (`desktop/ui/dist`, **~72 KB gzipped**) directly inside the single standalone executable (`target\release\bifrost-desktop.exe`, **14.21 MB**, PE `SUBSYSTEM == 2` / `WINDOWS_GUI`). On Windows it binds dynamically to the OS-installed Microsoft Edge WebView2 runtime (`webviewInstallMode: skip`); on Linux it binds to system `webkit2gtk`.
- **True Destroy-on-Close System Tray Lifecycle (0 MB WebView RAM):** Closing the dashboard window (via native `X` button / `Alt+F4`, left-clicking the tray icon while open, or clicking **Minimize to Tray** in the sidebar) **destroys** the `WebviewWindow` and its OS WebView controller instead of merely hiding it. All `msedgewebview2.exe` child processes terminate completely, reclaiming **~500 MB** of WebView RAM back to the OS within **0.7–2.5 seconds**, while the Rust Tokio mesh daemon, clipboard listener, WinRT Toast/SMTC adapters, and system tray keep running silently.
- **Zero-Spawn `--minimized` Startup:** Launching with `--minimized` (used by logon autostart) creates **0** WebView windows and spawns **0** `msedgewebview2.exe` processes (`19.28 MB` total daemon RAM).
- **Zero-Copy Binary Video Streaming:** Replaced CPU-heavy per-frame JPEG → ~10 MB uncompressed RGBA software decoding in Rust with zero-copy compressed `EncodedVideoFrame` (`bytes::Bytes`) + binary `tauri::ipc::Response` (`ArrayBuffer`) → browser-native `createImageBitmap(blob)` → `<canvas>` → immediate `bitmap.close()`, keeping memory flat and eliminating CPU decode overhead.
- **Non-Destructive Retirement & G-Drive Isolation:** Legacy `egui` files were moved via `git mv` into `_marked_for_deletion/legacy_egui_desktop_ui/` (zero destructive delete commands run). All Cargo and npm caches/temp files stay strictly inside `G:\Antigravity Projects\bifrost\.toolchain\`.

---

## 2. Destroy-on-Close & Zero-RAM System Tray Architecture

Naive Tauri apps intercept `WindowEvent::CloseRequested` with `api.prevent_close()` and `window.hide()`, which keeps the entire `msedgewebview2.exe` multi-process tree alive in memory indefinitely. Bifrost Desktop instead implements full WebView teardown:

1. **No Auto-Created Startup Window (`desktop/tauri.conf.json`):**
   - `"app.windows"` is set to `[]`.
   - In `desktop/src/tauri_gui.rs` (`.setup()`), when `--minimized` is passed, no `WebviewWindow` is created at all.
   - When launched normally, `open_or_focus_dashboard_window` spawns `"main"` from a background thread (avoiding Windows WebView2 main-thread COM deadlocks) with `background_color(Color(11, 14, 20, 255))` and `visible(false)`, then reveals and focuses it the moment React calls `frontend_ready` (with a 350 ms Rust fallback timer), eliminating startup white flashes.
2. **Destroy on Close + Keep Daemon Alive (`desktop/src/tauri_gui.rs`):**
   - On `WindowEvent::CloseRequested`, we intentionally do **not** call `api.prevent_close()`. Tauri closes and destroys the `WebviewWindow`, releasing `ICoreWebView2Controller` and `ICoreWebView2Environment` so Windows terminates all `msedgewebview2.exe` child processes.
   - On tray left-click toggle (when open) or clicking **Minimize to Tray** in the UI, `close_and_destroy_dashboard_window` calls `win.destroy()`.
   - In `app.run(...)`, `RunEvent::ExitRequested { api, .. }` checks `!quit_requested.load(Ordering::Acquire)` and calls `api.prevent_exit()`, keeping the Tauri event loop idle on the main thread while 0 WebView windows exist.
3. **Automatic Stream & Buffer Cleanup on Window Close:**
   - `stop_active_streams_on_window_close()` automatically dispatches `UiAction::StopScreenMirror` / `UiAction::StopCamera` to Android and clears `last_frame = None` whenever the dashboard closes so phone battery, Wi-Fi bandwidth, and Rust frame buffers are immediately freed.
4. **Zero-Work Idle IPC Gating (`desktop/src/state.rs`):**
   - `AppSharedState::notify_state_changed()` and `notify_stream_frame()` check `window_open` (`Arc<AtomicBool>`) and skip all IPC serialization/emission while the WebView is destroyed.
5. **Clean Daemon-First Shutdown (`desktop/src/main.rs`):**
   - Clicking **Quit Bifrost** in the system tray (or `POST /shutdown` / `Ctrl+C`) exits `run_daemon`, runs `mesh.shutdown().await` and `(runtime.shutdown)()` (deleting the Win32 `Shell_NotifyIconW(NIM_DELETE)` tray icon so no ghost icon remains), and only then calls `tauri_gui::request_app_exit(&shared)` (`quit_requested = true` + `app_handle.exit(0)`).

---

## 3. Live Windows 11 Process & RAM Lifecycle Benchmarks

Measured against the release binary `target\release\bifrost-desktop.exe` (14.21 MB, PE `SUBSYSTEM == 2`) using `.toolchain\tmp\verify_webview_lifecycle.ps1` with all runtime state isolated inside `.toolchain\tmp\` (`BIFROST_WEBVIEW_DATA_DIR`, `--config`, `--log-file`):

| Lifecycle Stage | `gui_window_open` | `frontend_ready_count` | `bifrost-desktop.exe` RAM | Descendant `msedgewebview2.exe` Procs | Total WebView2 RAM | Teardown Time |
|---|---:|---:|---:|---:|---:|---:|
| **Check A:** `--minimized` startup | `false` | `0` | **19.28 MB** | **0** | **0.00 MB** | — |
| **Check B:** Open Dashboard (`POST /window open`) | `true` | `1` | 34.50 MB | 6 | 511.61 MB | — |
| **Check C:** Close via native Win32 `WM_CLOSE` (`X` button) | `false` | `1` | **34.52 MB** | **0** | **0.00 MB** | **2,497 ms** |
| **Check D1:** Re-open from tray (`POST /window toggle`) | `true` | `2` | 34.73 MB | 6 | 501.98 MB | — |
| **Check D2:** Close via `win.destroy()` (tray / UI button) | `false` | `2` | **34.61 MB** | **0** | **0.00 MB** | **717 ms** |
| **Check E:** Clean shutdown (`POST /shutdown`) | exited (`0`) | — | 0 MB | **0** | **0.00 MB** | < 500 ms |

---

## 4. Rust ↔ Tauri v2 IPC & Streaming Bridge (`desktop/src/tauri_gui.rs`)

- **33 Typed `#[tauri::command]` Endpoints:**
  - Lifecycle: `frontend_ready`, `close_to_tray`, `quit_app`
  - State & Sync: `get_dashboard_snapshot`, `toggle_sync_pause`, `stop_local_ring`
  - Clipboard: `recopy_clipboard_item`, `push_text_clipboard`, `clear_clipboard_history`, `fetch_clipboard_image` (raw binary `tauri::ipc::Response`), `copy_text_local`
  - File Transfer: `pick_and_send_file` (runs native file picker on `spawn_blocking`), `send_files_by_path`, `cancel_transfer`, `open_downloads_folder`
  - Screen Mirror & Remote Camera: `start_screen_mirror`, `stop_screen_mirror`, `configure_screen_mirror`, `send_remote_input`, `start_remote_camera`, `stop_remote_camera`, `switch_remote_camera`, `capture_remote_photo`, `fetch_stream_frame` (raw binary `tauri::ipc::Response`)
  - Interconnectivity & Media: `ring_peer`, `open_url_on_peer` (validated `http://`/`https://`), `dismiss_notification`, `clear_all_notifications`, `reply_notification`, `send_call_action`, `send_media_command`
  - Settings & QR: `save_settings`, `generate_new_pairing_key`
- **Coalesced Push Events:**
  - `bifrost://state-updated` (`{ revision }`): React coalesces rapid bursts with an `inFlight` + `queued` ref so at most one `get_dashboard_snapshot` IPC call runs per frame.
  - `bifrost://stream-frame` (`{ kind, session_id, frame_seq, width, height, codec }`): Triggers direct binary `fetch_stream_frame` → `createImageBitmap` → `<canvas>` → `bitmap.close()` without re-rendering the React component tree.
  - `bifrost://file-drop` (`{ phase: "enter" | "drop" | "leave", paths }`): Forwarded from Tauri's `WindowEvent::DragDrop` with full local file paths.
- **Rust-Rendered Vector QR Code:** `render_qr_svg()` generates crisp `<svg>` paths directly from `qrcode::QrCode`, avoiding any third-party QR JS library.

---

## 5. Lightweight React + Tailwind Frontend (`desktop/ui/`)

- **Minimal Runtime Dependencies (4 packages):** `react`, `react-dom`, `@tauri-apps/api`, `lucide-react`.
- **Production Bundle (`desktop/ui/dist`):**
  - `index.html`: `0.72 kB` (`0.43 kB` gzip)
  - `assets/index-*.css`: `30.12 kB` (`5.89 kB` gzip)
  - `assets/index-*.js`: `227.40 kB` (`65.97 kB` gzip)
- **Visual & UX Improvements:**
  - Obsidian Glass dark design system (`#0B0E14` / `#131823`) with WCAG AA contrast, offline-safe native system typography (`Segoe UI Variable` / `Inter` / `Cascadia Code` — zero external font requests), strict CSP, `prefers-reduced-motion` support, and Lucide vector icons (zero emojis).
  - Global keyboard shortcuts `Ctrl+1` through `Ctrl+6`, global frosted-glass file drag-and-drop overlay, global Find-My-Device active ring banner with **Stop Ringing**, and toast feedback.
  - **All 6 Views Upgraded:**
    1. **Mesh Hub:** Live summary telemetry cards (online peers, status, best RTT, hub port), responsive peer cards with OS icons, transport badges (`LAN`/`Tailscale`/`WAN`/`Relay`), battery/charging pills, inline URL push drawer, and 1-click actions.
    2. **Clipboard Hub:** Instant search, MIME filters (`All`/`Text`/`Images`), monospace code view toggle, quick text broadcast bar, lazy binary PNG thumbnails with click-to-zoom lightbox, and 1-click Re-Copy.
    3. **File Transfer:** Interactive drop zone, target peer selector, active transfer progress bars with MB/s throughput and Cancel, and completed transfer history.
    4. **Screen & Camera:** Home Screen+ / Remote Camera studio mode switcher, live resolution & frame counter overlay, `<canvas>` tap/swipe/scroll input injection with touch ripple feedback, and Android navigation + text/Enter dock.
    5. **Notifications, Calls & Media:** High-visibility incoming call alert banner, cross-device media deck with volume slider, searchable notification feed with Clear All and inline quick-reply.
    6. **Settings & QR Pairing:** Crisp vector QR code, LAN/Tailscale endpoint chips, masked PSK with reveal/copy/rotate controls, and validated `bifrost.toml` editor.

---

## 6. File Change Manifest

### Created Files
- `.toolchain/invoke-npm.ps1` *(gitignored)* — G-drive isolated npm wrapper (`npm_config_cache`, `npm_config_prefix`, `npm_config_userconfig`, `TEMP`, `TMP` inside `.toolchain/`).
- `desktop/tauri.conf.json` — Tauri v2 config (`frontendDist: "./ui/dist"`, `"windows": []`, strict CSP, `webviewInstallMode: skip`).
- `desktop/capabilities/default.json` — Tauri v2 ACL granting `core:default` to `"main"`.
- `desktop/build.rs` — Calls `tauri_build::build()` with missing-`dist` fallback build.
- `desktop/icons/` — `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.png`, `icon.ico`.
- `desktop/src/tauri_gui.rs` — Tauri v2 runtime, destroy-on-close lifecycle, 33 IPC commands, SVG QR generator, and 4 unit tests.
- `desktop/ui/` — Vite + React + TypeScript + Tailwind frontend (`package.json`, `tsconfig.json`, `vite.config.ts`, `tailwind.config.js`, `postcss.config.js`, `index.html`, `src/index.css`, `src/types.ts`, `src/lib/tauri.ts`, `src/lib/format.ts`, `src/hooks/useBifrostDashboard.ts`, `src/components/Sidebar.tsx`, 6 view components under `src/components/views/`, `src/App.tsx`, `src/main.tsx`, `src/test-setup.ts`, `src/__tests__/App.test.tsx`).
- `DUI_rehaul.md` — This overhaul report.

### Modified Files
- `.gitignore` — Ignores `/desktop/ui/node_modules/`, `/desktop/ui/dist/`, `/desktop/gen/`.
- `Cargo.toml` & `Cargo.lock` — Removed `eframe` workspace dependency; locked Tauri v2 crates.
- `desktop/Cargo.toml` — Replaced `eframe` with `tauri = "2"`, `tauri-build = "2"`, `bytes.workspace = true`, and `default = ["custom-protocol"]`.
- `desktop/src/state.rs` — Removed `eframe`/`egui` coupling, switched to zero-copy `EncodedVideoFrame`, added `window_open`-gated `notify_state_changed()` / `notify_stream_frame()`, and timestamps.
- `desktop/src/main.rs` — Wired `tauri_gui`, zero-copy video frames, `TrayCommand::OpenWindow`, `UiAction::StopLocalRing` / `CopyLocalText` / `ClearAllNotifications`, and daemon-first shutdown ordering.
- `desktop/src/platform/{mod.rs,windows.rs,linux.rs}` — Added `TrayCommand::OpenWindow` for the tray menu's "Open Bifrost Dashboard" action (keeping left-click as `ToggleWindow`) and embedded icon loading for the Windows tray icon.
- `desktop/src/e2e_control.rs` — Added `gui_window_open` and `frontend_ready_count` to `GET /status`, plus `POST /window` (`open`/`close`/`toggle`) for deterministic lifecycle testing.
- `scripts/build-all.ps1` & `scripts/windows/install-windows.ps1` — Added automatic `desktop/ui` production build step prior to `cargo build --release`.
- `docs/HANDOFF.md` & `docs/ARCHITECTURE.md` — Updated desktop GUI sections to reflect Tauri v2 + React/Tailwind.

### Retired Files (Moved — Zero Destructive Deletes)
- `desktop/src/gui.rs` → `_marked_for_deletion/legacy_egui_desktop_ui/gui.rs`
- `desktop/src/ui/mod.rs` → `_marked_for_deletion/legacy_egui_desktop_ui/ui_mod.rs`

---

## 7. Build & Verification Results

| Check | Command | Result |
|---|---|---|
| Frontend Unit Tests | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-npm.ps1" --prefix "desktop\ui" test` | **4 / 4 passed** |
| Frontend Typecheck & Build | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-npm.ps1" --prefix "desktop\ui" run build` | **0 errors** (~72 KB gzipped `dist`) |
| Rust Workspace Check | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" check --workspace --all-targets` | **0 errors, 0 warnings** |
| Rust Workspace Tests | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" test --workspace` | **57 / 57 passed** (`27` core + `18` desktop + `12` multi-node integration) |
| Release Binary & PE Check | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\invoke-cargo.ps1" build --release -p bifrost-desktop` | **14.21 MB**, `PE_SUBSYSTEM == 2` (`WINDOWS_GUI`) |
| Live WebView2 RAM Teardown | `powershell -ExecutionPolicy Bypass -File ".\.toolchain\tmp\verify_webview_lifecycle.ps1"` | **ALL CHECKS PASSED** (0 WebView2 procs / 0.00 MB on `--minimized` and after both `WM_CLOSE` & `win.destroy()`) |

> **Linux Build Note:** On Linux, `bifrost-desktop` uses the system WebKitGTK WebView (`libwebkit2gtk-4.1-dev` and `libgtk-3-dev` headers required at compile time; zero bundled Chromium).
