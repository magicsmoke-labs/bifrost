mod config;
mod platform;

use anyhow::{Context, Result};
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::{MeshEvent, MeshNode, MeshNodeConfig, MeshNodeHandle};
use bifrost_core::protocol::PlatformKind;
use config::{
    generate_pairing_key, help_text, init_config_file, load_config, parse_env_args, CliAction,
    APP_NAME, APP_VERSION,
};
use platform::{
    compute_png_rgba_alias_hash, init_platform, open_directory_in_file_manager, BatteryStatus,
    TrayCommand, TraySnapshot,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{interval, MissedTickBehavior};
use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;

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

async fn refresh_tray(
    mesh: &MeshNodeHandle,
    local_device_name: &str,
    tray_updater: &Arc<dyn Fn(TraySnapshot) + Send + Sync>,
) {
    let peers = mesh.connected_peers().await;
    let sync_paused = mesh.is_sync_paused().await;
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

#[tokio::main]
async fn main() -> Result<()> {
    let action = parse_env_args()?;
    match action {
        CliAction::PrintHelp => {
            print!("{}", help_text());
            return Ok(());
        }
        CliAction::PrintVersion => {
            println!("bifrost-desktop {APP_VERSION}");
            return Ok(());
        }
        CliAction::GenerateKey => {
            println!("{}", generate_pairing_key());
            return Ok(());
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
            return Ok(());
        }
        CliAction::Run {
            config_path,
            headless,
        } => {
            run_daemon(config_path, headless).await
        }
    }
}

async fn run_daemon(config_path: std::path::PathBuf, headless: bool) -> Result<()> {
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("bifrost_desktop=info,bifrost_core=info"));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .init();

    let cfg = load_config(&config_path)?;
    std::fs::create_dir_all(&cfg.download_dir).with_context(|| {
        format!(
            "Failed to create download directory {}",
            cfg.download_dir.display()
        )
    })?;

    let enable_tray = cfg.enable_tray && !headless;
    let mut runtime = init_platform(enable_tray, cfg.download_dir.clone())?;

    let listen_addr = cfg.parsed_listen_addr()?;
    info!(
        version = APP_VERSION,
        device_id = %cfg.device_id,
        device_name = %cfg.device_name,
        clipboard_mode = %runtime.clipboard_mode,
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
    };

    let (mesh, mut mesh_rx) = MeshNode::start(mesh_config)
        .await
        .context("Failed to start Bifrost mesh node")?;

    if let Some(bound) = mesh.local_listen_addr() {
        info!(addr = %bound, "Bifrost mesh Hub/Relay listening");
    }

    refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;

    let mut last_battery: BatteryStatus = (runtime.read_battery)();
    if let Err(err) = mesh
        .update_local_battery(last_battery.percent, last_battery.is_charging, true)
        .await
    {
        debug!(error = %err, "Initial battery presence update skipped");
    }

    let mut battery_ticker = interval(Duration::from_secs(60));
    battery_ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    // Consume immediate first tick so the next check happens in 60s
    battery_ticker.tick().await;

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                info!("Received Ctrl+C shutdown signal");
                break;
            }

            Some(local_clip) = runtime.clipboard_rx.recv() => {
                if mesh.is_sync_paused().await {
                    debug!("Sync paused; ignoring local clipboard update");
                    continue;
                }
                match mesh
                    .publish_local_clipboard_with_alias(
                        local_clip.mime,
                        local_clip.bytes,
                        local_clip.pixel_alias_hash,
                    )
                    .await
                {
                    Ok(true) => debug!(mime = local_clip.mime.as_str(), "Published local clipboard to mesh"),
                    Ok(false) => debug!("Suppressed duplicate/echo local clipboard event"),
                    Err(err) => warn!(error = %err, "Failed to publish local clipboard update"),
                }
            }

            Some(dismissed_key) = runtime.notif_dismiss_rx.recv() => {
                debug!(notif_key = %dismissed_key, "Local notification dismissed by user; syncing to mesh");
                if let Err(err) = mesh.dismiss_notification(dismissed_key).await {
                    warn!(error = %err, "Failed to broadcast notification dismissal");
                }
            }

            Some(tray_cmd) = runtime.tray_cmd_rx.recv() => {
                match tray_cmd {
                    TrayCommand::TogglePause => {
                        let currently_paused = mesh.is_sync_paused().await;
                        let next_paused = !currently_paused;
                        if let Err(err) = mesh.set_sync_paused(next_paused).await {
                            warn!(error = %err, "Failed to toggle sync pause state");
                        } else {
                            info!(sync_paused = next_paused, "Updated sync pause state");
                            refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;
                        }
                    }
                    TrayCommand::SendFile { path, target_device_id } => {
                        let mesh_clone = mesh.clone();
                        let file_display = path.display().to_string();
                        tokio::spawn(async move {
                            match mesh_clone.send_file(path, target_device_id.clone()).await {
                                Ok(transfer_id) => {
                                    info!(
                                        transfer_id = %transfer_id,
                                        file = %file_display,
                                        target = ?target_device_id,
                                        "File transfer dispatched"
                                    );
                                }
                                Err(err) => {
                                    error!(
                                        error = %err,
                                        file = %file_display,
                                        "Failed to send file"
                                    );
                                }
                            }
                        });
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

            mesh_res = mesh_rx.recv() => {
                match mesh_res {
                    Ok(event) => match event {
                        MeshEvent::PeerConnected { device_id, .. } => {
                            info!(peer = %device_id, "Peer connected");
                            refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;
                        }
                        MeshEvent::PeerPresenceUpdated(peer) => {
                            debug!(
                                peer = %peer.device_id,
                                name = %peer.device_name,
                                battery = ?peer.battery_percent,
                                "Peer presence updated"
                            );
                            refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;
                        }
                        MeshEvent::PeerDisconnected { device_id, reason } => {
                            info!(peer = %device_id, reason = %reason, "Peer disconnected");
                            refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;
                        }
                        MeshEvent::ClipboardReceived(payload) => {
                            if mesh.is_sync_paused().await {
                                debug!("Sync paused; ignoring incoming clipboard update");
                                continue;
                            }
                            // Pre-register decoded RGBA8 pixel alias hash for PNGs before OS write
                            // to close any race window with OS clipboard hooks.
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
                            if cfg.enable_notifications {
                                let notifications = Arc::clone(&runtime.notifications);
                                let key_bg = notif_key.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Err(err) = notifications.close_notification(&key_bg) {
                                        debug!(error = %err, notif_key = %key_bg, "Could not close desktop notification");
                                    }
                                })
                                .await;
                            }
                        }
                        MeshEvent::FileProgress {
                            transfer_id,
                            file_name,
                            received_bytes,
                            total_bytes,
                        } => {
                            debug!(
                                transfer_id = %transfer_id,
                                file = %file_name,
                                received_bytes,
                                total_bytes,
                                "Incoming file transfer progress"
                            );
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
                            if cfg.enable_notifications {
                                let notifications = Arc::clone(&runtime.notifications);
                                let key = format!("bifrost-file-{}", completed.transfer_id);
                                let title = format!("Received {} from {}", completed.file_name, peer_name);
                                let body = format!("Saved to {}", completed.final_path.display());
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Err(err) = notifications.show_notification(
                                        &key,
                                        APP_NAME,
                                        &title,
                                        &body,
                                        false,
                                    ) {
                                        warn!(error = %err, "Failed to show file received notification");
                                    }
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
                            if verified {
                                info!(
                                    transfer_id = %transfer_id,
                                    peer = %from_device_id,
                                    "Peer verified received file"
                                );
                            } else {
                                warn!(
                                    transfer_id = %transfer_id,
                                    peer = %from_device_id,
                                    error = ?ack_err,
                                    "Peer reported file transfer verification failure"
                                );
                            }
                        }
                    },
                    Err(RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Mesh event receiver lagged; refreshing tray snapshot");
                        refresh_tray(&mesh, &cfg.device_name, &runtime.tray_updater).await;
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
                    debug!(
                        percent = ?current.percent,
                        charging = ?current.is_charging,
                        "Local battery status changed; publishing presence update"
                    );
                    if let Err(err) = mesh
                        .update_local_battery(current.percent, current.is_charging, true)
                        .await
                    {
                        debug!(error = %err, "Failed to send battery presence update");
                    }
                }
            }
        }
    }

    info!("Shutting down Bifrost Desktop daemon...");
    mesh.shutdown().await;
    (runtime.shutdown)();
    info!("Bifrost Desktop stopped cleanly");
    Ok(())
}
