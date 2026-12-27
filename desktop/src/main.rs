#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod e2e_control;
mod logging;
mod platform;
mod state;
mod tauri_gui;

use anyhow::{Context, Result};
use bifrost_core::clipboard::{ClipboardMime, ClipboardPayload};
use bifrost_core::mesh::{MeshEvent, MeshNode, MeshNodeConfig, MeshNodeHandle};
use bifrost_core::protocol::{PacketPayload, PlatformKind, DEFAULT_PORT};
use config::{
    generate_pairing_key, help_text, init_config_file, load_config, parse_env_args, CliAction,
    APP_NAME, APP_VERSION,
};
use platform::{
    compute_png_rgba_alias_hash, init_platform, open_directory_in_file_manager,
    open_url_in_browser, BatteryStatus, TrayCommand, TraySnapshot,
};
use sha2::{Digest, Sha256};
use state::{
    now_epoch_ms, ActiveCallState, AppSharedState, CameraSessionState, EncodedVideoFrame,
    MirroredNotification, RemoteMediaState, ScreenSessionState, SharedState, TransferDirection,
    TransferState, UiAction,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio::time::{interval, MissedTickBehavior};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

#[cfg(target_os = "windows")]
fn attach_parent_console_if_needed() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
        // Preserve redirected pipes/files; only attach when stdout is unattached.
        if h_out.is_null() || h_out == INVALID_HANDLE_VALUE {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_parent_console_if_needed() {}

fn has_cli_console_flag() -> bool {
    std::env::args().skip(1).any(|arg| {
        matches!(
            arg.as_str(),
            "--generate-key"
                | "--init-config"
                | "--help"
                | "-h"
                | "--version"
                | "-V"
                | "--headless"
        )
    })
}

fn current_platform_kind() -> PlatformKind {
    #[cfg(target_os = "windows")]
    {
        PlatformKind::Windows
    }
    #[cfg(target_os = "linux")]
    {
        PlatformKind::Linux
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        PlatformKind::Linux
    }
}

async fn refresh_tray_and_state(
    mesh: &MeshNodeHandle,
    local_device_name: &str,
    tray_updater: &Arc<dyn Fn(TraySnapshot) + Send + Sync>,
    shared: &SharedState,
) {
    let peers = mesh.connected_peers().await;
    let sync_paused = mesh.is_sync_paused().await;
    if let Ok(mut guard) = shared.lock() {
        guard.peers = peers.clone();
        guard.sync_paused = sync_paused;
        guard.notify_state_changed();
    }
    tray_updater(TraySnapshot {
        local_device_name: local_device_name.to_string(),
        sync_paused,
        peers,
    });
}

async fn resolve_peer_name(mesh: &MeshNodeHandle, device_id: &str) -> String {
    mesh.connected_peers()
        .await
        .into_iter()
        .find(|p| p.device_id == device_id)
        .map(|p| p.device_name)
        .unwrap_or_else(|| device_id.to_string())
}

fn main() -> Result<()> {
    if has_cli_console_flag() {
        attach_parent_console_if_needed();
    }

    let action = parse_env_args()?;
    match action {
        CliAction::PrintHelp => {
            print!("{}", help_text());
            Ok(())
        }
        CliAction::PrintVersion => {
            println!("bifrost-desktop {APP_VERSION}");
            Ok(())
        }
        CliAction::GenerateKey => {
            println!("{}", generate_pairing_key());
            Ok(())
        }
        CliAction::InitConfig { config_path } => {
            let cfg = init_config_file(&config_path)?;
            println!("Created Bifrost configuration at: {}", config_path.display());
            println!("Device ID:   {}", cfg.device_id);
            println!("Device Name: {}", cfg.device_name);
            println!("Pairing Key: {}", cfg.pairing_key);
            println!(
                "Copy the pairing key to your other Bifrost devices and add peer_urls as needed."
            );
            Ok(())
        }
        CliAction::Run {
            config_path,
            headless,
            minimized,
            log_file,
            e2e_control_port,
        } => {
            let log_path = logging::init_logging(log_file.as_deref(), headless);
            let cfg = load_config(&config_path)?;
            std::fs::create_dir_all(&cfg.download_dir).with_context(|| {
                format!(
                    "Failed to create download directory {}",
                    cfg.download_dir.display()
                )
            })?;

            info!(log_file = %log_path.display(), headless, minimized, "Initialized Bifrost logging");

            let shared: SharedState = Arc::new(Mutex::new(AppSharedState::new(cfg.clone())));
            let (ui_action_tx, ui_action_rx) = mpsc::unbounded_channel::<UiAction>();

            if headless {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .context("Failed to build Tokio runtime")?;
                rt.block_on(run_daemon(
                    config_path,
                    cfg,
                    true,
                    e2e_control_port,
                    shared,
                    ui_action_tx,
                    ui_action_rx,
                ))
            } else {
                let shared_bg = Arc::clone(&shared);
                let cfg_bg = cfg.clone();
                let config_path_bg = config_path.clone();
                let ui_action_tx_bg = ui_action_tx.clone();
                let daemon_thread = std::thread::Builder::new()
                    .name("bifrost-tokio-daemon".to_string())
                    .spawn(move || {
                        let rt = match tokio::runtime::Builder::new_multi_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(r) => r,
                            Err(err) => {
                                error!(error = %err, "Failed to create Tokio runtime");
                                return;
                            }
                        };
                        if let Err(err) = rt.block_on(run_daemon(
                            config_path_bg,
                            cfg_bg,
                            false,
                            e2e_control_port,
                            shared_bg,
                            ui_action_tx_bg,
                            ui_action_rx,
                        )) {
                            error!(error = %err, "Bifrost daemon exited with error");
                        }
                    })
                    .context("Failed to spawn Tokio daemon thread")?;

                let gui_res = tauri_gui::run_gui(Arc::clone(&shared), ui_action_tx.clone(), minimized);
                // Signal daemon to exit cleanly if Tauri event loop ever returns.
                let _ = ui_action_tx.send(UiAction::Quit);
                let _ = daemon_thread.join();
                gui_res
            }
        }
    }
}

async fn run_daemon(
    config_path: PathBuf,
    mut cfg: config::DesktopConfig,
    headless: bool,
    e2e_control_port: Option<u16>,
    shared: SharedState,
    ui_action_tx: mpsc::UnboundedSender<UiAction>,
    mut ui_action_rx: mpsc::UnboundedReceiver<UiAction>,
) -> Result<()> {
    let enable_tray = cfg.enable_tray && !headless;
    let mut runtime = init_platform(enable_tray, cfg.download_dir.clone())?;

    let listen_addr = cfg.parsed_listen_addr()?;
    info!(
        version = APP_VERSION,
        device_id = %cfg.device_id,
        device_name = %cfg.device_name,
        clipboard_mode = %runtime.clipboard_mode,
        max_clipboard_mb = cfg.max_clipboard_mb,
        listen_addr = ?listen_addr,
        peers = cfg.peer_urls.len(),
        download_dir = %cfg.download_dir.display(),
        tray = enable_tray,
        notifications = cfg.enable_notifications,
        "Starting Bifrost Desktop daemon"
    );

    let mesh_config = MeshNodeConfig {
        device_id: cfg.device_id.clone(),
        device_name: cfg.device_name.clone(),
        platform: current_platform_kind(),
        app_version: APP_VERSION.to_string(),
        pairing_key: cfg.pairing_key.clone(),
        listen_addr,
        peer_urls: cfg.peer_urls.clone(),
        download_dir: cfg.download_dir.clone(),
        heartbeat_interval: Duration::from_secs(cfg.heartbeat_secs),
        clipboard_mode: runtime.clipboard_mode.clone(),
        max_clipboard_bytes: cfg.max_clipboard_bytes(),
    };

    let (mesh, mut mesh_rx) = MeshNode::start(mesh_config)
        .await
        .context("Failed to start Bifrost mesh node")?;

    if let Some(bound) = mesh.local_listen_addr() {
        info!(addr = %bound, "Bifrost mesh Hub/Relay listening");
        if let Ok(mut guard) = shared.lock() {
            guard.listen_addr = Some(bound.to_string());
        }
    }

    let listen_port = mesh
        .local_listen_addr()
        .map(|a| a.port())
        .or_else(|| cfg.parsed_listen_addr().ok().flatten().map(|a| a.port()))
        .unwrap_or(DEFAULT_PORT);

    // Initialize Wi-Fi Direct status (and auto-start if configured in bifrost.toml).
    {
        let wfd_ctrl = Arc::clone(&runtime.wifi_direct);
        let initial_status = if cfg.wifi_direct_enabled {
            let name = cfg.device_name.clone();
            let key = cfg.pairing_key.clone();
            match tokio::task::spawn_blocking(move || wfd_ctrl.start(&name, &key, listen_port)).await
            {
                Ok(Ok(st)) => st,
                Ok(Err(err)) => {
                    warn!(error = %err, "Auto-start Wi-Fi Direct failed");
                    let mut st = runtime.wifi_direct.status();
                    st.error = Some(err.to_string());
                    st
                }
                Err(_) => runtime.wifi_direct.status(),
            }
        } else {
            runtime.wifi_direct.status()
        };
        if let Ok(mut guard) = shared.lock() {
            guard.wifi_direct = initial_status;
            guard.notify_state_changed();
        }
    }

    let (shutdown_tx, mut shutdown_rx) = mpsc::unbounded_channel::<()>();

    if let Some(port) = e2e_control_port {
        if let Err(err) = e2e_control::spawn_e2e_control_server(
            port,
            mesh.clone(),
            Arc::clone(&shared),
            ui_action_tx.clone(),
            shutdown_tx.clone(),
        )
        .await
        {
            error!(error = %err, port, "Failed to start loopback E2E control server");
        }
    }

    refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;

    let mut last_battery: BatteryStatus = (runtime.read_battery)();
    if let Err(err) = mesh
        .update_local_battery(last_battery.percent, last_battery.is_charging, true)
        .await
    {
        debug!(error = %err, "Initial battery presence update skipped");
    }

    let mut battery_ticker = interval(Duration::from_secs(60));
    battery_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    battery_ticker.tick().await;

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                info!("Received Ctrl+C shutdown signal");
                break;
            }

            Some(()) = shutdown_rx.recv() => {
                info!("Shutdown requested via E2E control server");
                break;
            }

            Some(local_clip) = runtime.clipboard_rx.recv() => {
                if mesh.is_sync_paused().await {
                    debug!("Sync paused; ignoring local clipboard update");
                    continue;
                }
                let sha = hex::encode(Sha256::digest(&local_clip.bytes));
                let mime = local_clip.mime;
                let bytes_for_hist = local_clip.bytes.clone();
                match mesh
                    .publish_local_clipboard_with_alias(
                        local_clip.mime,
                        local_clip.bytes,
                        local_clip.pixel_alias_hash,
                    )
                    .await
                {
                    Ok(true) => {
                        debug!(mime = mime.as_str(), "Published local clipboard to mesh");
                        if let Ok(mut guard) = shared.lock() {
                            let local_name = cfg.device_name.clone();
                            guard.push_clipboard_entry(mime, sha, bytes_for_hist, local_name);
                        }
                    }
                    Ok(false) => debug!("Suppressed duplicate/echo local clipboard event"),
                    Err(err) => warn!(error = %err, "Failed to publish local clipboard update"),
                }
            }

            Some(dismissed_key) = runtime.notif_dismiss_rx.recv() => {
                debug!(notif_key = %dismissed_key, "Local notification dismissed by user; syncing to mesh");
                if let Ok(mut guard) = shared.lock() {
                    guard.remove_notification(&dismissed_key);
                }
                if let Err(err) = mesh.dismiss_notification(dismissed_key).await {
                    warn!(error = %err, "Failed to broadcast notification dismissal");
                }
            }

            Some(tray_cmd) = runtime.tray_cmd_rx.recv() => {
                match tray_cmd {
                    TrayCommand::OpenWindow => {
                        tauri_gui::open_or_focus_dashboard_window(&shared);
                    }
                    TrayCommand::ToggleWindow => {
                        tauri_gui::toggle_dashboard_window(&shared, &ui_action_tx);
                    }
                    TrayCommand::TogglePause => {
                        let next_paused = !mesh.is_sync_paused().await;
                        if let Err(err) = mesh.set_sync_paused(next_paused).await {
                            warn!(error = %err, "Failed to toggle sync pause state");
                        } else {
                            info!(sync_paused = next_paused, "Updated sync pause state");
                            refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                        }
                    }
                    TrayCommand::SendFile { path, target_device_id } => {
                        spawn_file_send(mesh.clone(), Arc::clone(&shared), path, target_device_id);
                    }
                    TrayCommand::OpenDownloads => {
                        if let Err(err) = open_directory_in_file_manager(&cfg.download_dir) {
                            warn!(error = %err, "Failed to open downloads folder");
                        }
                    }
                    TrayCommand::Quit => {
                        info!("Quit requested from system tray");
                        break;
                    }
                }
            }

            Some(action) = ui_action_rx.recv() => {
                match action {
                    UiAction::TogglePause => {
                        let next_paused = !mesh.is_sync_paused().await;
                        if let Err(err) = mesh.set_sync_paused(next_paused).await {
                            warn!(error = %err, "Failed to toggle sync pause state");
                        } else {
                            refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                        }
                    }
                    UiAction::StopLocalRing => {
                        runtime.ring_controller.stop();
                        if let Ok(mut guard) = shared.lock() {
                            guard.ring_active = false;
                            guard.status_banner = None;
                            guard.notify_state_changed();
                        }
                    }
                    UiAction::CopyLocalText(text) => {
                        let bytes = text.into_bytes();
                        let sha = hex::encode(Sha256::digest(&bytes));
                        let payload = ClipboardPayload {
                            mime: ClipboardMime::PlainText,
                            bytes,
                            sha256_hex: sha,
                        };
                        let writer = Arc::clone(&runtime.clipboard_writer);
                        let _ = tokio::task::spawn_blocking(move || writer.write_clipboard(&payload)).await;
                    }
                    UiAction::CopyClipboardEntry { mime, bytes } => {
                        let sha = hex::encode(Sha256::digest(&bytes));
                        let payload = ClipboardPayload {
                            mime,
                            bytes: bytes.clone(),
                            sha256_hex: sha,
                        };
                        let writer = Arc::clone(&runtime.clipboard_writer);
                        let _ = tokio::task::spawn_blocking(move || writer.write_clipboard(&payload)).await;
                        let _ = mesh.publish_local_clipboard(mime, bytes).await;
                    }
                    UiAction::ClearClipboardHistory => {
                        if let Ok(mut guard) = shared.lock() {
                            guard.clipboard_history.clear();
                            guard.notify_state_changed();
                        }
                    }
                    UiAction::SendFile { path, target_device_id } => {
                        spawn_file_send(mesh.clone(), Arc::clone(&shared), path, target_device_id);
                    }
                    UiAction::CancelTransfer { transfer_id } => {
                        if let Err(err) = mesh
                            .cancel_transfer(transfer_id.clone(), "Cancelled by user".to_string())
                            .await
                        {
                            warn!(error = %err, "Failed to cancel transfer");
                        }
                        if let Ok(mut guard) = shared.lock() {
                            if let Some((name, dir, peer, total)) = guard
                                .active_transfers
                                .get(&transfer_id)
                                .map(|rec| {
                                    (
                                        rec.file_name.clone(),
                                        rec.direction,
                                        rec.peer_name.clone(),
                                        rec.total_bytes,
                                    )
                                })
                            {
                                guard.complete_transfer(
                                    &transfer_id,
                                    name,
                                    dir,
                                    peer,
                                    total,
                                    None,
                                    TransferState::Cancelled("Cancelled".to_string()),
                                );
                            }
                        }
                    }
                    UiAction::OpenDownloads => {
                        if let Err(err) = open_directory_in_file_manager(&cfg.download_dir) {
                            warn!(error = %err, "Failed to open downloads folder");
                        }
                    }
                    UiAction::StartScreenMirror { target_device_id, max_width, fps, quality } => {
                        let session_id = Uuid::new_v4().to_string();
                        if let Ok(mut guard) = shared.lock() {
                            guard.screen_session = Some(ScreenSessionState {
                                peer_device_id: target_device_id.clone(),
                                session_id: session_id.clone(),
                                active: true,
                                max_width,
                                fps,
                                quality,
                                frame_counter: 0,
                                last_frame: None,
                                error: None,
                            });
                            guard.notify_state_changed();
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::ScreenControl {
                                    session_id,
                                    action: "start".to_string(),
                                    max_width,
                                    fps,
                                    quality,
                                    active: true,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::StopScreenMirror { target_device_id, session_id } => {
                        if let Ok(mut guard) = shared.lock() {
                            if let Some(s) = guard.screen_session.as_mut() {
                                s.active = false;
                            }
                            guard.notify_state_changed();
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::ScreenControl {
                                    session_id,
                                    action: "stop".to_string(),
                                    max_width: 0,
                                    fps: 0,
                                    quality: 0,
                                    active: false,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::ConfigureScreenMirror { target_device_id, session_id, max_width, fps, quality } => {
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::ScreenControl {
                                    session_id,
                                    action: "configure".to_string(),
                                    max_width,
                                    fps,
                                    quality,
                                    active: true,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::SendInputEvent { target_device_id, payload } => {
                        let _ = mesh.send_payload(Some(target_device_id), payload).await;
                    }
                    UiAction::StartCamera { target_device_id, facing, quality } => {
                        let session_id = Uuid::new_v4().to_string();
                        if let Ok(mut guard) = shared.lock() {
                            guard.camera_session = Some(CameraSessionState {
                                peer_device_id: target_device_id.clone(),
                                session_id: session_id.clone(),
                                active: true,
                                facing: facing.clone(),
                                quality,
                                frame_counter: 0,
                                last_frame: None,
                                error: None,
                            });
                            guard.notify_state_changed();
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::CameraControl {
                                    session_id,
                                    action: "start_preview".to_string(),
                                    facing,
                                    quality,
                                    active: true,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::StopCamera { target_device_id, session_id } => {
                        if let Ok(mut guard) = shared.lock() {
                            if let Some(c) = guard.camera_session.as_mut() {
                                c.active = false;
                            }
                            guard.notify_state_changed();
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::CameraControl {
                                    session_id,
                                    action: "stop_preview".to_string(),
                                    facing: "back".to_string(),
                                    quality: 75,
                                    active: false,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::SwitchCamera { target_device_id, session_id, facing } => {
                        if let Ok(mut guard) = shared.lock() {
                            if let Some(c) = guard.camera_session.as_mut() {
                                c.facing = facing.clone();
                            }
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::CameraControl {
                                    session_id,
                                    action: "switch_camera".to_string(),
                                    facing,
                                    quality: 75,
                                    active: true,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::CapturePhoto { target_device_id, session_id } => {
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::CameraControl {
                                    session_id,
                                    action: "capture_photo".to_string(),
                                    facing: "back".to_string(),
                                    quality: 92,
                                    active: true,
                                    error: None,
                                },
                            )
                            .await;
                    }
                    UiAction::RingPeer { target_device_id, enable, reason } => {
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::RingDevice { enable, reason },
                            )
                            .await;
                    }
                    UiAction::OpenUrlOnPeer { target_device_id, url } => {
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::OpenUrl { url },
                            )
                            .await;
                    }
                    UiAction::DismissNotification { notif_key } => {
                        if let Ok(mut guard) = shared.lock() {
                            guard.remove_notification(&notif_key);
                        }
                        let _ = mesh.dismiss_notification(notif_key).await;
                    }
                    UiAction::ClearAllNotifications => {
                        let keys: Vec<String> = if let Ok(mut guard) = shared.lock() {
                            let all = guard
                                .notifications
                                .iter()
                                .filter(|n| n.dismissible)
                                .map(|n| n.notif_key.clone())
                                .collect();
                            guard.notifications.clear();
                            guard.notify_state_changed();
                            all
                        } else {
                            Vec::new()
                        };
                        for k in keys {
                            let _ = mesh.dismiss_notification(k).await;
                        }
                    }
                    UiAction::ReplyNotification { target_device_id, notif_key, reply_text } => {
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::NotificationAction {
                                    notif_key,
                                    action_id: "reply".to_string(),
                                    reply_text: Some(reply_text),
                                },
                            )
                            .await;
                    }
                    UiAction::SendCallAction { target_device_id, call_id, state, caller_name, caller_number } => {
                        if state == "dismiss" || state == "decline" {
                            if let Ok(mut guard) = shared.lock() {
                                guard.active_call = None;
                                guard.notify_state_changed();
                            }
                        }
                        let _ = mesh
                            .send_payload(
                                Some(target_device_id),
                                PacketPayload::CallState {
                                    call_id,
                                    state,
                                    caller_name,
                                    caller_number,
                                },
                            )
                            .await;
                    }
                    UiAction::SendMediaCommand { target_device_id, command, volume_percent } => {
                        let _ = mesh
                            .send_payload(
                                target_device_id,
                                PacketPayload::MediaCommand {
                                    command,
                                    volume_percent,
                                },
                            )
                            .await;
                    }
                    UiAction::SaveSettings(new_cfg) => {
                        let wfd_changed = new_cfg.wifi_direct_enabled != cfg.wifi_direct_enabled;
                        match new_cfg.save_to_path(&config_path) {
                            Ok(()) => {
                                mesh.set_max_clipboard_bytes(new_cfg.max_clipboard_bytes()).await;
                                cfg = new_cfg.clone();
                                if let Ok(mut guard) = shared.lock() {
                                    guard.config = new_cfg;
                                    guard.notify_state_changed();
                                }
                                info!(path = %config_path.display(), "Saved updated settings to bifrost.toml");
                                if wfd_changed {
                                    let _ = ui_action_tx.send(UiAction::SetWifiDirectEnabled {
                                        enabled: cfg.wifi_direct_enabled,
                                        reply: None,
                                    });
                                }
                            }
                            Err(err) => {
                                warn!(error = %err, "Failed to save settings");
                            }
                        }
                    }
                    UiAction::SetWifiDirectEnabled { enabled, reply } => {
                        let wfd_ctrl = Arc::clone(&runtime.wifi_direct);
                        let dev_name = cfg.device_name.clone();
                        let psk = cfg.pairing_key.clone();
                        let status_res = tokio::task::spawn_blocking(move || {
                            if enabled {
                                wfd_ctrl.start(&dev_name, &psk, listen_port)
                            } else {
                                Ok(wfd_ctrl.stop())
                            }
                        })
                        .await;

                        let next_status = match status_res {
                            Ok(Ok(st)) => {
                                if cfg.wifi_direct_enabled != st.active {
                                    cfg.wifi_direct_enabled = st.active;
                                    let _ = cfg.save_to_path(&config_path);
                                }
                                st
                            }
                            Ok(Err(err)) => {
                                warn!(error = %err, "Failed to toggle Wi-Fi Direct");
                                let mut st = runtime.wifi_direct.status();
                                st.active = false;
                                st.error = Some(err.to_string());
                                st
                            }
                            Err(join_err) => {
                                warn!(error = %join_err, "Wi-Fi Direct task panicked");
                                runtime.wifi_direct.status()
                            }
                        };

                        if let Ok(mut guard) = shared.lock() {
                            guard.config.wifi_direct_enabled = cfg.wifi_direct_enabled;
                            guard.wifi_direct = next_status.clone();
                            guard.notify_state_changed();
                        }

                        if let Some(tx) = reply {
                            let _ = tx.send(next_status.clone());
                        }

                        // Broadcast Wi-Fi Direct credentials to any connected peers so they can
                        // cache them for offline use or upgrade immediately from Tailscale -> Wi-Fi Direct.
                        let _ = mesh
                            .send_payload(
                                None,
                                PacketPayload::WifiDirectOffer {
                                    active: next_status.active,
                                    ssid: next_status.ssid.clone().unwrap_or_default(),
                                    passphrase: next_status.passphrase.clone().unwrap_or_default(),
                                    host: next_status.host_ip.clone().unwrap_or_default(),
                                    port: next_status.port,
                                },
                            )
                            .await;
                    }
                    UiAction::RefreshWifiDirect => {
                        let wfd_ctrl = Arc::clone(&runtime.wifi_direct);
                        if let Ok(st) = tokio::task::spawn_blocking(move || wfd_ctrl.status()).await {
                            if let Ok(mut guard) = shared.lock() {
                                guard.wifi_direct = st;
                                guard.notify_state_changed();
                            }
                        }
                    }
                    UiAction::Quit => {
                        info!("Quit requested from GUI");
                        break;
                    }
                }
            }

            mesh_res = mesh_rx.recv() => {
                match mesh_res {
                    Ok(event) => match event {
                        MeshEvent::PeerConnected { device_id, .. } => {
                            info!(peer = %device_id, "Peer connected");
                            refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                            // Share active Wi-Fi Direct credentials with the newly connected peer.
                            let active_wfd = shared
                                .lock()
                                .ok()
                                .map(|g| g.wifi_direct.clone())
                                .filter(|w| w.active);
                            if let Some(wfd) = active_wfd {
                                let _ = mesh
                                    .send_payload(
                                        Some(device_id),
                                        PacketPayload::WifiDirectOffer {
                                            active: true,
                                            ssid: wfd.ssid.unwrap_or_default(),
                                            passphrase: wfd.passphrase.unwrap_or_default(),
                                            host: wfd.host_ip.unwrap_or_default(),
                                            port: wfd.port,
                                        },
                                    )
                                    .await;
                            }
                        }
                        MeshEvent::PeerPresenceUpdated(peer) => {
                            debug!(
                                peer = %peer.device_id,
                                name = %peer.device_name,
                                battery = ?peer.battery_percent,
                                transport = ?peer.transport_kind,
                                rtt_ms = ?peer.rtt_ms,
                                "Peer presence updated"
                            );
                            refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                        }
                        MeshEvent::PeerDisconnected { device_id, reason } => {
                            info!(peer = %device_id, reason = %reason, "Peer disconnected");
                            refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                        }
                        MeshEvent::ClipboardReceived(payload) => {
                            if mesh.is_sync_paused().await {
                                debug!("Sync paused; ignoring incoming clipboard update");
                                continue;
                            }
                            if let Ok(mut guard) = shared.lock() {
                                guard.push_clipboard_entry(
                                    payload.mime,
                                    payload.sha256_hex.clone(),
                                    payload.bytes.clone(),
                                    "Remote Peer".to_string(),
                                );
                            }
                            if payload.mime == ClipboardMime::ImagePng {
                                if let Ok(pre_alias) = compute_png_rgba_alias_hash(&payload.bytes) {
                                    mesh.register_clipboard_alias_hash(pre_alias).await;
                                }
                            }
                            let writer = Arc::clone(&runtime.clipboard_writer);
                            let write_res = tokio::task::spawn_blocking(move || {
                                writer.write_clipboard(&payload)
                            })
                            .await;
                            match write_res {
                                Ok(Ok(Some(alias_hash))) => {
                                    mesh.register_clipboard_alias_hash(alias_hash).await;
                                    debug!("Applied incoming image clipboard and registered pixel alias");
                                }
                                Ok(Ok(None)) => {
                                    debug!("Applied incoming text clipboard");
                                }
                                Ok(Err(err)) => {
                                    warn!(error = %err, "Failed to write incoming clipboard to OS");
                                }
                                Err(join_err) => {
                                    warn!(error = %join_err, "Clipboard writer task failed");
                                }
                            }
                        }
                        MeshEvent::NotificationPosted {
                            from_device_id,
                            notif_key,
                            app_name,
                            title,
                            body,
                            dismissible,
                            ..
                        } => {
                            if let Ok(mut guard) = shared.lock() {
                                guard.push_notification(MirroredNotification {
                                    notif_key: notif_key.clone(),
                                    from_device_id: from_device_id.clone(),
                                    app_name: app_name.clone(),
                                    title: title.clone(),
                                    body: body.clone(),
                                    dismissible,
                                    can_reply: true,
                                    received_at_ms: now_epoch_ms(),
                                });
                            }
                            if cfg.enable_notifications {
                                let notifications = Arc::clone(&runtime.notifications);
                                let notif_key_bg = notif_key.clone();
                                let res = tokio::task::spawn_blocking(move || {
                                    notifications.show_notification(
                                        &notif_key_bg,
                                        &app_name,
                                        &title,
                                        &body,
                                        dismissible,
                                    )
                                })
                                .await;
                                match res {
                                    Ok(Ok(())) => debug!(from = %from_device_id, notif_key = %notif_key, "Displayed mirrored notification"),
                                    Ok(Err(err)) => warn!(error = %err, "Failed to display desktop notification"),
                                    Err(join_err) => warn!(error = %join_err, "Notification task failed"),
                                }
                            }
                        }
                        MeshEvent::NotificationDismissed { notif_key } => {
                            if let Ok(mut guard) = shared.lock() {
                                guard.remove_notification(&notif_key);
                            }
                            if cfg.enable_notifications {
                                let notifications = Arc::clone(&runtime.notifications);
                                let key_bg = notif_key.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _ = notifications.close_notification(&key_bg);
                                })
                                .await;
                            }
                        }
                        MeshEvent::NotificationActionRequested { from_device_id, notif_key, action_id, .. } => {
                            debug!(from = %from_device_id, notif_key = %notif_key, action_id = %action_id, "Received notification action");
                        }
                        MeshEvent::FileProgress {
                            transfer_id,
                            file_name,
                            received_bytes,
                            total_bytes,
                        } => {
                            if let Ok(mut guard) = shared.lock() {
                                guard.upsert_incoming_progress(transfer_id, file_name, received_bytes, total_bytes);
                            }
                        }
                        MeshEvent::FileReceived(completed) => {
                            let peer_name = resolve_peer_name(&mesh, &completed.origin_id).await;
                            info!(
                                transfer_id = %completed.transfer_id,
                                from = %peer_name,
                                path = %completed.final_path.display(),
                                bytes = completed.total_bytes,
                                "Received file from peer"
                            );
                            if let Ok(mut guard) = shared.lock() {
                                guard.received_files.push(completed.final_path.to_string_lossy().to_string());
                                guard.complete_transfer(
                                    &completed.transfer_id,
                                    completed.file_name.clone(),
                                    TransferDirection::Incoming,
                                    peer_name.clone(),
                                    completed.total_bytes,
                                    Some(completed.final_path.clone()),
                                    TransferState::Completed,
                                );
                            }
                            if cfg.enable_notifications {
                                let notifications = Arc::clone(&runtime.notifications);
                                let key = format!("bifrost-file-{}", completed.transfer_id);
                                let title = format!("Received {} from {}", completed.file_name, peer_name);
                                let body = format!("Saved to {}", completed.final_path.display());
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _ = notifications.show_notification(&key, APP_NAME, &title, &body, false);
                                })
                                .await;
                            }
                        }
                        MeshEvent::FileAckReceived {
                            transfer_id,
                            from_device_id,
                            verified,
                            error: ack_err,
                        } => {
                            let peer_name = resolve_peer_name(&mesh, &from_device_id).await;
                            if let Ok(mut guard) = shared.lock() {
                                if verified {
                                    guard.received_acks.push(transfer_id.clone());
                                }
                                let state = if verified {
                                    TransferState::Completed
                                } else {
                                    TransferState::Failed(ack_err.clone().unwrap_or_else(|| "Verification failed".to_string()))
                                };
                                if let Some((fname, total, final_path)) = guard
                                    .active_transfers
                                    .get(&transfer_id)
                                    .map(|rec| {
                                        (
                                            rec.file_name.clone(),
                                            rec.total_bytes,
                                            rec.final_path.clone(),
                                        )
                                    })
                                {
                                    guard.complete_transfer(
                                        &transfer_id,
                                        fname,
                                        TransferDirection::Outgoing,
                                        peer_name,
                                        total,
                                        final_path,
                                        state,
                                    );
                                }
                            }
                        }
                        MeshEvent::ScreenControlReceived {
                            from_device_id,
                            session_id,
                            action,
                            max_width,
                            fps,
                            quality,
                            active,
                            error,
                        } => {
                            debug!(from = %from_device_id, session_id = %session_id, action = %action, active, "ScreenControl received");
                            if let Ok(mut guard) = shared.lock() {
                                if let Some(s) = guard.screen_session.as_mut() {
                                    if s.session_id == session_id {
                                        s.active = active;
                                        s.error = error;
                                        s.max_width = max_width;
                                        s.fps = fps;
                                        s.quality = quality;
                                    }
                                }
                                guard.notify_state_changed();
                            }
                        }
                        MeshEvent::ScreenFrameReceived { from_device_id, frame } => {
                            let session_str = frame.session_id.to_string();
                            if let Ok(mut guard) = shared.lock() {
                                if !guard.is_window_open() {
                                    continue;
                                }
                                let width = frame.width;
                                let height = frame.height;
                                let codec = frame.codec;
                                let encoded = EncodedVideoFrame {
                                    width,
                                    height,
                                    data: frame.data,
                                };
                                let sess = guard.screen_session.get_or_insert_with(|| ScreenSessionState {
                                    peer_device_id: from_device_id,
                                    session_id: session_str.clone(),
                                    active: true,
                                    max_width: width,
                                    fps: 20,
                                    quality: 70,
                                    frame_counter: 0,
                                    last_frame: None,
                                    error: None,
                                });
                                sess.frame_counter = sess.frame_counter.saturating_add(1);
                                let seq = sess.frame_counter;
                                sess.last_frame = Some(encoded);
                                guard.notify_stream_frame("screen", &session_str, seq, width, height, codec);
                            }
                        }
                        MeshEvent::InputEventReceived { from_device_id, kind, .. } => {
                            debug!(from = %from_device_id, kind = %kind, "Received remote input event");
                        }
                        MeshEvent::CameraControlReceived {
                            from_device_id,
                            session_id,
                            action,
                            facing,
                            quality,
                            active,
                            error,
                        } => {
                            debug!(from = %from_device_id, session_id = %session_id, action = %action, active, "CameraControl received");
                            if let Ok(mut guard) = shared.lock() {
                                if let Some(c) = guard.camera_session.as_mut() {
                                    if c.session_id == session_id {
                                        c.active = active;
                                        c.facing = facing;
                                        c.quality = quality;
                                        c.error = error;
                                    }
                                }
                                guard.notify_state_changed();
                            }
                        }
                        MeshEvent::CameraFrameReceived { from_device_id, frame } => {
                            let session_str = frame.session_id.to_string();
                            if let Ok(mut guard) = shared.lock() {
                                if !guard.is_window_open() {
                                    continue;
                                }
                                let width = frame.width;
                                let height = frame.height;
                                let codec = frame.codec;
                                let encoded = EncodedVideoFrame {
                                    width,
                                    height,
                                    data: frame.data,
                                };
                                let sess = guard.camera_session.get_or_insert_with(|| CameraSessionState {
                                    peer_device_id: from_device_id,
                                    session_id: session_str.clone(),
                                    active: true,
                                    facing: "back".to_string(),
                                    quality: 75,
                                    frame_counter: 0,
                                    last_frame: None,
                                    error: None,
                                });
                                sess.frame_counter = sess.frame_counter.saturating_add(1);
                                let seq = sess.frame_counter;
                                sess.last_frame = Some(encoded);
                                guard.notify_stream_frame("camera", &session_str, seq, width, height, codec);
                            }
                        }
                        MeshEvent::MediaStateUpdated {
                            from_device_id,
                            title,
                            artist,
                            album,
                            is_playing,
                            volume_percent,
                        } => {
                            if let Ok(mut guard) = shared.lock() {
                                guard.remote_media = Some(RemoteMediaState {
                                    from_device_id,
                                    title,
                                    artist,
                                    album,
                                    is_playing,
                                    volume_percent,
                                });
                                guard.notify_state_changed();
                            }
                        }
                        MeshEvent::MediaCommandReceived { from_device_id, command, volume_percent } => {
                            debug!(from = %from_device_id, command = %command, "Executing remote media command");
                            let media = Arc::clone(&runtime.media_controller);
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Err(err) = media.execute_command(&command, volume_percent) {
                                    warn!(error = %err, "Failed to execute local media command");
                                }
                            });
                        }
                        MeshEvent::CallStateUpdated {
                            from_device_id,
                            call_id,
                            state,
                            caller_name,
                            caller_number,
                        } => {
                            if let Ok(mut guard) = shared.lock() {
                                if state == "ended" || state == "dismiss" {
                                    guard.active_call = None;
                                } else {
                                    guard.active_call = Some(ActiveCallState {
                                        from_device_id,
                                        call_id,
                                        state,
                                        caller_name,
                                        caller_number,
                                    });
                                }
                                guard.notify_state_changed();
                            }
                        }
                        MeshEvent::RingRequested { from_device_id, enable, reason } => {
                            info!(from = %from_device_id, enable, reason = %reason, "RingDevice request received");
                            runtime.ring_controller.set_ringing(enable, &reason);
                            if let Ok(mut guard) = shared.lock() {
                                guard.ring_active = runtime.ring_controller.is_ringing();
                                guard.status_banner = if enable {
                                    Some(format!("Find My Device ring active ({reason})"))
                                } else {
                                    None
                                };
                                guard.notify_state_changed();
                            }
                        }
                        MeshEvent::OpenUrlRequested { from_device_id, url } => {
                            info!(from = %from_device_id, url = %url, "OpenUrl request received");
                            match open_url_in_browser(&url) {
                                Ok(validated) => {
                                    if let Ok(mut guard) = shared.lock() {
                                        guard.last_opened_url = Some(validated);
                                        guard.notify_state_changed();
                                    }
                                }
                                Err(err) => {
                                    warn!(error = %err, url = %url, "Rejected or failed to open URL");
                                }
                            }
                        }
                        MeshEvent::WifiDirectOfferReceived {
                            from_device_id,
                            active,
                            ssid,
                            host,
                            port,
                            ..
                        } => {
                            info!(
                                from = %from_device_id,
                                active,
                                ssid = %ssid,
                                host = %host,
                                port,
                                "Peer advertised Wi-Fi Direct direct link"
                            );
                        }
                    },
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Mesh event receiver lagged; refreshing snapshot");
                        refresh_tray_and_state(&mesh, &cfg.device_name, &runtime.tray_updater, &shared).await;
                    }
                    Err(RecvError::Closed) => {
                        info!("Mesh event bus closed; exiting daemon loop");
                        break;
                    }
                }
            }

            _ = battery_ticker.tick() => {
                let current = (runtime.read_battery)();
                if current != last_battery {
                    last_battery = current;
                    if let Err(err) = mesh
                        .update_local_battery(current.percent, current.is_charging, true)
                        .await
                    {
                        debug!(error = %err, "Failed to send battery presence update");
                    }
                }
                // Also broadcast local media session state if available
                let media = Arc::clone(&runtime.media_controller);
                if let Ok(Some(snap)) = tokio::task::spawn_blocking(move || media.read_media_state()).await {
                    let _ = mesh
                        .send_payload(
                            None,
                            PacketPayload::MediaState {
                                title: snap.title,
                                artist: snap.artist,
                                album: snap.album,
                                is_playing: snap.is_playing,
                                volume_percent: snap.volume_percent,
                            },
                        )
                        .await;
                }
            }
        }
    }

    info!("Shutting down Bifrost Desktop daemon...");
    mesh.shutdown().await;
    (runtime.shutdown)();
    info!("Bifrost Desktop stopped cleanly");
    if !headless {
        tauri_gui::request_app_exit(&shared);
    }
    Ok(())
}

fn spawn_file_send(
    mesh: MeshNodeHandle,
    shared: SharedState,
    path: PathBuf,
    target_device_id: Option<String>,
) {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let total_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

    tokio::spawn(async move {
        let peer_label = match &target_device_id {
            Some(id) => resolve_peer_name(&mesh, id).await,
            None => "All Devices".to_string(),
        };

        // Immediately show a preparing entry while SHA-256 hashing starts for large files.
        let prep_id = format!("preparing-{}", Uuid::new_v4());
        if let Ok(mut guard) = shared.lock() {
            guard.upsert_outgoing_progress(
                prep_id.clone(),
                file_name.clone(),
                peer_label.clone(),
                0,
                total_bytes,
                Some(path.clone()),
            );
        }

        let shared_progress = Arc::clone(&shared);
        let peer_label_progress = peer_label.clone();
        let path_progress = path.clone();
        let prep_id_progress = prep_id.clone();
        let mut real_tid_seen = false;
        let mut last_tid: Option<String> = None;

        let res = mesh
            .send_file_with_progress(
                path.clone(),
                None,
                target_device_id.clone(),
                |tid, fname, sent, total| {
                    last_tid = Some(tid.to_string());
                    if let Ok(mut guard) = shared_progress.lock() {
                        if !real_tid_seen {
                            real_tid_seen = true;
                            guard.active_transfers.remove(&prep_id_progress);
                        }
                        guard.upsert_outgoing_progress(
                            tid.to_string(),
                            fname.to_string(),
                            peer_label_progress.clone(),
                            sent,
                            total,
                            Some(path_progress.clone()),
                        );
                    }
                },
            )
            .await;

        match res {
            Ok(transfer_id) => {
                info!(transfer_id = %transfer_id, file = %file_name, "File transfer dispatched");
                if let Ok(mut guard) = shared.lock() {
                    guard.active_transfers.remove(&prep_id);
                    guard.upsert_outgoing_progress(
                        transfer_id,
                        file_name,
                        peer_label,
                        total_bytes,
                        total_bytes,
                        Some(path),
                    );
                }
            }
            Err(err) => {
                let is_cancelled = matches!(
                    &err,
                    bifrost_core::error::CoreError::Io(io_err)
                        if io_err.kind() == std::io::ErrorKind::Interrupted
                );
                if !is_cancelled {
                    error!(error = %err, file = %file_name, "Failed to send file");
                }
                if let Ok(mut guard) = shared.lock() {
                    guard.active_transfers.remove(&prep_id);
                    if !is_cancelled {
                        let fail_id = last_tid.unwrap_or(prep_id);
                        guard.complete_transfer(
                            &fail_id,
                            file_name,
                            TransferDirection::Outgoing,
                            peer_label,
                            total_bytes,
                            Some(path),
                            TransferState::Failed(err.to_string()),
                        );
                    }
                }
            }
        }
    });
}
