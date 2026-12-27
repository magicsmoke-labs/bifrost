use crate::platform::{
    compute_png_rgba_alias_hash, derive_wifi_direct_credentials, format_peer_menu_label,
    BatteryStatus, ClipboardWriter, LocalClipboardEvent, MediaController, MediaStateSnapshot,
    NotificationService, PlatformRuntime, RingController, TrayCommand, TraySnapshot,
    WifiDirectController, WifiDirectStatus,
};
use anyhow::{anyhow, bail, Context, Result};
use bifrost_core::clipboard::{ClipboardMime, ClipboardPayload};
use bifrost_core::protocol::{DEFAULT_PORT, MAX_CLIPBOARD_BYTES};
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{MenuItem, Tray, TrayService};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use wayland_client::backend::ObjectId;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection as WaylandConnection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};
use x11rb::connection::Connection as X11Connection;
use x11rb::protocol::xfixes::{self, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as XProtoExt, CreateWindowAux, PropMode,
    SelectionNotifyEvent, Window, WindowClass,
};
use x11rb::protocol::Event as X11Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as X11WrapperExt;

const MIME_PNG: &str = "image/png";
const MIME_UTF8: &str = "text/plain;charset=utf-8";
const MIME_PLAIN: &str = "text/plain";

// ============================================================================
// Wayland Clipboard (wlr-data-control-unstable-v1) — 0% Idle CPU
// ============================================================================

struct WaylandListenerState {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwlrDataControlManagerV1>,
    offers: HashMap<ObjectId, Vec<String>>,
    tx: mpsc::UnboundedSender<LocalClipboardEvent>,
    conn: WaylandConnection,
    finished: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandListenerState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &WaylandConnection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == wl_seat::WlSeat::interface().name && state.seat.is_none() {
                state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(
                    name,
                    version.min(7),
                    qh,
                    (),
                ));
            } else if interface == ZwlrDataControlManagerV1::interface().name
                && state.manager.is_none()
            {
                state.manager = Some(registry.bind::<ZwlrDataControlManagerV1, _, _>(
                    name,
                    version.min(2),
                    qh,
                    (),
                ));
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for WaylandListenerState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for WaylandListenerState {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlManagerV1,
        _: zwlr_data_control_manager_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for WaylandListenerState {
    fn event(
        state: &mut Self,
        offer: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.offers.entry(offer.id()).or_default().push(mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for WaylandListenerState {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.offers.insert(id.id(), Vec::new());
            }
            zwlr_data_control_device_v1::Event::Selection { id } => {
                let Some(offer) = id else {
                    return;
                };
                let mimes = state.offers.remove(&offer.id()).unwrap_or_default();
                let chosen = if mimes.iter().any(|m| m == MIME_PNG) {
                    Some((MIME_PNG, ClipboardMime::ImagePng))
                } else if mimes.iter().any(|m| m == MIME_UTF8) {
                    Some((MIME_UTF8, ClipboardMime::PlainText))
                } else if mimes.iter().any(|m| m == MIME_PLAIN) {
                    Some((MIME_PLAIN, ClipboardMime::PlainText))
                } else {
                    None
                };

                if let Some((wire_mime, clip_mime)) = chosen {
                    if let Ok((mut read_end, write_end)) = UnixStream::pair() {
                        offer.receive(wire_mime.to_string(), write_end.as_fd());
                        let _ = state.conn.flush();
                        drop(write_end);
                        let tx = state.tx.clone();
                        let _ = thread::Builder::new()
                            .name("bifrost-wl-read".to_string())
                            .spawn(move || {
                                let _ = read_end.set_read_timeout(Some(Duration::from_secs(3)));
                                let mut buf = Vec::new();
                                let mut limited =
                                    (&mut read_end).take((MAX_CLIPBOARD_BYTES + 1) as u64);
                                if limited.read_to_end(&mut buf).is_ok()
                                    && !buf.is_empty()
                                    && buf.len() <= MAX_CLIPBOARD_BYTES
                                {
                                    let pixel_alias_hash = if clip_mime == ClipboardMime::ImagePng {
                                        compute_png_rgba_alias_hash(&buf).ok()
                                    } else {
                                        None
                                    };
                                    let _ = tx.send(LocalClipboardEvent {
                                        mime: clip_mime,
                                        bytes: buf,
                                        pixel_alias_hash,
                                    });
                                }
                            });
                    }
                }
                offer.destroy();
            }
            zwlr_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(offer) = id {
                    state.offers.remove(&offer.id());
                    offer.destroy();
                }
            }
            zwlr_data_control_device_v1::Event::Finished => {
                state.finished = true;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(WaylandListenerState, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

struct WaylandSourceState {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwlrDataControlManagerV1>,
    payload: ClipboardPayload,
    cancelled: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandSourceState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &WaylandConnection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == wl_seat::WlSeat::interface().name && state.seat.is_none() {
                state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(
                    name,
                    version.min(7),
                    qh,
                    (),
                ));
            } else if interface == ZwlrDataControlManagerV1::interface().name
                && state.manager.is_none()
            {
                state.manager = Some(registry.bind::<ZwlrDataControlManagerV1, _, _>(
                    name,
                    version.min(2),
                    qh,
                    (),
                ));
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for WaylandSourceState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for WaylandSourceState {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlManagerV1,
        _: zwlr_data_control_manager_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for WaylandSourceState {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                id.destroy();
            }
            zwlr_data_control_device_v1::Event::Finished => {
                state.cancelled = true;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(WaylandSourceState, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for WaylandSourceState {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlOfferV1,
        _: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for WaylandSourceState {
    fn event(
        state: &mut Self,
        source: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { fd, .. } => {
                let bytes = state.payload.bytes.clone();
                let _ = thread::Builder::new()
                    .name("bifrost-wl-send".to_string())
                    .spawn(move || {
                        let mut file = std::fs::File::from(fd);
                        let _ = file.write_all(&bytes);
                    });
            }
            zwlr_data_control_source_v1::Event::Cancelled => {
                source.destroy();
                state.cancelled = true;
            }
            _ => {}
        }
    }
}

struct WaylandClipboardWriter;

impl ClipboardWriter for WaylandClipboardWriter {
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<Option<String>> {
        let alias_hash = if payload.mime == ClipboardMime::ImagePng {
            compute_png_rgba_alias_hash(&payload.bytes).ok()
        } else {
            None
        };

        let owned = payload.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

        thread::Builder::new()
            .name("bifrost-wl-source".to_string())
            .spawn(move || {
                let conn = match WaylandConnection::connect_to_env() {
                    Ok(c) => c,
                    Err(err) => {
                        let _ = ready_tx.send(Err(anyhow!("Wayland connect failed: {err}")));
                        return;
                    }
                };
                let mut queue = conn.new_event_queue();
                let qh = queue.handle();
                let _registry = conn.display().get_registry(&qh, ());

                let mut state = WaylandSourceState {
                    seat: None,
                    manager: None,
                    payload: owned,
                    cancelled: false,
                };
                if let Err(err) = queue.roundtrip(&mut state) {
                    let _ = ready_tx.send(Err(anyhow!("Wayland roundtrip failed: {err}")));
                    return;
                }
                let (Some(seat), Some(manager)) = (state.seat.clone(), state.manager.clone())
                else {
                    let _ = ready_tx.send(Err(anyhow!(
                        "Wayland compositor lacks wl_seat or zwlr_data_control_manager_v1"
                    )));
                    return;
                };

                let device = manager.get_data_device(&seat, &qh, ());
                let source = manager.create_data_source(&qh, ());
                match state.payload.mime {
                    ClipboardMime::PlainText => {
                        source.offer(MIME_UTF8.to_string());
                        source.offer(MIME_PLAIN.to_string());
                    }
                    ClipboardMime::ImagePng => {
                        source.offer(MIME_PNG.to_string());
                    }
                }
                device.set_selection(Some(&source));
                if let Err(err) = conn.flush() {
                    let _ = ready_tx.send(Err(anyhow!("Wayland flush failed: {err}")));
                    return;
                }
                let _ = ready_tx.send(Ok(()));

                while !state.cancelled {
                    if queue.blocking_dispatch(&mut state).is_err() {
                        break;
                    }
                }
                device.destroy();
            })
            .context("Failed to spawn Wayland clipboard source thread")?;

        match ready_rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(alias_hash),
            Ok(Err(e)) => Err(e),
            Err(_) => bail!("Timed out setting Wayland clipboard selection"),
        }
    }
}

fn try_start_wayland_clipboard(
    tx: mpsc::UnboundedSender<LocalClipboardEvent>,
) -> Result<(Arc<dyn ClipboardWriter>, Box<dyn FnOnce() + Send>)> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        bail!("WAYLAND_DISPLAY is not set");
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop_flag);

    let _thread = thread::Builder::new()
        .name("bifrost-wl-clipboard".to_string())
        .spawn(move || {
            let conn = match WaylandConnection::connect_to_env() {
                Ok(c) => c,
                Err(err) => {
                    let _ = ready_tx.send(Err(anyhow!("Wayland connect failed: {err}")));
                    return;
                }
            };
            let mut queue = conn.new_event_queue();
            let qh = queue.handle();
            let _registry = conn.display().get_registry(&qh, ());

            let mut state = WaylandListenerState {
                seat: None,
                manager: None,
                offers: HashMap::new(),
                tx,
                conn: conn.clone(),
                finished: false,
            };

            if let Err(err) = queue.roundtrip(&mut state) {
                let _ = ready_tx.send(Err(anyhow!("Wayland roundtrip failed: {err}")));
                return;
            }
            let (Some(seat), Some(manager)) = (state.seat.clone(), state.manager.clone()) else {
                let _ = ready_tx.send(Err(anyhow!(
                    "Compositor does not expose zwlr_data_control_manager_v1"
                )));
                return;
            };

            let _device = manager.get_data_device(&seat, &qh, ());
            if let Err(err) = conn.flush() {
                let _ = ready_tx.send(Err(anyhow!("Wayland flush failed: {err}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));

            while !state.finished && !stop_bg.load(Ordering::Acquire) {
                if queue.blocking_dispatch(&mut state).is_err() {
                    break;
                }
            }
        })
        .context("Failed to spawn Wayland clipboard thread")?;

    match ready_rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Ok(())) => {
            let writer: Arc<dyn ClipboardWriter> = Arc::new(WaylandClipboardWriter);
            let stop = Box::new(move || {
                stop_flag.store(true, Ordering::Release);
            });
            Ok((writer, stop))
        }
        Ok(Err(err)) => Err(err),
        Err(_) => bail!("Timed out initializing Wayland clipboard"),
    }
}

// ============================================================================
// X11 Clipboard Fallback (XFixes) — 0% Idle CPU
// ============================================================================

struct X11Atoms {
    clipboard: Atom,
    targets: Atom,
    utf8_string: Atom,
    image_png: Atom,
    property: Atom,
    shutdown: Atom,
}

impl X11Atoms {
    fn intern(conn: &RustConnection) -> Result<Self> {
        let intern_one = |name: &[u8]| -> Result<Atom> {
            Ok(conn.intern_atom(false, name)?.reply()?.atom)
        };
        Ok(Self {
            clipboard: intern_one(b"CLIPBOARD")?,
            targets: intern_one(b"TARGETS")?,
            utf8_string: intern_one(b"UTF8_STRING")?,
            image_png: intern_one(b"image/png")?,
            property: intern_one(b"BIFROST_CLIP_PROP")?,
            shutdown: intern_one(b"BIFROST_CLIP_SHUTDOWN")?,
        })
    }
}

struct X11ClipboardWriter {
    conn: Arc<RustConnection>,
    window: Window,
    clipboard_atom: Atom,
    served: Arc<Mutex<Option<ClipboardPayload>>>,
}

impl ClipboardWriter for X11ClipboardWriter {
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<Option<String>> {
        let alias_hash = if payload.mime == ClipboardMime::ImagePng {
            compute_png_rgba_alias_hash(&payload.bytes).ok()
        } else {
            None
        };
        if let Ok(mut guard) = self.served.lock() {
            *guard = Some(payload.clone());
        }
        self.conn
            .set_selection_owner(self.window, self.clipboard_atom, x11rb::CURRENT_TIME)
            .context("X11 set_selection_owner failed")?;
        self.conn.flush().context("X11 flush failed")?;
        Ok(alias_hash)
    }
}

fn start_x11_clipboard(
    tx: mpsc::UnboundedSender<LocalClipboardEvent>,
) -> Result<(Arc<dyn ClipboardWriter>, Box<dyn FnOnce() + Send>)> {
    let (raw_conn, screen_num) =
        x11rb::connect(None).context("Failed to connect to X11 display")?;
    let conn = Arc::new(raw_conn);

    xfixes::query_version(conn.as_ref(), 5, 0)
        .context("XFixes query_version request failed")?
        .reply()
        .context("XFixes extension is not available")?;

    let atoms = X11Atoms::intern(conn.as_ref())?;
    let screen = &conn.setup().roots[screen_num];
    let win = conn.generate_id()?;
    conn.create_window(
        x11rb::COPY_FROM_PARENT as u8,
        win,
        screen.root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )?;

    xfixes::select_selection_input(
        conn.as_ref(),
        win,
        atoms.clipboard,
        SelectionEventMask::SET_SELECTION_OWNER,
    )?;
    conn.flush()?;

    let served: Arc<Mutex<Option<ClipboardPayload>>> = Arc::new(Mutex::new(None));
    let conn_bg = Arc::clone(&conn);
    let served_bg = Arc::clone(&served);
    let shutdown_atom = atoms.shutdown;

    let handle: JoinHandle<()> = thread::Builder::new()
        .name("bifrost-x11-clipboard".to_string())
        .spawn(move || loop {
            let event = match conn_bg.wait_for_event() {
                Ok(ev) => ev,
                Err(err) => {
                    debug!(error = %err, "X11 clipboard event loop ended");
                    break;
                }
            };
            match event {
                X11Event::ClientMessage(msg) if msg.type_ == atoms.shutdown => {
                    break;
                }
                X11Event::XfixesSelectionNotify(ev) => {
                    if ev.selection == atoms.clipboard && ev.owner != win && ev.owner != 0 {
                        let _ = conn_bg.convert_selection(
                            win,
                            atoms.clipboard,
                            atoms.targets,
                            atoms.property,
                            x11rb::CURRENT_TIME,
                        );
                        let _ = conn_bg.flush();
                    }
                }
                X11Event::SelectionNotify(ev) => {
                    if ev.property == x11rb::NONE {
                        continue;
                    }
                    let max_words = (MAX_CLIPBOARD_BYTES / 4) as u32 + 1;
                    let Ok(cookie) = conn_bg.get_property(
                        true,
                        win,
                        ev.property,
                        AtomEnum::ANY,
                        0,
                        max_words,
                    ) else {
                        continue;
                    };
                    let Ok(reply) = cookie.reply() else {
                        continue;
                    };
                    if ev.target == atoms.targets {
                        let offered: Vec<Atom> = reply
                            .value32()
                            .map(|it| it.collect())
                            .unwrap_or_default();
                        let next_target = if offered.contains(&atoms.image_png) {
                            Some(atoms.image_png)
                        } else if offered.contains(&atoms.utf8_string) {
                            Some(atoms.utf8_string)
                        } else {
                            None
                        };
                        if let Some(target) = next_target {
                            let _ = conn_bg.convert_selection(
                                win,
                                atoms.clipboard,
                                target,
                                atoms.property,
                                x11rb::CURRENT_TIME,
                            );
                            let _ = conn_bg.flush();
                        }
                    } else if ev.target == atoms.image_png || ev.target == atoms.utf8_string {
                        let bytes = reply.value;
                        if !bytes.is_empty() && bytes.len() <= MAX_CLIPBOARD_BYTES {
                            let mime = if ev.target == atoms.image_png {
                                ClipboardMime::ImagePng
                            } else {
                                ClipboardMime::PlainText
                            };
                            let pixel_alias_hash = if mime == ClipboardMime::ImagePng {
                                compute_png_rgba_alias_hash(&bytes).ok()
                            } else {
                                None
                            };
                            let _ = tx.send(LocalClipboardEvent {
                                mime,
                                bytes,
                                pixel_alias_hash,
                            });
                        }
                    }
                }
                X11Event::SelectionRequest(req) => {
                    let prop = if req.property == x11rb::NONE {
                        req.target
                    } else {
                        req.property
                    };
                    let mut granted_prop = x11rb::NONE;

                    if let Ok(guard) = served_bg.lock() {
                        if let Some(payload) = guard.as_ref() {
                            if req.target == atoms.targets {
                                let mime_atom = match payload.mime {
                                    ClipboardMime::PlainText => atoms.utf8_string,
                                    ClipboardMime::ImagePng => atoms.image_png,
                                };
                                let list = [atoms.targets, mime_atom];
                                if conn_bg
                                    .change_property32(
                                        PropMode::REPLACE,
                                        req.requestor,
                                        prop,
                                        AtomEnum::ATOM,
                                        &list,
                                    )
                                    .is_ok()
                                {
                                    granted_prop = prop;
                                }
                            } else {
                                let expected = match payload.mime {
                                    ClipboardMime::PlainText => atoms.utf8_string,
                                    ClipboardMime::ImagePng => atoms.image_png,
                                };
                                if req.target == expected
                                    && conn_bg
                                        .change_property8(
                                            PropMode::REPLACE,
                                            req.requestor,
                                            prop,
                                            expected,
                                            &payload.bytes,
                                        )
                                        .is_ok()
                                {
                                    granted_prop = prop;
                                }
                            }
                        }
                    }

                    let notify = SelectionNotifyEvent {
                        response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: req.time,
                        requestor: req.requestor,
                        selection: req.selection,
                        target: req.target,
                        property: granted_prop,
                    };
                    let _ = conn_bg.send_event(false, req.requestor, 0u32, notify);
                    let _ = conn_bg.flush();
                }
                _ => {}
            }
        })
        .context("Failed to spawn X11 clipboard thread")?;

    let writer: Arc<dyn ClipboardWriter> = Arc::new(X11ClipboardWriter {
        conn: Arc::clone(&conn),
        window: win,
        clipboard_atom: atoms.clipboard,
        served,
    });

    let stop = Box::new(move || {
        let msg = ClientMessageEvent::new(32, win, shutdown_atom, [0u32; 5]);
        let _ = conn.send_event(false, win, 0u32, msg);
        let _ = conn.flush();
        let _ = handle.join();
    });

    Ok((writer, stop))
}

struct NoopClipboardWriter;

impl ClipboardWriter for NoopClipboardWriter {
    fn write_clipboard(&self, _payload: &ClipboardPayload) -> Result<Option<String>> {
        Ok(None)
    }
}

// ============================================================================
// Native Linux D-Bus Notifications (org.freedesktop.Notifications via zbus)
// ============================================================================

struct LinuxNotificationService {
    conn: Option<zbus::blocking::Connection>,
    key_to_id: Arc<Mutex<HashMap<String, u32>>>,
    id_to_key: Arc<Mutex<HashMap<u32, String>>>,
}

impl LinuxNotificationService {
    fn new(dismiss_tx: mpsc::UnboundedSender<String>) -> Self {
        let key_to_id = Arc::new(Mutex::new(HashMap::new()));
        let id_to_key = Arc::new(Mutex::new(HashMap::new()));

        let conn = match zbus::blocking::Connection::session() {
            Ok(c) => Some(c),
            Err(err) => {
                warn!(error = %err, "Failed to connect to Linux session D-Bus; notifications disabled");
                None
            }
        };

        if let Some(signal_conn) = conn.clone() {
            let key_to_id_bg = Arc::clone(&key_to_id);
            let id_to_key_bg = Arc::clone(&id_to_key);
            let _ = thread::Builder::new()
                .name("bifrost-dbus-notif".to_string())
                .spawn(move || {
                    let proxy = match zbus::blocking::Proxy::new(
                        &signal_conn,
                        "org.freedesktop.Notifications",
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                    ) {
                        Ok(p) => p,
                        Err(err) => {
                            debug!(error = %err, "Could not bind D-Bus notification proxy");
                            return;
                        }
                    };
                    let signals = match proxy.receive_signal("NotificationClosed") {
                        Ok(s) => s,
                        Err(err) => {
                            debug!(error = %err, "Could not subscribe to NotificationClosed signal");
                            return;
                        }
                    };
                    for sig in signals {
                        if let Ok((id, reason)) = sig.body().deserialize::<(u32, u32)>() {
                            let removed_key = id_to_key_bg
                                .lock()
                                .ok()
                                .and_then(|mut map| map.remove(&id));
                            if let Some(notif_key) = removed_key {
                                if let Ok(mut kmap) = key_to_id_bg.lock() {
                                    kmap.remove(&notif_key);
                                }
                                // reason == 2 per Desktop Notifications Spec => Dismissed by the user
                                if reason == 2 {
                                    let _ = dismiss_tx.send(notif_key);
                                }
                            }
                        }
                    }
                });
        }

        Self {
            conn,
            key_to_id,
            id_to_key,
        }
    }
}

impl NotificationService for LinuxNotificationService {
    fn show_notification(
        &self,
        notif_key: &str,
        app_name: &str,
        title: &str,
        body: &str,
        dismissible: bool,
    ) -> Result<()> {
        let Some(conn) = &self.conn else {
            return Ok(());
        };
        let proxy = zbus::blocking::Proxy::new(
            conn,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )?;

        let summary = if app_name.is_empty() || app_name.eq_ignore_ascii_case("Bifrost") {
            title.to_string()
        } else if title.is_empty() {
            app_name.to_string()
        } else {
            format!("{app_name} — {title}")
        };

        let replaces_id = self
            .key_to_id
            .lock()
            .ok()
            .and_then(|m| m.get(notif_key).copied())
            .unwrap_or(0);
        let actions: Vec<&str> = Vec::new();
        let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();

        let id: u32 = proxy.call(
            "Notify",
            &(
                "Bifrost",
                replaces_id,
                "",
                summary.as_str(),
                body,
                actions,
                hints,
                -1i32,
            ),
        )?;

        if dismissible && id != 0 {
            if let Ok(mut kmap) = self.key_to_id.lock() {
                kmap.insert(notif_key.to_string(), id);
            }
            if let Ok(mut imap) = self.id_to_key.lock() {
                imap.insert(id, notif_key.to_string());
            }
        }
        Ok(())
    }

    fn close_notification(&self, notif_key: &str) -> Result<()> {
        let Some(conn) = &self.conn else {
            return Ok(());
        };
        let maybe_id = self
            .key_to_id
            .lock()
            .ok()
            .and_then(|mut map| map.remove(notif_key));
        if let Some(id) = maybe_id {
            if let Ok(mut imap) = self.id_to_key.lock() {
                imap.remove(&id);
            }
            let proxy = zbus::blocking::Proxy::new(
                conn,
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
            )?;
            let _: () = proxy.call("CloseNotification", &(id,))?;
        }
        Ok(())
    }
}

// ============================================================================
// Linux System Tray (StatusNotifierItem via ksni) & Power Telemetry
// ============================================================================

pub fn pick_file_linux_public() -> Option<PathBuf> {
    pick_file_linux()
}

pub fn play_linux_ring_pulse() {
    // Emit terminal bell if attached and attempt a short freedesktop alert sound via paplay/canberra-gtk-play.
    let _ = Command::new("canberra-gtk-play")
        .args(["-i", "phone-incoming-call"])
        .status()
        .or_else(|_| {
            Command::new("paplay")
                .arg("/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga")
                .status()
        });
}

struct LinuxMediaController {
    conn: Option<zbus::blocking::Connection>,
}

impl LinuxMediaController {
    fn new() -> Self {
        let conn = zbus::blocking::Connection::session().ok();
        Self { conn }
    }

    fn find_mpris_bus(&self) -> Option<String> {
        let conn = self.conn.as_ref()?;
        let proxy = zbus::blocking::Proxy::new(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .ok()?;
        let names: Vec<String> = proxy.call("ListNames", &()).ok()?;
        names
            .into_iter()
            .find(|n| n.starts_with("org.mpris.MediaPlayer2."))
    }
}

impl MediaController for LinuxMediaController {
    fn read_media_state(&self) -> Option<MediaStateSnapshot> {
        let conn = self.conn.as_ref()?;
        let bus_name = self.find_mpris_bus()?;
        let proxy = zbus::blocking::Proxy::new(
            conn,
            bus_name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.freedesktop.DBus.Properties",
        )
        .ok()?;

        let playback: String = proxy
            .call("Get", &("org.mpris.MediaPlayer2.Player", "PlaybackStatus"))
            .ok()
            .and_then(|v: zbus::zvariant::OwnedValue| String::try_from(v).ok())
            .unwrap_or_default();
        let is_playing = playback.eq_ignore_ascii_case("Playing");

        let meta_val: zbus::zvariant::OwnedValue = proxy
            .call("Get", &("org.mpris.MediaPlayer2.Player", "Metadata"))
            .ok()?;
        let meta: HashMap<String, zbus::zvariant::OwnedValue> =
            HashMap::try_from(meta_val).ok()?;

        let title = meta
            .get("xesam:title")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let album = meta
            .get("xesam:album")
            .and_then(|v| String::try_from(v.clone()).ok())
            .unwrap_or_default();
        let artist = meta
            .get("xesam:artist")
            .and_then(|v| Vec::<String>::try_from(v.clone()).ok())
            .map(|list| list.join(", "))
            .unwrap_or_default();

        if title.is_empty() && artist.is_empty() && album.is_empty() {
            return None;
        }
        Some(MediaStateSnapshot {
            title,
            artist,
            album,
            is_playing,
            volume_percent: None,
        })
    }

    fn execute_command(&self, command: &str, volume_percent: Option<u8>) -> Result<()> {
        let Some(conn) = self.conn.as_ref() else {
            return Ok(());
        };
        let Some(bus_name) = self.find_mpris_bus() else {
            return Ok(());
        };
        let proxy = zbus::blocking::Proxy::new(
            conn,
            bus_name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )?;
        match command {
            "play" => {
                let _: () = proxy.call("Play", &())?;
            }
            "pause" => {
                let _: () = proxy.call("Pause", &())?;
            }
            "play_pause" => {
                let _: () = proxy.call("PlayPause", &())?;
            }
            "next" => {
                let _: () = proxy.call("Next", &())?;
            }
            "previous" => {
                let _: () = proxy.call("Previous", &())?;
            }
            "set_volume" => {
                if let Some(pct) = volume_percent {
                    let props = zbus::blocking::Proxy::new(
                        conn,
                        bus_name.as_str(),
                        "/org/mpris/MediaPlayer2",
                        "org.freedesktop.DBus.Properties",
                    )?;
                    let vol = (pct.min(100) as f64) / 100.0;
                    let _: () = props.call(
                        "Set",
                        &(
                            "org.mpris.MediaPlayer2.Player",
                            "Volume",
                            zbus::zvariant::Value::from(vol),
                        ),
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn pick_file_linux() -> Option<PathBuf> {
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", "--title=Bifrost — Select File to Send"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args(["--getopenfilename", "."])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

struct BifrostLinuxTray {
    snapshot: TraySnapshot,
    cmd_tx: mpsc::UnboundedSender<TrayCommand>,
}

impl Tray for BifrostLinuxTray {
    fn id(&self) -> String {
        "bifrost-desktop".to_string()
    }

    fn title(&self) -> String {
        if self.snapshot.sync_paused {
            "Bifrost (Paused)".to_string()
        } else {
            "Bifrost".to_string()
        }
    }

    fn icon_name(&self) -> String {
        "network-wireless".to_string()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.cmd_tx.send(TrayCommand::ToggleWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = Vec::new();
        let header = if self.snapshot.local_device_name.is_empty() {
            "Bifrost Desktop".to_string()
        } else {
            format!("Bifrost — {}", self.snapshot.local_device_name)
        };
        items.push(
            StandardItem {
                label: header,
                enabled: false,
                ..Default::default()
            }
            .into(),
        );

        if self.snapshot.peers.is_empty() {
            items.push(
                StandardItem {
                    label: "No devices connected".to_string(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        } else {
            for peer in &self.snapshot.peers {
                items.push(
                    StandardItem {
                        label: format!("  {}", format_peer_menu_label(peer)),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: "Open Bifrost Dashboard".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::OpenWindow);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            CheckmarkItem {
                label: "Pause Sync".to_string(),
                checked: self.snapshot.sync_paused,
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::TogglePause);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(
            StandardItem {
                label: "Send File to All...".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let tx = this.cmd_tx.clone();
                    let _ = thread::spawn(move || {
                        if let Some(path) = pick_file_linux() {
                            let _ = tx.send(TrayCommand::SendFile {
                                path,
                                target_device_id: None,
                            });
                        }
                    });
                }),
                ..Default::default()
            }
            .into(),
        );

        for peer in self.snapshot.peers.iter().take(20) {
            let target_id = peer.device_id.clone();
            let target_name = peer.device_name.clone();
            items.push(
                StandardItem {
                    label: format!("Send File to {target_name}..."),
                    activate: Box::new(move |this: &mut Self| {
                        let tx = this.cmd_tx.clone();
                        let dev_id = target_id.clone();
                        let _ = thread::spawn(move || {
                            if let Some(path) = pick_file_linux() {
                                let _ = tx.send(TrayCommand::SendFile {
                                    path,
                                    target_device_id: Some(dev_id),
                                });
                            }
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(
            StandardItem {
                label: "Open Downloads Folder".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::OpenDownloads);
                }),
                ..Default::default()
            }
            .into(),
        );

        items.push(MenuItem::Separator);

        items.push(
            StandardItem {
                label: "Quit Bifrost".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.cmd_tx.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

fn read_linux_battery() -> BatteryStatus {
    let power_dir = PathBuf::from("/sys/class/power_supply");
    let Ok(entries) = std::fs::read_dir(&power_dir) else {
        return BatteryStatus::default();
    };

    let mut bat_dirs: Vec<PathBuf> = Vec::new();
    let mut ac_dirs: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("BAT") {
            bat_dirs.push(entry.path());
        } else if name.starts_with("AC") || name.starts_with("ADP") {
            ac_dirs.push(entry.path());
        }
    }
    bat_dirs.sort();

    if let Some(bat) = bat_dirs.first() {
        let percent = std::fs::read_to_string(bat.join("capacity"))
            .ok()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .map(|p| p.min(100));
        let is_charging = std::fs::read_to_string(bat.join("status"))
            .ok()
            .and_then(|s| match s.trim() {
                "Charging" | "Full" => Some(true),
                "Discharging" => Some(false),
                _ => None,
            });
        return BatteryStatus {
            percent,
            is_charging,
        };
    }

    for ac in ac_dirs {
        if let Ok(online) = std::fs::read_to_string(ac.join("online")) {
            if online.trim() == "1" {
                return BatteryStatus {
                    percent: None,
                    is_charging: Some(true),
                };
            }
        }
    }

    BatteryStatus::default()
}

struct LinuxWifiDirectController {
    status: Mutex<WifiDirectStatus>,
    con_name: Mutex<Option<String>>,
}

impl LinuxWifiDirectController {
    fn new() -> Self {
        let has_nmcli = Command::new("nmcli").arg("--version").output().is_ok();
        let has_wpa = Command::new("wpa_cli").arg("-v").output().is_ok();
        let supported = has_nmcli || has_wpa;
        Self {
            status: Mutex::new(WifiDirectStatus {
                supported,
                active: false,
                ssid: None,
                passphrase: None,
                host_ip: None,
                port: DEFAULT_PORT,
                endpoint_url: None,
                connected_clients: 0,
                error: if supported {
                    None
                } else {
                    Some("Install NetworkManager (nmcli) or wpa_supplicant (wpa_cli) for Wi-Fi Direct".to_string())
                },
            }),
            con_name: Mutex::new(None),
        }
    }
}

impl WifiDirectController for LinuxWifiDirectController {
    fn status(&self) -> WifiDirectStatus {
        self.status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn start(&self, device_name: &str, pairing_key: &str, port: u16) -> Result<WifiDirectStatus> {
        let (ssid, passphrase) = derive_wifi_direct_credentials(device_name, pairing_key);
        let con_id = "bifrost-wifi-direct";
        let _ = Command::new("nmcli")
            .args(["connection", "delete", con_id])
            .output();

        let output = Command::new("nmcli")
            .args([
                "device",
                "wifi",
                "hotspot",
                "con-name",
                con_id,
                "ssid",
                &ssid,
                "password",
                &passphrase,
            ])
            .output()
            .context("Failed to execute nmcli to start Wi-Fi Direct hotspot")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let err_msg = if stderr.is_empty() {
                "nmcli failed to create direct Wi-Fi hotspot".to_string()
            } else {
                stderr
            };
            if let Ok(mut st) = self.status.lock() {
                st.active = false;
                st.error = Some(err_msg.clone());
            }
            bail!("{err_msg}");
        }

        let host_ip = "10.42.0.1".to_string();
        let endpoint_url = WifiDirectStatus::build_endpoint_url(&host_ip, port);
        if let Ok(mut cname) = self.con_name.lock() {
            *cname = Some(con_id.to_string());
        }
        let next = WifiDirectStatus {
            supported: true,
            active: true,
            ssid: Some(ssid),
            passphrase: Some(passphrase),
            host_ip: Some(host_ip),
            port,
            endpoint_url: Some(endpoint_url),
            connected_clients: 0,
            error: None,
        };
        if let Ok(mut st) = self.status.lock() {
            *st = next.clone();
        }
        Ok(next)
    }

    fn stop(&self) -> WifiDirectStatus {
        if let Ok(mut cname) = self.con_name.lock() {
            if let Some(id) = cname.take() {
                let _ = Command::new("nmcli")
                    .args(["connection", "down", &id])
                    .output();
                let _ = Command::new("nmcli")
                    .args(["connection", "delete", &id])
                    .output();
            }
        }
        if let Ok(mut st) = self.status.lock() {
            st.active = false;
            st.endpoint_url = None;
            st.connected_clients = 0;
            st.error = None;
            return st.clone();
        }
        WifiDirectStatus::default()
    }
}

pub fn init_linux_platform(enable_tray: bool, _download_dir: PathBuf) -> Result<PlatformRuntime> {
    let (clipboard_tx, clipboard_rx) = mpsc::unbounded_channel();
    let (notif_dismiss_tx, notif_dismiss_rx) = mpsc::unbounded_channel();
    let (tray_cmd_tx, tray_cmd_rx) = mpsc::unbounded_channel();

    let (clipboard_mode, clipboard_writer, clip_stop): (
        String,
        Arc<dyn ClipboardWriter>,
        Box<dyn FnOnce() + Send>,
    ) = match try_start_wayland_clipboard(clipboard_tx.clone()) {
        Ok((writer, stop)) => {
            info!("Linux Wayland wlr-data-control clipboard hook active");
            ("wayland_data_control".to_string(), writer, stop)
        }
        Err(wl_err) => {
            debug!(error = %wl_err, "Wayland wlr-data-control unavailable; falling back to X11 XFixes");
            match start_x11_clipboard(clipboard_tx) {
                Ok((writer, stop)) => {
                    info!("Linux X11 XFixes clipboard hook active");
                    ("x11_xfixes".to_string(), writer, stop)
                }
                Err(x11_err) => {
                    warn!(
                        wayland_error = %wl_err,
                        x11_error = %x11_err,
                        "Neither Wayland nor X11 clipboard available; running clipboard-headless"
                    );
                    (
                        "headless_none".to_string(),
                        Arc::new(NoopClipboardWriter),
                        Box::new(|| {}),
                    )
                }
            }
        }
    };

    let notifications: Arc<dyn NotificationService> =
        Arc::new(LinuxNotificationService::new(notif_dismiss_tx));

    let tray_handle = if enable_tray {
        let tray = BifrostLinuxTray {
            snapshot: TraySnapshot::default(),
            cmd_tx: tray_cmd_tx,
        };
        let service = TrayService::new(tray);
        let handle = service.handle();
        service.spawn();
        info!("Linux StatusNotifierItem tray initialized");
        Some(handle)
    } else {
        None
    };

    let tray_updater: Arc<dyn Fn(TraySnapshot) + Send + Sync> = {
        let handle_clone = tray_handle.clone();
        Arc::new(move |new_snap: TraySnapshot| {
            if let Some(handle) = &handle_clone {
                handle.update(move |tray| {
                    tray.snapshot = new_snap;
                });
            }
        })
    };

    let read_battery: Arc<dyn Fn() -> BatteryStatus + Send + Sync> =
        Arc::new(read_linux_battery);
    let media_controller: Arc<dyn MediaController> = Arc::new(LinuxMediaController::new());
    let ring_controller = Arc::new(RingController::new());
    let ring_shutdown = Arc::clone(&ring_controller);
    let wifi_direct: Arc<dyn WifiDirectController> = Arc::new(LinuxWifiDirectController::new());
    let wfd_shutdown = Arc::clone(&wifi_direct);

    let shutdown = Box::new(move || {
        ring_shutdown.stop();
        let _ = wfd_shutdown.stop();
        if let Some(handle) = tray_handle {
            handle.shutdown();
        }
        clip_stop();
    });

    Ok(PlatformRuntime {
        clipboard_mode,
        clipboard_rx,
        clipboard_writer,
        notifications,
        notif_dismiss_rx,
        tray_cmd_rx,
        tray_updater,
        read_battery,
        media_controller,
        ring_controller,
        wifi_direct,
        shutdown,
    })
}
