use crate::config::{DesktopConfig, APP_VERSION};
use crate::platform::pick_file_dialog;
use crate::state::{
    ActiveCallState, ClipboardHistoryItem, DecodedVideoFrame, MirroredNotification,
    RemoteMediaState, SharedState, TransferDirection, TransferRecord, TransferState, UiAction,
};
use crate::ui::{
    apply_hyperos_theme, card_frame, empty_state_card, page_header, paint_glowing_status_dot,
    pill_badge, sidebar_nav_pill, ACCENT, ACCENT_AMBER, ACCENT_GREEN, ACCENT_PURPLE, ACCENT_RED,
    BG_CARD, BG_CARD_ALT, BG_SIDEBAR, BG_WINDOW, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
};
use anyhow::Result;
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::PeerInfo;
use bifrost_core::protocol::{
    enumerate_local_pairing_urls, PacketPayload, PlatformKind, QrPairingPayload, TransportKind,
    DEFAULT_PORT, PROTOCOL_VERSION,
};
use eframe::egui::{
    self, Align, Color32, ColorImage, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    Rounding, Sense, Stroke, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use qrcode::{Color as QrColor, QrCode};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    MeshHub,
    Clipboard,
    FileTransfer,
    ScreenMirror,
    Notifications,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewerMode {
    Screen,
    Camera,
}

pub struct BifrostApp {
    shared: SharedState,
    action_tx: mpsc::UnboundedSender<UiAction>,
    active_tab: NavTab,
    window_visible: bool,
    pending_initial_hide: bool,
    quit_requested: bool,

    // Mesh Hub per-peer URL handoff inputs
    url_inputs: HashMap<String, String>,
    url_modal_peer: Option<String>,

    // Clipboard thumbnail texture cache keyed by ClipboardHistoryItem.id
    clipboard_textures: HashMap<u64, TextureHandle>,

    // File Transfer state
    selected_transfer_target: Option<String>,

    // Screen Mirroring & Remote Camera state
    viewer_mode: ViewerMode,
    selected_stream_peer: Option<String>,
    screen_fps: u8,
    screen_quality: u8,
    screen_max_width: u16,
    screen_texture: Option<TextureHandle>,
    last_screen_frame_seq: u64,
    camera_texture: Option<TextureHandle>,
    last_camera_frame_seq: u64,
    camera_facing: String,
    camera_quality: u8,
    pointer_drag_start: Option<(f32, f32)>,
    keyboard_input_text: String,

    // Notifications quick-reply inputs keyed by notif_key
    reply_inputs: HashMap<String, String>,
    media_volume_slider: u8,

    // Settings editor state
    settings_draft: DesktopConfig,
    settings_peer_urls_text: String,
    settings_download_dir_text: String,
    settings_saved_notice: Option<String>,
    qr_copy_notice: bool,
}

impl BifrostApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        shared: SharedState,
        action_tx: mpsc::UnboundedSender<UiAction>,
        start_minimized: bool,
    ) -> Self {
        apply_hyperos_theme(&cc.egui_ctx);

        let gui_hwnd = find_own_gui_hwnd();
        tracing::info!(
            start_minimized,
            gui_hwnd,
            "Initialized BifrostApp GUI viewport"
        );

        let initial_cfg = {
            let mut guard = shared.lock().expect("shared state mutex poisoned");
            guard.egui_ctx = Some(cc.egui_ctx.clone());
            guard.gui_hwnd = gui_hwnd;
            guard.gui_visible = !start_minimized;
            guard.config.clone()
        };

        let peer_urls_text = initial_cfg.peer_urls.join("\n");
        let download_dir_text = initial_cfg.download_dir.to_string_lossy().to_string();

        Self {
            shared,
            action_tx,
            active_tab: NavTab::MeshHub,
            window_visible: !start_minimized,
            pending_initial_hide: start_minimized,
            quit_requested: false,
            url_inputs: HashMap::new(),
            url_modal_peer: None,
            clipboard_textures: HashMap::new(),
            selected_transfer_target: None,
            viewer_mode: ViewerMode::Screen,
            selected_stream_peer: None,
            screen_fps: 20,
            screen_quality: 70,
            screen_max_width: 1080,
            screen_texture: None,
            last_screen_frame_seq: 0,
            camera_texture: None,
            last_camera_frame_seq: 0,
            camera_facing: "back".to_string(),
            camera_quality: 75,
            pointer_drag_start: None,
            keyboard_input_text: String::new(),
            reply_inputs: HashMap::new(),
            media_volume_slider: 60,
            settings_draft: initial_cfg,
            settings_peer_urls_text: peer_urls_text,
            settings_download_dir_text: download_dir_text,
            settings_saved_notice: None,
            qr_copy_notice: false,
        }
    }

    fn send_action(&self, action: UiAction) {
        let _ = self.action_tx.send(action);
    }

    fn handle_lifecycle(&mut self, ctx: &egui::Context) -> bool {
        let (pending_vis, quit_req, hwnd) = {
            if let Ok(mut guard) = self.shared.lock() {
                if guard.gui_hwnd == 0 {
                    guard.gui_hwnd = find_own_gui_hwnd();
                }
                let pv = guard.gui_pending_visibility.take();
                let q = guard.gui_quit_requested;
                (pv, q, guard.gui_hwnd)
            } else {
                (None, false, 0)
            }
        };

        if quit_req {
            self.quit_requested = true;
            if let Ok(mut guard) = self.shared.lock() {
                guard.gui_visible = false;
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return false;
        }

        // eframe 0.29 unconditionally calls `window.set_visible(true)` inside
        // `EpiIntegration::post_rendering` at the end of Frame 1, right BEFORE
        // `handle_viewport_output`. Emitting `ViewportCommand::Visible(false)` INSIDE
        // Frame 1's `update()` guarantees `handle_viewport_output` immediately hides
        // the window again when launched with `--minimized` (and we still render Frame 1
        // below so no blank rectangle ever appears).
        if self.pending_initial_hide {
            self.pending_initial_hide = false;
            self.window_visible = false;
            if let Ok(mut guard) = self.shared.lock() {
                guard.gui_visible = false;
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            return true;
        }

        if let Some(vis) = pending_vis {
            self.window_visible = vis;
            if let Ok(mut guard) = self.shared.lock() {
                guard.gui_visible = vis;
            }
            ctx.send_viewport_cmd(ViewportCommand::Visible(vis));
            if vis {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                ctx.request_repaint();
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_requested {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.window_visible = false;
            if let Ok(mut guard) = self.shared.lock() {
                guard.gui_visible = false;
            }
            #[cfg(target_os = "windows")]
            if hwnd != 0 {
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                        hwnd as windows_sys::Win32::Foundation::HWND,
                        windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
            return false;
        }

        // If Windows made the window visible externally (e.g. startup/Alt-Tab/taskbar),
        // never skip rendering and leave a black rectangle: sync visibility and paint!
        #[cfg(target_os = "windows")]
        if !self.window_visible && hwnd != 0 {
            let os_visible = unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(
                    hwnd as windows_sys::Win32::Foundation::HWND,
                ) != 0
            };
            if os_visible {
                self.window_visible = true;
                if let Ok(mut guard) = self.shared.lock() {
                    guard.gui_visible = true;
                }
            }
        }

        self.window_visible
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        for file in dropped {
            if let Some(path) = file.path {
                self.send_action(UiAction::SendFile {
                    path,
                    target_device_id: self.selected_transfer_target.clone(),
                });
                self.active_tab = NavTab::FileTransfer;
            }
        }
    }

    fn render_sidebar(&mut self, ctx: &egui::Context, peer_count: usize, sync_paused: bool, notif_count: usize) {
        egui::SidePanel::left("bifrost_sidebar")
            .resizable(false)
            .exact_width(224.0)
            .frame(
                Frame::none()
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(14.0, 18.0))
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Bifrost")
                            .font(FontId::proportional(20.0))
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    pill_badge(ui, &format!("v{APP_VERSION}"), BG_CARD_ALT, TEXT_MUTED);
                });
                ui.add_space(10.0);

                let status_label = if sync_paused {
                    "Sync Paused".to_string()
                } else if peer_count == 1 {
                    "1 device online".to_string()
                } else {
                    format!("{peer_count} devices online")
                };
                let status_color = if sync_paused {
                    ACCENT_AMBER
                } else if peer_count > 0 {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                };
                ui.horizontal(|ui| {
                    paint_glowing_status_dot(ui, peer_count > 0, sync_paused);
                    ui.label(RichText::new(status_label).size(12.5).color(status_color));
                });

                ui.add_space(16.0);
                ui.separator();
                ui.add_space(12.0);

                let nav_items: [(NavTab, &str, &str, Option<usize>); 6] = [
                    (NavTab::MeshHub, "◈", "Mesh Hub", Some(peer_count)),
                    (NavTab::Clipboard, "⧉", "Clipboard Hub", None),
                    (NavTab::FileTransfer, "⇅", "File Transfer", None),
                    (NavTab::ScreenMirror, "▣", "Screen & Camera", None),
                    (NavTab::Notifications, "◉", "Notifs & Media", Some(notif_count)),
                    (NavTab::Settings, "⚙", "Settings & QR", None),
                ];

                for (tab, icon, label, badge) in nav_items {
                    let selected = self.active_tab == tab;
                    if sidebar_nav_pill(ui, icon, label, badge, selected).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(4.0);
                }

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Runs in system tray when closed")
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                        });
                    ui.add_space(8.0);
                    let pause_label = if sync_paused {
                        "▶  Resume Sync"
                    } else {
                        "⏸  Pause Sync"
                    };
                    let pause_btn = egui::Button::new(
                        RichText::new(pause_label)
                            .size(12.5)
                            .strong()
                            .color(if sync_paused { ACCENT_AMBER } else { TEXT_PRIMARY }),
                    )
                    .fill(BG_CARD_ALT)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .rounding(Rounding::same(10.0))
                    .min_size(Vec2::new(ui.available_width(), 34.0));
                    if ui.add(pause_btn).clicked() {
                        self.send_action(UiAction::TogglePause);
                    }
                });
            });
    }

    // =========================================================================
    // View 1: Mesh Hub (Devices)
    // =========================================================================
    fn render_mesh_hub(&mut self, ui: &mut egui::Ui, peers: &[PeerInfo], listen_addr: Option<&str>) {
        page_header(
            ui,
            "Mesh Hub",
            "Connected devices across LAN and Tailscale. Drop files anywhere to send.",
            |ui| {
                if let Some(addr) = listen_addr {
                    pill_badge(ui, &format!("Hub: {addr}"), BG_CARD_ALT, TEXT_MUTED);
                }
            },
        );

        if peers.is_empty() {
            empty_state_card(
                ui,
                "◈",
                "No devices connected yet",
                "Scan the desktop QR code from Bifrost Android or add peer endpoints in Settings.",
            );
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Open QR Pairing")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .rounding(Rounding::same(10.0))
                        .min_size(Vec2::new(160.0, 36.0)),
                    )
                    .clicked()
                {
                    self.active_tab = NavTab::Settings;
                }
            });
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for peer in peers {
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let os_label = match peer.platform {
                            PlatformKind::Windows => "Windows",
                            PlatformKind::Linux => "Linux",
                            PlatformKind::Android => "Android",
                        };
                        ui.label(
                            RichText::new(&peer.device_name)
                                .size(16.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        pill_badge(ui, os_label, BG_CARD_ALT, ACCENT);

                        let (tx_label, tx_color) = match peer.transport_kind {
                            TransportKind::Lan => ("LAN", ACCENT_GREEN),
                            TransportKind::Tailscale => ("Tailscale", ACCENT_PURPLE),
                            TransportKind::Wan => ("WAN", ACCENT_AMBER),
                            TransportKind::Relay => ("Relay", TEXT_MUTED),
                        };
                        pill_badge(ui, tx_label, BG_CARD_ALT, tx_color);

                        if let Some(rtt) = peer.rtt_ms {
                            pill_badge(ui, &format!("{rtt} ms"), BG_CARD_ALT, TEXT_MUTED);
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let bat_text = match (peer.battery_percent, peer.is_charging) {
                                (Some(pct), Some(true)) => format!("⚡ {pct}%"),
                                (Some(pct), _) => format!("🔋 {pct}%"),
                                (None, Some(true)) => "⚡ AC".to_string(),
                                (None, _) => "AC".to_string(),
                            };
                            ui.label(RichText::new(bat_text).size(13.0).color(TEXT_PRIMARY));
                        });
                    });

                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "ID: {}  •  v{}  •  Clipboard: {}",
                            peer.device_id, peer.app_version, peer.clipboard_mode
                        ))
                        .size(11.5)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(10.0);

                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Mirror Screen").clicked() {
                            self.selected_stream_peer = Some(peer.device_id.clone());
                            self.viewer_mode = ViewerMode::Screen;
                            self.active_tab = NavTab::ScreenMirror;
                            self.send_action(UiAction::StartScreenMirror {
                                target_device_id: peer.device_id.clone(),
                                max_width: self.screen_max_width,
                                fps: self.screen_fps,
                                quality: self.screen_quality,
                            });
                        }
                        if ui.button("Send File").clicked() {
                            let target = Some(peer.device_id.clone());
                            if let Some(path) = pick_file_dialog() {
                                self.send_action(UiAction::SendFile {
                                    path,
                                    target_device_id: target,
                                });
                                self.active_tab = NavTab::FileTransfer;
                            }
                        }
                        if ui.button("Remote Camera").clicked() {
                            self.selected_stream_peer = Some(peer.device_id.clone());
                            self.viewer_mode = ViewerMode::Camera;
                            self.active_tab = NavTab::ScreenMirror;
                            self.send_action(UiAction::StartCamera {
                                target_device_id: peer.device_id.clone(),
                                facing: self.camera_facing.clone(),
                                quality: self.camera_quality,
                            });
                        }
                        if ui.button("Find / Ring Device").clicked() {
                            self.send_action(UiAction::RingPeer {
                                target_device_id: peer.device_id.clone(),
                                enable: true,
                                reason: "Find My Device".to_string(),
                            });
                        }
                        if ui.button("Stop Ring").clicked() {
                            self.send_action(UiAction::RingPeer {
                                target_device_id: peer.device_id.clone(),
                                enable: false,
                                reason: "Stopped".to_string(),
                            });
                        }
                        if ui.button("Open URL").clicked() {
                            if self.url_modal_peer.as_deref() == Some(&peer.device_id) {
                                self.url_modal_peer = None;
                            } else {
                                self.url_modal_peer = Some(peer.device_id.clone());
                            }
                        }
                    });

                    if self.url_modal_peer.as_deref() == Some(&peer.device_id) {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let url_buf = self
                                .url_inputs
                                .entry(peer.device_id.clone())
                                .or_insert_with(|| "https://".to_string());
                            ui.add(
                                egui::TextEdit::singleline(url_buf)
                                    .desired_width(340.0)
                                    .hint_text("https://example.com"),
                            );
                            if ui.button("Send URL").clicked() {
                                let url = url_buf.trim().to_string();
                                if !url.is_empty() {
                                    self.send_action(UiAction::OpenUrlOnPeer {
                                        target_device_id: peer.device_id.clone(),
                                        url,
                                    });
                                    self.url_modal_peer = None;
                                }
                            }
                        });
                    }
                });
                ui.add_space(8.0);
            }
        });
    }

    // =========================================================================
    // View 2: Clipboard Hub
    // =========================================================================
    fn render_clipboard_hub(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        history: &[ClipboardHistoryItem],
        sync_paused: bool,
    ) {
        page_header(
            ui,
            "Clipboard Hub",
            "Live bidirectional text & PNG image clipboard history (last 50 entries).",
            |ui| {
                if ui.button("Clear History").clicked() {
                    self.clipboard_textures.clear();
                    self.send_action(UiAction::ClearClipboardHistory);
                }
                let pause_lbl = if sync_paused {
                    "Resume Sync"
                } else {
                    "Pause Sync"
                };
                if ui.button(pause_lbl).clicked() {
                    self.send_action(UiAction::TogglePause);
                }
            },
        );

        // Prune stale thumbnail textures
        let active_ids: std::collections::HashSet<u64> = history.iter().map(|h| h.id).collect();
        self.clipboard_textures.retain(|id, _| active_ids.contains(id));

        if history.is_empty() {
            empty_state_card(
                ui,
                "⧉",
                "Clipboard history is empty",
                "Copy text or an image on any connected device to sync it here instantly.",
            );
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for item in history {
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let kind = match item.mime {
                            ClipboardMime::PlainText => "TEXT",
                            ClipboardMime::ImagePng => "PNG IMAGE",
                        };
                        pill_badge(ui, kind, BG_CARD_ALT, ACCENT);
                        ui.label(
                            RichText::new(format!(
                                "From {}  •  {} bytes",
                                item.from_device,
                                item.bytes.len()
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Re-Copy").clicked() {
                                self.send_action(UiAction::CopyClipboardEntry {
                                    mime: item.mime,
                                    bytes: item.bytes.clone(),
                                });
                            }
                        });
                    });
                    ui.add_space(6.0);

                    match item.mime {
                        ClipboardMime::PlainText => {
                            let preview = item
                                .text_preview
                                .as_deref()
                                .unwrap_or("")
                                .chars()
                                .take(400)
                                .collect::<String>();
                            ui.label(RichText::new(preview).size(13.0).color(TEXT_PRIMARY));
                        }
                        ClipboardMime::ImagePng => {
                            if !self.clipboard_textures.contains_key(&item.id) {
                                if let Ok(img) = image::load_from_memory(&item.bytes) {
                                    let thumb = img.thumbnail(320, 180).to_rgba8();
                                    let size = [thumb.width() as usize, thumb.height() as usize];
                                    let color_img =
                                        ColorImage::from_rgba_unmultiplied(size, thumb.as_raw());
                                    let handle = ctx.load_texture(
                                        format!("clip_thumb_{}", item.id),
                                        color_img,
                                        TextureOptions::LINEAR,
                                    );
                                    self.clipboard_textures.insert(item.id, handle);
                                }
                            }
                            if let Some(tex) = self.clipboard_textures.get(&item.id) {
                                let sz = tex.size_vec2();
                                let scale = (260.0 / sz.x.max(1.0)).min(150.0 / sz.y.max(1.0)).min(1.0);
                                ui.image((tex.id(), sz * scale));
                            } else {
                                ui.label(
                                    RichText::new("(PNG image preview unavailable)")
                                        .color(TEXT_MUTED),
                                );
                            }
                        }
                    }
                });
                ui.add_space(6.0);
            }
        });
    }

    // =========================================================================
    // View 3: File Transfer
    // =========================================================================
    fn render_file_transfer(
        &mut self,
        ui: &mut egui::Ui,
        peers: &[PeerInfo],
        active: &[TransferRecord],
        history: &[TransferRecord],
    ) {
        page_header(
            ui,
            "File Transfer",
            "Streamed, SHA-256 verified file transfers across your devices.",
            |ui| {
                if ui.button("Open Downloads Folder").clicked() {
                    self.send_action(UiAction::OpenDownloads);
                }
            },
        );

        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Target Device:").color(TEXT_MUTED));
                let selected_label = self
                    .selected_transfer_target
                    .as_deref()
                    .and_then(|id| peers.iter().find(|p| p.device_id == id))
                    .map(|p| p.device_name.as_str())
                    .unwrap_or("All Connected Devices");

                egui::ComboBox::from_id_salt("transfer_target_combo")
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.selected_transfer_target,
                            None,
                            "All Connected Devices",
                        );
                        for p in peers {
                            ui.selectable_value(
                                &mut self.selected_transfer_target,
                                Some(p.device_id.clone()),
                                &p.device_name,
                            );
                        }
                    });

                if ui.button("Choose File to Send...").clicked() {
                    if let Some(path) = pick_file_dialog() {
                        self.send_action(UiAction::SendFile {
                            path,
                            target_device_id: self.selected_transfer_target.clone(),
                        });
                    }
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Tip: Drag and drop any file onto this window to send immediately.")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
        });

        ui.add_space(12.0);
        ui.label(RichText::new("Active Transfers").strong().color(TEXT_PRIMARY));
        ui.add_space(4.0);

        if active.is_empty() {
            ui.label(RichText::new("No active file transfers.").size(12.5).color(TEXT_MUTED));
        } else {
            for tr in active {
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let dir = match tr.direction {
                            TransferDirection::Outgoing => "↑ Sending",
                            TransferDirection::Incoming => "↓ Receiving",
                        };
                        ui.label(RichText::new(format!("{dir} {}", tr.file_name)).strong());
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Cancel").clicked() {
                                self.send_action(UiAction::CancelTransfer {
                                    transfer_id: tr.transfer_id.clone(),
                                });
                            }
                            ui.label(
                                RichText::new(format!("{:.2} MB/s", tr.speed_mbps))
                                    .color(ACCENT),
                            );
                        });
                    });
                    let frac = if tr.total_bytes > 0 {
                        (tr.transferred_bytes as f32 / tr.total_bytes as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .show_percentage()
                            .desired_width(ui.available_width()),
                    );
                });
                ui.add_space(4.0);
            }
        }

        ui.add_space(12.0);
        ui.label(RichText::new("Transfer History").strong().color(TEXT_PRIMARY));
        ui.add_space(4.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            if history.is_empty() {
                empty_state_card(
                    ui,
                    "⇅",
                    "No completed transfers yet",
                    "Drag and drop any file onto this window or click Choose File to Send.",
                );
            }
            for tr in history {
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let dir = match tr.direction {
                            TransferDirection::Outgoing => "↑",
                            TransferDirection::Incoming => "↓",
                        };
                        ui.label(RichText::new(format!("{dir} {}", tr.file_name)).strong());
                        ui.label(
                            RichText::new(format!(
                                "{}  •  {:.2} MB",
                                tr.peer_name,
                                (tr.total_bytes as f64) / (1024.0 * 1024.0)
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (lbl, col) = match &tr.state {
                                TransferState::Completed => ("Completed", ACCENT_GREEN),
                                TransferState::Cancelled(_) => ("Cancelled", ACCENT_AMBER),
                                TransferState::Failed(_) => ("Failed", ACCENT_RED),
                                TransferState::InProgress => ("In Progress", ACCENT),
                            };
                            pill_badge(ui, lbl, BG_CARD_ALT, col);
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });
    }

    // =========================================================================
    // View 4: Screen Mirroring Viewer (Home Screen+) & Remote Camera
    // =========================================================================
    fn render_screen_and_camera(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        peers: &[PeerInfo],
        screen_session: Option<crate::state::ScreenSessionState>,
        camera_session: Option<crate::state::CameraSessionState>,
    ) {
        // Default selected peer if none selected yet
        if self.selected_stream_peer.is_none() {
            if let Some(first) = peers
                .iter()
                .find(|p| p.platform == PlatformKind::Android)
                .or_else(|| peers.first())
            {
                self.selected_stream_peer = Some(first.device_id.clone());
            }
        }

        page_header(
            ui,
            "Screen Mirror & Remote Camera",
            "Low-latency Home Screen+ mirroring with remote touch & camera capture.",
            |ui| {
                ui.selectable_value(&mut self.viewer_mode, ViewerMode::Camera, "Remote Camera");
                ui.selectable_value(&mut self.viewer_mode, ViewerMode::Screen, "Home Screen+");
            },
        );

        // Top control strip
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Device:").color(TEXT_MUTED));
                let sel_name = self
                    .selected_stream_peer
                    .as_deref()
                    .and_then(|id| peers.iter().find(|p| p.device_id == id))
                    .map(|p| p.device_name.as_str())
                    .unwrap_or("Select peer");
                egui::ComboBox::from_id_salt("stream_peer_combo")
                    .selected_text(sel_name)
                    .show_ui(ui, |ui| {
                        for p in peers {
                            ui.selectable_value(
                                &mut self.selected_stream_peer,
                                Some(p.device_id.clone()),
                                &p.device_name,
                            );
                        }
                    });

                match self.viewer_mode {
                    ViewerMode::Screen => {
                        ui.label(RichText::new("FPS:").color(TEXT_MUTED));
                        ui.add(egui::Slider::new(&mut self.screen_fps, 5..=30).show_value(true));
                        ui.label(RichText::new("Quality:").color(TEXT_MUTED));
                        ui.add(egui::Slider::new(&mut self.screen_quality, 30..=95).show_value(true));

                        let is_active = screen_session.as_ref().map(|s| s.active).unwrap_or(false);
                        if is_active {
                            if let Some(sess) = &screen_session {
                                if ui.button("Apply").clicked() {
                                    self.send_action(UiAction::ConfigureScreenMirror {
                                        target_device_id: sess.peer_device_id.clone(),
                                        session_id: sess.session_id.clone(),
                                        max_width: self.screen_max_width,
                                        fps: self.screen_fps,
                                        quality: self.screen_quality,
                                    });
                                }
                                if ui.button("Stop Stream").clicked() {
                                    self.send_action(UiAction::StopScreenMirror {
                                        target_device_id: sess.peer_device_id.clone(),
                                        session_id: sess.session_id.clone(),
                                    });
                                }
                            }
                        } else if ui.button("Start Stream").clicked() {
                            if let Some(peer_id) = self.selected_stream_peer.clone() {
                                self.send_action(UiAction::StartScreenMirror {
                                    target_device_id: peer_id,
                                    max_width: self.screen_max_width,
                                    fps: self.screen_fps,
                                    quality: self.screen_quality,
                                });
                            }
                        }
                    }
                    ViewerMode::Camera => {
                        let is_active = camera_session.as_ref().map(|s| s.active).unwrap_or(false);
                        if is_active {
                            if let Some(sess) = &camera_session {
                                if ui.button("Switch Front/Rear").clicked() {
                                    let next_facing = if self.camera_facing == "back" {
                                        "front".to_string()
                                    } else {
                                        "back".to_string()
                                    };
                                    self.camera_facing = next_facing.clone();
                                    self.send_action(UiAction::SwitchCamera {
                                        target_device_id: sess.peer_device_id.clone(),
                                        session_id: sess.session_id.clone(),
                                        facing: next_facing,
                                    });
                                }
                                if ui.button("Capture Photo to PC").clicked() {
                                    self.send_action(UiAction::CapturePhoto {
                                        target_device_id: sess.peer_device_id.clone(),
                                        session_id: sess.session_id.clone(),
                                    });
                                }
                                if ui.button("Stop Camera").clicked() {
                                    self.send_action(UiAction::StopCamera {
                                        target_device_id: sess.peer_device_id.clone(),
                                        session_id: sess.session_id.clone(),
                                    });
                                }
                            }
                        } else if ui.button("Start Camera Preview").clicked() {
                            if let Some(peer_id) = self.selected_stream_peer.clone() {
                                self.send_action(UiAction::StartCamera {
                                    target_device_id: peer_id,
                                    facing: self.camera_facing.clone(),
                                    quality: self.camera_quality,
                                });
                            }
                        }
                    }
                }
            });
        });

        ui.add_space(8.0);

        match self.viewer_mode {
            ViewerMode::Screen => {
                if let Some(err) = screen_session.as_ref().and_then(|s| s.error.as_deref()) {
                    ui.label(RichText::new(format!("Stream error: {err}")).color(ACCENT_RED));
                }

                // Upload latest decoded frame into reusable TextureHandle
                if let Some(sess) = &screen_session {
                    if sess.frame_counter != self.last_screen_frame_seq {
                        if let Some(frame) = &sess.last_frame {
                            update_video_texture(
                                ctx,
                                &mut self.screen_texture,
                                "bifrost_screen_frame",
                                frame,
                            );
                            self.last_screen_frame_seq = sess.frame_counter;
                        }
                    }
                }

                let avail = Vec2::new(ui.available_width(), (ui.available_height() - 88.0).max(200.0));
                card_frame().show(ui, |ui| {
                    ui.set_min_size(avail);
                    ui.centered_and_justified(|ui| {
                        if let Some(tex) = &self.screen_texture {
                            let tex_sz = tex.size_vec2();
                            let scale = (avail.x / tex_sz.x.max(1.0))
                                .min(avail.y / tex_sz.y.max(1.0))
                                .min(1.0);
                            let draw_sz = tex_sz * scale;
                            let (rect, response) =
                                ui.allocate_exact_size(draw_sz, Sense::click_and_drag());
                            ui.painter().image(
                                tex.id(),
                                rect,
                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );

                            if let Some(sess) = &screen_session {
                                self.handle_canvas_input(ui, rect, &response, &sess.peer_device_id, &sess.session_id);
                            }
                        } else {
                            ui.label(
                                RichText::new("Click 'Start Stream' to mirror your Android screen.")
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                });

                // Bottom quick nav + keyboard input bar
                ui.add_space(6.0);
                if let Some(sess) = &screen_session {
                    let peer_id = sess.peer_device_id.clone();
                    let sid = sess.session_id.clone();
                    ui.horizontal_wrapped(|ui| {
                        for (label, kind) in [
                            ("◀ Back", "nav_back"),
                            ("● Home", "nav_home"),
                            ("▢ Recents", "nav_recents"),
                            ("🔒 Lock/Unlock", "nav_lock"),
                        ] {
                            if ui.button(label).clicked() {
                                self.send_nav_input(&peer_id, &sid, kind);
                            }
                        }
                        ui.separator();
                        ui.add(
                            egui::TextEdit::singleline(&mut self.keyboard_input_text)
                                .desired_width(220.0)
                                .hint_text("Type text to send to phone..."),
                        );
                        if ui.button("Send Text").clicked() && !self.keyboard_input_text.is_empty() {
                            let text = std::mem::take(&mut self.keyboard_input_text);
                            self.send_action(UiAction::SendInputEvent {
                                target_device_id: peer_id.clone(),
                                payload: PacketPayload::InputEvent {
                                    session_id: sid.clone(),
                                    kind: "text".to_string(),
                                    norm_x: 0.0,
                                    norm_y: 0.0,
                                    end_norm_x: 0.0,
                                    end_norm_y: 0.0,
                                    duration_ms: 0,
                                    scroll_dx: 0.0,
                                    scroll_dy: 0.0,
                                    key_code: None,
                                    text: Some(text),
                                },
                            });
                        }
                        if ui.button("Enter").clicked() {
                            self.send_action(UiAction::SendInputEvent {
                                target_device_id: peer_id,
                                payload: PacketPayload::InputEvent {
                                    session_id: sid,
                                    kind: "key".to_string(),
                                    norm_x: 0.0,
                                    norm_y: 0.0,
                                    end_norm_x: 0.0,
                                    end_norm_y: 0.0,
                                    duration_ms: 0,
                                    scroll_dx: 0.0,
                                    scroll_dy: 0.0,
                                    key_code: Some(66), // Android KEYCODE_ENTER
                                    text: None,
                                },
                            });
                        }
                    });
                }
            }
            ViewerMode::Camera => {
                if let Some(err) = camera_session.as_ref().and_then(|s| s.error.as_deref()) {
                    ui.label(RichText::new(format!("Camera error: {err}")).color(ACCENT_RED));
                }
                if let Some(sess) = &camera_session {
                    if sess.frame_counter != self.last_camera_frame_seq {
                        if let Some(frame) = &sess.last_frame {
                            update_video_texture(
                                ctx,
                                &mut self.camera_texture,
                                "bifrost_camera_frame",
                                frame,
                            );
                            self.last_camera_frame_seq = sess.frame_counter;
                        }
                    }
                }
                let avail = Vec2::new(ui.available_width(), (ui.available_height() - 24.0).max(200.0));
                card_frame().show(ui, |ui| {
                    ui.set_min_size(avail);
                    ui.centered_and_justified(|ui| {
                        if let Some(tex) = &self.camera_texture {
                            let tex_sz = tex.size_vec2();
                            let scale = (avail.x / tex_sz.x.max(1.0))
                                .min(avail.y / tex_sz.y.max(1.0))
                                .min(1.0);
                            ui.image((tex.id(), tex_sz * scale));
                        } else {
                            ui.label(
                                RichText::new("Click 'Start Camera Preview' to stream your Android camera.")
                                    .color(TEXT_MUTED),
                            );
                        }
                    });
                });
            }
        }
    }

    fn handle_canvas_input(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        response: &egui::Response,
        peer_id: &str,
        session_id: &str,
    ) {
        let to_norm = |pos: Pos2| -> (f32, f32) {
            let nx = ((pos.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
            let ny = ((pos.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
            (nx, ny)
        };

        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                self.pointer_drag_start = Some(to_norm(pos));
            }
        }
        if response.drag_stopped() {
            if let (Some((sx, sy)), Some(pos)) =
                (self.pointer_drag_start.take(), response.interact_pointer_pos())
            {
                let (ex, ey) = to_norm(pos);
                let dist = ((ex - sx).powi(2) + (ey - sy).powi(2)).sqrt();
                let (kind, duration_ms) = if dist < 0.02 {
                    ("tap", 50)
                } else {
                    ("swipe", 220)
                };
                self.send_action(UiAction::SendInputEvent {
                    target_device_id: peer_id.to_string(),
                    payload: PacketPayload::InputEvent {
                        session_id: session_id.to_string(),
                        kind: kind.to_string(),
                        norm_x: sx,
                        norm_y: sy,
                        end_norm_x: ex,
                        end_norm_y: ey,
                        duration_ms,
                        scroll_dx: 0.0,
                        scroll_dy: 0.0,
                        key_code: None,
                        text: None,
                    },
                });
            }
        } else if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let (nx, ny) = to_norm(pos);
                self.send_action(UiAction::SendInputEvent {
                    target_device_id: peer_id.to_string(),
                    payload: PacketPayload::InputEvent {
                        session_id: session_id.to_string(),
                        kind: "tap".to_string(),
                        norm_x: nx,
                        norm_y: ny,
                        end_norm_x: nx,
                        end_norm_y: ny,
                        duration_ms: 50,
                        scroll_dx: 0.0,
                        scroll_dy: 0.0,
                        key_code: None,
                        text: None,
                    },
                });
            }
        }

        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta);
            if scroll.length_sq() > 1.0 {
                let (nx, ny) = ui
                    .input(|i| i.pointer.hover_pos())
                    .map(to_norm)
                    .unwrap_or((0.5, 0.5));
                self.send_action(UiAction::SendInputEvent {
                    target_device_id: peer_id.to_string(),
                    payload: PacketPayload::InputEvent {
                        session_id: session_id.to_string(),
                        kind: "scroll".to_string(),
                        norm_x: nx,
                        norm_y: ny,
                        end_norm_x: nx,
                        end_norm_y: ny,
                        duration_ms: 100,
                        scroll_dx: scroll.x,
                        scroll_dy: scroll.y,
                        key_code: None,
                        text: None,
                    },
                });
            }
        }
    }

    fn send_nav_input(&self, peer_id: &str, session_id: &str, kind: &str) {
        self.send_action(UiAction::SendInputEvent {
            target_device_id: peer_id.to_string(),
            payload: PacketPayload::InputEvent {
                session_id: session_id.to_string(),
                kind: kind.to_string(),
                norm_x: 0.0,
                norm_y: 0.0,
                end_norm_x: 0.0,
                end_norm_y: 0.0,
                duration_ms: 0,
                scroll_dx: 0.0,
                scroll_dy: 0.0,
                key_code: None,
                text: None,
            },
        });
    }

    // =========================================================================
    // View 5: Notifications, Calls & Media Bar
    // =========================================================================
    fn render_notifications_and_media(
        &mut self,
        ui: &mut egui::Ui,
        active_call: Option<&ActiveCallState>,
        remote_media: Option<&RemoteMediaState>,
        notifications: &[MirroredNotification],
    ) {
        page_header(
            ui,
            "Notifications, Calls & Media",
            "Mirrored Android alerts, quick-replies, call controls, and cross-device media.",
            |_| {},
        );

        // Active / Incoming Call Banner
        if let Some(call) = active_call {
            Frame::none()
                .fill(Color32::from_rgb(56, 26, 36))
                .stroke(Stroke::new(1.0_f32, ACCENT_RED))
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "📞 {} ({})",
                                    if call.caller_name.is_empty() {
                                        "Incoming Call"
                                    } else {
                                        &call.caller_name
                                    },
                                    call.state
                                ))
                                .size(15.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                            );
                            if !call.caller_number.is_empty() {
                                ui.label(RichText::new(&call.caller_number).color(TEXT_MUTED));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            for (label, act) in [
                                ("Dismiss", "dismiss"),
                                ("Decline", "decline"),
                                ("Mute Ring", "mute_ring"),
                            ] {
                                if ui.button(label).clicked() {
                                    self.send_action(UiAction::SendCallAction {
                                        target_device_id: call.from_device_id.clone(),
                                        call_id: call.call_id.clone(),
                                        state: act.to_string(),
                                        caller_name: call.caller_name.clone(),
                                        caller_number: call.caller_number.clone(),
                                    });
                                }
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        // Cross-Device Media Controller
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let (title, subtitle, is_playing, target_peer) = if let Some(m) = remote_media {
                if let Some(v) = m.volume_percent {
                    self.media_volume_slider = v;
                }
                let sub = match (m.artist.is_empty(), m.album.is_empty()) {
                    (false, false) => format!("{} — {}", m.artist, m.album),
                    (false, true) => m.artist.clone(),
                    (true, false) => m.album.clone(),
                    (true, true) => String::new(),
                };
                (
                    if m.title.is_empty() {
                        "No media playing"
                    } else {
                        m.title.as_str()
                    },
                    sub,
                    m.is_playing,
                    Some(m.from_device_id.clone()),
                )
            } else {
                ("No active remote media session", String::new(), false, None)
            };

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(14.5).strong().color(TEXT_PRIMARY));
                    if !subtitle.is_empty() {
                        ui.label(RichText::new(subtitle).size(12.0).color(TEXT_MUTED));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("⏭ Next").clicked() {
                        self.send_action(UiAction::SendMediaCommand {
                            target_device_id: target_peer.clone(),
                            command: "next".to_string(),
                            volume_percent: None,
                        });
                    }
                    let pp = if is_playing { "⏸ Pause" } else { "▶ Play" };
                    if ui.button(pp).clicked() {
                        self.send_action(UiAction::SendMediaCommand {
                            target_device_id: target_peer.clone(),
                            command: "play_pause".to_string(),
                            volume_percent: None,
                        });
                    }
                    if ui.button("⏮ Prev").clicked() {
                        self.send_action(UiAction::SendMediaCommand {
                            target_device_id: target_peer.clone(),
                            command: "previous".to_string(),
                            volume_percent: None,
                        });
                    }
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Volume:").size(12.0).color(TEXT_MUTED));
                let slider_resp = ui.add(
                    egui::Slider::new(&mut self.media_volume_slider, 0..=100).suffix("%"),
                );
                if slider_resp.drag_stopped() || slider_resp.lost_focus() {
                    self.send_action(UiAction::SendMediaCommand {
                        target_device_id: target_peer,
                        command: "set_volume".to_string(),
                        volume_percent: Some(self.media_volume_slider),
                    });
                }
            });
        });

        ui.add_space(10.0);
        ui.label(
            RichText::new("Mirrored Notifications")
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.add_space(4.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            if notifications.is_empty() {
                empty_state_card(
                    ui,
                    "◉",
                    "No mirrored notifications",
                    "Notifications from your paired Android devices will appear here in real time.",
                );
                return;
            }

            for notif in notifications {
                card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        pill_badge(ui, &notif.app_name, BG_CARD_ALT, ACCENT);
                        ui.label(RichText::new(&notif.title).strong().color(TEXT_PRIMARY));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if notif.dismissible && ui.button("Dismiss").clicked() {
                                self.send_action(UiAction::DismissNotification {
                                    notif_key: notif.notif_key.clone(),
                                });
                            }
                        });
                    });
                    if !notif.body.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(&notif.body).size(12.5).color(TEXT_MUTED));
                    }
                    if notif.can_reply {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let buf = self
                                .reply_inputs
                                .entry(notif.notif_key.clone())
                                .or_default();
                            ui.add(
                                egui::TextEdit::singleline(buf)
                                    .desired_width(300.0)
                                    .hint_text("Quick reply..."),
                            );
                            if ui.button("Reply").clicked() && !buf.trim().is_empty() {
                                let reply_text = std::mem::take(buf);
                                self.send_action(UiAction::ReplyNotification {
                                    target_device_id: notif.from_device_id.clone(),
                                    notif_key: notif.notif_key.clone(),
                                    reply_text,
                                });
                            }
                        });
                    }
                });
                ui.add_space(6.0);
            }
        });
    }

    // =========================================================================
    // View 6: Settings & QR Pairing
    // =========================================================================
    fn render_settings_and_qr(&mut self, ui: &mut egui::Ui, listen_addr: Option<&str>) {
        page_header(
            ui,
            "Settings & QR Pairing",
            "Pair Android devices in one scan and configure desktop sync preferences.",
            |_| {},
        );

        egui::ScrollArea::vertical().show(ui, |ui| {
            // QR Pairing Card
            let port = listen_addr
                .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                .map(|a| a.port())
                .unwrap_or(DEFAULT_PORT);
            let pairing_urls = enumerate_local_pairing_urls(port);
            let payload = QrPairingPayload {
                v: PROTOCOL_VERSION,
                id: self.settings_draft.device_id.clone(),
                name: self.settings_draft.device_name.clone(),
                psk: self.settings_draft.pairing_key.clone(),
                urls: pairing_urls.clone(),
            };
            let pairing_uri = payload.encode_uri().unwrap_or_default();

            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    // Vector-painted QR code
                    if let Ok(code) = QrCode::new(pairing_uri.as_bytes()) {
                        paint_qr_code(ui, &code, 180.0);
                    }
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Scan with Bifrost Android")
                                .size(15.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Encodes your auto-detected LAN & Tailscale endpoints and Pre-Shared Key.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(8.0);
                        for u in &pairing_urls {
                            ui.label(RichText::new(u).monospace().size(11.5).color(ACCENT));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Copy Pairing URI").clicked() {
                                ui.ctx().copy_text(pairing_uri.clone());
                                self.qr_copy_notice = true;
                            }
                            if self.qr_copy_notice {
                                ui.label(RichText::new("Copied!").color(ACCENT_GREEN));
                            }
                        });
                    });
                });
            });

            ui.add_space(12.0);

            // Settings Editor Card
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("Desktop Settings").size(15.0).strong().color(TEXT_PRIMARY));
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Max Clipboard Size (MiB):").color(TEXT_MUTED));
                    ui.add(
                        egui::Slider::new(&mut self.settings_draft.max_clipboard_mb, 1..=32)
                            .suffix(" MiB"),
                    );
                });
                ui.add_space(6.0);

                ui.checkbox(
                    &mut self.settings_draft.autostart,
                    "Launch Bifrost automatically on login (minimized to tray)",
                );
                ui.checkbox(
                    &mut self.settings_draft.enable_notifications,
                    "Show native desktop notifications",
                );
                ui.add_space(8.0);

                ui.label(RichText::new("Download Directory:").color(TEXT_MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings_download_dir_text)
                        .desired_width(ui.available_width()),
                );
                ui.add_space(8.0);

                ui.label(RichText::new("Peer URLs (one ws:// or wss:// URL per line):").color(TEXT_MUTED));
                ui.add(
                    egui::TextEdit::multiline(&mut self.settings_peer_urls_text)
                        .desired_rows(4)
                        .desired_width(ui.available_width()),
                );
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    if ui.button("Save Settings").clicked() {
                        let mut next_cfg = self.settings_draft.clone();
                        next_cfg.download_dir = PathBuf::from(self.settings_download_dir_text.trim());
                        next_cfg.peer_urls = self
                            .settings_peer_urls_text
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(ToString::to_string)
                            .collect();
                        match next_cfg.validate() {
                            Ok(()) => {
                                self.settings_draft = next_cfg.clone();
                                self.send_action(UiAction::SaveSettings(next_cfg));
                                self.settings_saved_notice =
                                    Some("Settings saved to bifrost.toml".to_string());
                            }
                            Err(err) => {
                                self.settings_saved_notice = Some(format!("Validation error: {err}"));
                            }
                        }
                    }
                    if let Some(msg) = &self.settings_saved_notice {
                        let col = if msg.starts_with("Validation") {
                            ACCENT_RED
                        } else {
                            ACCENT_GREEN
                        };
                        ui.label(RichText::new(msg).color(col));
                    }
                });
            });
        });
    }
}

impl eframe::App for BifrostApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG_WINDOW.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.handle_lifecycle(ctx) {
            return;
        }
        self.handle_dropped_files(ctx);

        // Snapshot shared state once per frame without holding the lock during UI painting.
        let (
            peers,
            listen_addr,
            sync_paused,
            clipboard_history,
            active_transfers,
            transfer_history,
            notifications,
            active_call,
            remote_media,
            screen_session,
            camera_session,
            status_banner,
        ) = {
            let guard = self.shared.lock().expect("shared state mutex poisoned");
            (
                guard.peers.clone(),
                guard.listen_addr.clone(),
                guard.sync_paused,
                guard.clipboard_history.iter().cloned().collect::<Vec<_>>(),
                guard.active_transfers.values().cloned().collect::<Vec<_>>(),
                guard.transfer_history.iter().cloned().collect::<Vec<_>>(),
                guard.notifications.iter().cloned().collect::<Vec<_>>(),
                guard.active_call.clone(),
                guard.remote_media.clone(),
                guard.screen_session.clone(),
                guard.camera_session.clone(),
                guard.status_banner.clone(),
            )
        };

        self.render_sidebar(ctx, peers.len(), sync_paused, notifications.len());

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(BG_WINDOW)
                    .inner_margin(Margin::symmetric(24.0, 20.0)),
            )
            .show(ctx, |ui| {
                if let Some(banner) = &status_banner {
                    Frame::none()
                        .fill(BG_CARD_ALT)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(banner).size(12.0).color(ACCENT_AMBER));
                        });
                    ui.add_space(10.0);
                }

                match self.active_tab {
                    NavTab::MeshHub => {
                        self.render_mesh_hub(ui, &peers, listen_addr.as_deref());
                    }
                    NavTab::Clipboard => {
                        self.render_clipboard_hub(ctx, ui, &clipboard_history, sync_paused);
                    }
                    NavTab::FileTransfer => {
                        self.render_file_transfer(ui, &peers, &active_transfers, &transfer_history);
                    }
                    NavTab::ScreenMirror => {
                        self.render_screen_and_camera(
                            ctx,
                            ui,
                            &peers,
                            screen_session,
                            camera_session,
                        );
                    }
                    NavTab::Notifications => {
                        self.render_notifications_and_media(
                            ui,
                            active_call.as_ref(),
                            remote_media.as_ref(),
                            &notifications,
                        );
                    }
                    NavTab::Settings => {
                        self.render_settings_and_qr(ui, listen_addr.as_deref());
                    }
                }
            });

        // Gentle 1 Hz housekeeping tick ONLY while the window is visible (0 Hz when hidden to tray).
        if self.window_visible {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }
}

fn paint_qr_code(ui: &mut egui::Ui, code: &QrCode, target_px: f32) {
    let width = code.width();
    let quiet = 2usize;
    let total_modules = width + quiet * 2;
    let module_px = (target_px / total_modules as f32).floor().max(2.0);
    let total_px = module_px * total_modules as f32;

    let (rect, _) = ui.allocate_exact_size(Vec2::splat(total_px), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, Rounding::same(10.0), Color32::WHITE);

    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == QrColor::Dark {
                let min = Pos2::new(
                    rect.min.x + ((x + quiet) as f32) * module_px,
                    rect.min.y + ((y + quiet) as f32) * module_px,
                );
                let cell = Rect::from_min_size(min, Vec2::splat(module_px));
                painter.rect_filled(cell, Rounding::ZERO, Color32::BLACK);
            }
        }
    }
}

fn update_video_texture(
    ctx: &egui::Context,
    slot: &mut Option<TextureHandle>,
    name: &str,
    frame: &DecodedVideoFrame,
) {
    let color_img = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
    if let Some(handle) = slot.as_mut() {
        handle.set(color_img, TextureOptions::LINEAR);
    } else {
        *slot = Some(ctx.load_texture(name, color_img, TextureOptions::LINEAR));
    }
}

/// Locates this process's own `"Bifrost Desktop"` Win32 HWND so tray clicks can
/// reliably show/hide/invalidate the window even when hidden from `winit`.
#[cfg(target_os = "windows")]
fn find_own_gui_hwnd() -> isize {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    };

    struct SearchCtx {
        pid: u32,
        target_title: Vec<u16>,
        found: isize,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut SearchCtx);
        let mut win_pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut win_pid);
        if win_pid != ctx.pid {
            return 1;
        }
        let mut buf = [0u16; 128];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 && buf[..len as usize] == ctx.target_title[..] {
            ctx.found = hwnd as isize;
            return 0;
        }
        1
    }

    let mut ctx = SearchCtx {
        pid: std::process::id(),
        target_title: std::ffi::OsStr::new("Bifrost Desktop")
            .encode_wide()
            .collect(),
        found: 0,
    };
    unsafe {
        EnumWindows(Some(enum_cb), &mut ctx as *mut SearchCtx as LPARAM);
    }
    ctx.found
}

#[cfg(not(target_os = "windows"))]
fn find_own_gui_hwnd() -> isize {
    0
}

/// Runs the native `eframe`/`egui` GUI on the main thread using the `wgpu` backend
/// (DX12 on Windows, Vulkan/GL on Linux) with `PresentMode::AutoVsync` (`Fifo`).
pub fn run_gui(
    shared: SharedState,
    action_tx: mpsc::UnboundedSender<UiAction>,
    start_minimized: bool,
) -> Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("Bifrost Desktop")
        .with_inner_size([1060.0, 690.0])
        .with_min_inner_size([800.0, 520.0])
        .with_visible(!start_minimized);

    #[cfg(target_os = "windows")]
    let supported_backends = eframe::wgpu::Backends::DX12 | eframe::wgpu::Backends::VULKAN;
    #[cfg(not(target_os = "windows"))]
    let supported_backends = eframe::wgpu::Backends::VULKAN | eframe::wgpu::Backends::GL;

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            supported_backends,
            present_mode: eframe::wgpu::PresentMode::AutoVsync,
            ..Default::default()
        },
        ..Default::default()
    };

    eframe::run_native(
        "Bifrost Desktop",
        options,
        Box::new(move |cc| Ok(Box::new(BifrostApp::new(cc, shared, action_tx, start_minimized)))),
    )
    .map_err(|err| anyhow::anyhow!("eframe GUI failed: {err}"))
}
