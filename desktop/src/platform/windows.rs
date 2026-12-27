use crate::platform::{
    cf_dib_to_png, compute_png_rgba_alias_hash, derive_wifi_direct_credentials,
    format_peer_menu_label, make_winrt_toast_tag, png_to_cf_dib, xml_escape, BatteryStatus,
    ClipboardWriter, LocalClipboardEvent, MediaController, MediaStateSnapshot,
    NotificationService, PlatformRuntime, RingController, TrayCommand, TraySnapshot,
    WifiDirectController, WifiDirectStatus,
};
use anyhow::{anyhow, bail, Context, Result};
use bifrost_core::clipboard::{ClipboardMime, ClipboardPayload};
use bifrost_core::protocol::{DEFAULT_PORT, MAX_CLIPBOARD_BYTES};
use std::collections::HashMap;
use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Devices::WiFiDirect::{
    WiFiDirectAdvertisementListenStateDiscoverability, WiFiDirectAdvertisementPublisher,
    WiFiDirectAdvertisementPublisherStatus, WiFiDirectAdvertisementPublisherStatusChangedEventArgs,
    WiFiDirectConnectionListener, WiFiDirectConnectionRequestedEventArgs, WiFiDirectDevice,
    WiFiDirectError,
};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Networking::Connectivity::NetworkInformation;
use windows::Networking::HostNameType;
use windows::Security::Credentials::PasswordCredential;
use windows::UI::Notifications::{
    ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
};
use windows_sys::Win32::Foundation::{
    GlobalFree, BOOL, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows_sys::Win32::System::Diagnostics::Debug::{Beep, MessageBeep};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_VOLUME_DOWN, VK_VOLUME_UP,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIIF_INFO, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadIconW, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu,
    TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, HWND_MESSAGE, IDI_APPLICATION, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, SW_SHOWNORMAL, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_LBUTTONUP, WM_NCCREATE, WM_NCDESTROY, WM_NULL, WM_RBUTTONUP,
    WNDCLASSW,
};

const BIFROST_AUMID: &str = "Bifrost.Desktop";
const BIFROST_TOAST_GROUP: &str = "bifrost";
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;

const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
const WM_TRAY_REFRESH: u32 = WM_APP + 2;

const TRAY_ICON_ID: u32 = 1;
const MENU_ID_OPEN_DASHBOARD: usize = 1000;
const MENU_ID_TOGGLE_PAUSE: usize = 1001;
const MENU_ID_SEND_FILE_ALL: usize = 1002;
const MENU_ID_OPEN_DOWNLOADS: usize = 1003;
const MENU_ID_QUIT: usize = 1004;
const MENU_ID_SEND_FILE_PEER_BASE: usize = 2000;
const MAX_PEER_SEND_ITEMS: usize = 20;

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn copy_wide_into<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    let mut i = 0;
    for unit in std::ffi::OsStr::new(text).encode_wide() {
        if i + 1 >= N {
            break;
        }
        dst[i] = unit;
        i += 1;
    }
}

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn open_clipboard_with_retry(hwnd: HWND) -> Result<ClipboardGuard> {
    for attempt in 0..3 {
        let opened = unsafe { OpenClipboard(hwnd) };
        if opened != 0 {
            return Ok(ClipboardGuard);
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(15));
        }
    }
    bail!("Failed to open Win32 clipboard after 3 attempts")
}

fn register_png_format() -> u32 {
    let wide = to_wide_null("PNG");
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

unsafe fn set_clipboard_global_bytes(format: u32, data: &[u8]) -> Result<()> {
    let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len());
    if hmem.is_null() {
        bail!("GlobalAlloc failed for clipboard format {format}");
    }
    let locked = GlobalLock(hmem);
    if locked.is_null() {
        GlobalFree(hmem);
        bail!("GlobalLock failed for clipboard format {format}");
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), locked as *mut u8, data.len());
    GlobalUnlock(hmem);

    let result = SetClipboardData(format, hmem);
    if result.is_null() {
        GlobalFree(hmem);
        bail!("SetClipboardData failed for clipboard format {format}");
    }
    Ok(())
}

unsafe fn read_clipboard_global_bytes(format: u32, max_bytes: usize) -> Option<Vec<u8>> {
    let handle = GetClipboardData(format);
    if handle.is_null() {
        return None;
    }
    let size = GlobalSize(handle);
    if size == 0 || size > max_bytes {
        return None;
    }
    let locked = GlobalLock(handle);
    if locked.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(locked as *const u8, size);
    let bytes = slice.to_vec();
    GlobalUnlock(handle);
    Some(bytes)
}

struct ClipboardListenerState {
    tx: mpsc::UnboundedSender<LocalClipboardEvent>,
    png_format: u32,
    last_seq: u32,
    last_written_seq: Arc<AtomicU32>,
}

impl ClipboardListenerState {
    fn handle_clipboard_update(&mut self, hwnd: HWND) {
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq != 0 && seq == self.last_seq {
            return;
        }
        self.last_seq = seq;

        if seq != 0 && self.last_written_seq.load(Ordering::Acquire) == seq {
            debug!(seq, "Skipping Win32 clipboard self-echo sequence");
            return;
        }

        let _guard = match open_clipboard_with_retry(hwnd) {
            Ok(g) => g,
            Err(err) => {
                debug!(error = %err, "Could not open clipboard on WM_CLIPBOARDUPDATE");
                return;
            }
        };

        unsafe {
            // 1. Registered "PNG" clipboard format
            if self.png_format != 0 && IsClipboardFormatAvailable(self.png_format) != 0 {
                if let Some(png_bytes) =
                    read_clipboard_global_bytes(self.png_format, MAX_CLIPBOARD_BYTES)
                {
                    if !png_bytes.is_empty() {
                        let pixel_alias_hash = compute_png_rgba_alias_hash(&png_bytes).ok();
                        let _ = self.tx.send(LocalClipboardEvent {
                            mime: ClipboardMime::ImagePng,
                            bytes: png_bytes,
                            pixel_alias_hash,
                        });
                        return;
                    }
                }
            }

            // 2. CF_UNICODETEXT (UTF-16LE -> UTF-8)
            if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
                // Allow up to 2x MAX_CLIPBOARD_BYTES in UTF-16LE before UTF-8 conversion check
                if let Some(raw_utf16) =
                    read_clipboard_global_bytes(CF_UNICODETEXT, MAX_CLIPBOARD_BYTES * 2 + 2)
                {
                    let units_len = raw_utf16.len() / 2;
                    let mut utf16 = Vec::with_capacity(units_len);
                    for pair in raw_utf16.chunks_exact(2) {
                        let code_unit = u16::from_le_bytes([pair[0], pair[1]]);
                        if code_unit == 0 {
                            break;
                        }
                        utf16.push(code_unit);
                    }
                    if !utf16.is_empty() {
                        let text = String::from_utf16_lossy(&utf16);
                        let bytes = text.into_bytes();
                        if !bytes.is_empty() && bytes.len() <= MAX_CLIPBOARD_BYTES {
                            let _ = self.tx.send(LocalClipboardEvent {
                                mime: ClipboardMime::PlainText,
                                bytes,
                                pixel_alias_hash: None,
                            });
                            return;
                        }
                    }
                }
            }

            // 3. CF_DIB (BITMAPINFOHEADER + pixels -> PNG)
            if IsClipboardFormatAvailable(CF_DIB) != 0 {
                // Uncompressed DIB can be larger than compressed PNG; cap at 64 MiB raw DIB
                if let Some(dib_bytes) = read_clipboard_global_bytes(CF_DIB, 64 * 1024 * 1024) {
                    match cf_dib_to_png(&dib_bytes) {
                        Ok((png_bytes, alias_hash)) => {
                            if !png_bytes.is_empty() && png_bytes.len() <= MAX_CLIPBOARD_BYTES {
                                let _ = self.tx.send(LocalClipboardEvent {
                                    mime: ClipboardMime::ImagePng,
                                    bytes: png_bytes,
                                    pixel_alias_hash: Some(alias_hash),
                                });
                            }
                        }
                        Err(err) => {
                            debug!(error = %err, "Failed to convert Win32 CF_DIB clipboard to PNG");
                        }
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn clipboard_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = lparam as *const CREATESTRUCTW;
            if !cs.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLIPBOARDUPDATE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ClipboardListenerState;
            if !ptr.is_null() {
                (*ptr).handle_clipboard_update(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            RemoveClipboardFormatListener(hwnd);
            PostQuitMessage(0);
            0
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ClipboardListenerState;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn spawn_clipboard_listener(
    tx: mpsc::UnboundedSender<LocalClipboardEvent>,
    png_format: u32,
    last_written_seq: Arc<AtomicU32>,
) -> Result<(Arc<AtomicIsize>, JoinHandle<()>)> {
    let hwnd_slot = Arc::new(AtomicIsize::new(0));
    let hwnd_slot_bg = Arc::clone(&hwnd_slot);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

    let handle = thread::Builder::new()
        .name("bifrost-win-clipboard".to_string())
        .spawn(move || unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = to_wide_null("BifrostClipboardListenerClass");
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(clipboard_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let state = Box::new(ClipboardListenerState {
                tx,
                png_format,
                last_seq: GetClipboardSequenceNumber(),
                last_written_seq,
            });
            let state_ptr = Box::into_raw(state);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinstance,
                state_ptr as *const _,
            );

            if hwnd.is_null() {
                drop(Box::from_raw(state_ptr));
                let _ = ready_tx.send(Err(anyhow!(
                    "CreateWindowExW(HWND_MESSAGE) failed for clipboard listener"
                )));
                return;
            }

            if AddClipboardFormatListener(hwnd) == 0 {
                DestroyWindow(hwnd);
                let _ = ready_tx.send(Err(anyhow!("AddClipboardFormatListener failed")));
                return;
            }

            hwnd_slot_bg.store(hwnd as isize, Ordering::Release);
            let _ = ready_tx.send(Ok(()));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            hwnd_slot_bg.store(0, Ordering::Release);
        })
        .context("Failed to spawn Windows clipboard listener thread")?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok((hwnd_slot, handle)),
        Ok(Err(e)) => Err(e),
        Err(_) => bail!("Timed out waiting for Windows clipboard listener initialization"),
    }
}

struct WindowsClipboardWriter {
    png_format: u32,
    last_written_seq: Arc<AtomicU32>,
}

impl ClipboardWriter for WindowsClipboardWriter {
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<Option<String>> {
        match payload.mime {
            ClipboardMime::PlainText => {
                let text = std::str::from_utf8(&payload.bytes)
                    .context("Incoming text/plain clipboard payload is not valid UTF-8")?;
                let wide = to_wide_null(text);
                let raw_bytes: Vec<u8> = wide
                    .into_iter()
                    .flat_map(|unit| unit.to_le_bytes())
                    .collect();

                {
                    let _guard = open_clipboard_with_retry(null_mut())?;
                    unsafe {
                        if EmptyClipboard() == 0 {
                            bail!("EmptyClipboard failed for text payload");
                        }
                        set_clipboard_global_bytes(CF_UNICODETEXT, &raw_bytes)?;
                    }
                }
                let seq = unsafe { GetClipboardSequenceNumber() };
                self.last_written_seq.store(seq, Ordering::Release);
                Ok(None)
            }
            ClipboardMime::ImagePng => {
                let (dib_bytes, alias_hash) = png_to_cf_dib(&payload.bytes)?;
                {
                    let _guard = open_clipboard_with_retry(null_mut())?;
                    unsafe {
                        if EmptyClipboard() == 0 {
                            bail!("EmptyClipboard failed for image payload");
                        }
                        if self.png_format != 0 {
                            set_clipboard_global_bytes(self.png_format, &payload.bytes)?;
                        }
                        set_clipboard_global_bytes(CF_DIB, &dib_bytes)?;
                    }
                }
                let seq = unsafe { GetClipboardSequenceNumber() };
                self.last_written_seq.store(seq, Ordering::Release);
                Ok(Some(alias_hash))
            }
        }
    }
}

struct WindowsNotificationService {
    dismiss_tx: mpsc::UnboundedSender<String>,
    tag_map: Arc<Mutex<HashMap<String, String>>>,
    tray_hwnd: Arc<AtomicIsize>,
    fallback_warned: AtomicBool,
}

impl WindowsNotificationService {
    fn show_winrt_toast(
        &self,
        notif_key: &str,
        app_name: &str,
        title: &str,
        body: &str,
        dismissible: bool,
    ) -> Result<()> {
        let header = if app_name.is_empty() || app_name.eq_ignore_ascii_case("Bifrost") {
            title.to_string()
        } else if title.is_empty() {
            app_name.to_string()
        } else {
            format!("{app_name} — {title}")
        };

        let xml_str = format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            xml_escape(&header),
            xml_escape(body)
        );

        let xml = XmlDocument::new().context("XmlDocument::new failed")?;
        xml.LoadXml(&HSTRING::from(xml_str))
            .context("XmlDocument::LoadXml failed")?;

        let toast = ToastNotification::CreateToastNotification(&xml)
            .context("ToastNotification::CreateToastNotification failed")?;

        let tag = make_winrt_toast_tag(notif_key);
        let _ = toast.SetTag(&HSTRING::from(&tag));
        let _ = toast.SetGroup(&HSTRING::from(BIFROST_TOAST_GROUP));

        if dismissible {
            let key_owned = notif_key.to_string();
            let dismiss_tx = self.dismiss_tx.clone();
            let tag_map = Arc::clone(&self.tag_map);
            let handler = TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(
                move |_, args| {
                    if let Some(args) = args.as_ref() {
                        if let Ok(ToastDismissalReason::UserCanceled) = args.Reason() {
                            if let Ok(mut map) = tag_map.lock() {
                                map.remove(&key_owned);
                            }
                            let _ = dismiss_tx.send(key_owned.clone());
                        }
                    }
                    Ok(())
                },
            );
            let _ = toast.Dismissed(&handler);
        }

        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(BIFROST_AUMID))
                .context("CreateToastNotifierWithId(Bifrost.Desktop) failed")?;
        notifier
            .Show(&toast)
            .context("ToastNotifier::Show failed")?;

        if let Ok(mut map) = self.tag_map.lock() {
            map.insert(notif_key.to_string(), tag);
        }
        Ok(())
    }

    fn show_tray_balloon(&self, app_name: &str, title: &str, body: &str) -> Result<()> {
        let hwnd_val = self.tray_hwnd.load(Ordering::Acquire);
        if hwnd_val == 0 {
            bail!("No tray HWND available for balloon notification fallback");
        }
        let header = if app_name.is_empty() || app_name.eq_ignore_ascii_case("Bifrost") {
            title.to_string()
        } else if title.is_empty() {
            app_name.to_string()
        } else {
            format!("{app_name}: {title}")
        };
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd_val as HWND;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_INFO;
            nid.dwInfoFlags = NIIF_INFO;
            copy_wide_into(&mut nid.szInfoTitle, &header);
            copy_wide_into(&mut nid.szInfo, body);
            if Shell_NotifyIconW(NIM_MODIFY, &nid) == 0 {
                bail!("Shell_NotifyIconW(NIM_MODIFY | NIF_INFO) failed");
            }
        }
        Ok(())
    }
}

impl NotificationService for WindowsNotificationService {
    fn show_notification(
        &self,
        notif_key: &str,
        app_name: &str,
        title: &str,
        body: &str,
        dismissible: bool,
    ) -> Result<()> {
        match self.show_winrt_toast(notif_key, app_name, title, body, dismissible) {
            Ok(()) => Ok(()),
            Err(winrt_err) => {
                if !self.fallback_warned.swap(true, Ordering::Relaxed) {
                    warn!(
                        error = %winrt_err,
                        aumid = BIFROST_AUMID,
                        "WinRT Toast failed (register Bifrost.Desktop Start Menu shortcut for native Toasts); falling back to Win32 tray balloon"
                    );
                } else {
                    debug!(error = %winrt_err, "WinRT Toast unavailable, using balloon fallback");
                }
                self.show_tray_balloon(app_name, title, body)
            }
        }
    }

    fn close_notification(&self, notif_key: &str) -> Result<()> {
        let tag = self
            .tag_map
            .lock()
            .ok()
            .and_then(|mut map| map.remove(notif_key))
            .unwrap_or_else(|| make_winrt_toast_tag(notif_key));

        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(
                &HSTRING::from(tag),
                &HSTRING::from(BIFROST_TOAST_GROUP),
                &HSTRING::from(BIFROST_AUMID),
            );
        }
        Ok(())
    }
}

struct TrayWindowState {
    snapshot: Arc<Mutex<TraySnapshot>>,
    cmd_tx: mpsc::UnboundedSender<TrayCommand>,
}

pub fn pick_file_win32_public() -> Option<PathBuf> {
    pick_file_win32(null_mut())
}

pub fn play_windows_ring_pulse() {
    unsafe {
        if Beep(880, 320) == 0 {
            let _ = MessageBeep(0xFFFFFFFF);
        }
    }
}

pub fn open_windows_url(url: &str) -> Result<()> {
    let op_w = to_wide_null("open");
    let url_w = to_wide_null(url);
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            op_w.as_ptr(),
            url_w.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
    };
    if rc <= 32 {
        bail!("ShellExecuteW failed with code {rc} for URL");
    }
    Ok(())
}

fn send_media_vk(vk: u16) {
    unsafe {
        let down = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: 0,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs = [down, up];
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

struct WindowsMediaController;

impl MediaController for WindowsMediaController {
    fn read_media_state(&self) -> Option<MediaStateSnapshot> {
        let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .ok()?
            .get()
            .ok()?;
        let session = mgr.GetCurrentSession().ok()?;
        let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let title = props.Title().map(|s| s.to_string()).unwrap_or_default();
        let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
        let album = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();
        let is_playing = session
            .GetPlaybackInfo()
            .ok()
            .and_then(|info| info.PlaybackStatus().ok())
            .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);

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

    fn execute_command(&self, command: &str, _volume_percent: Option<u8>) -> Result<()> {
        // Attempt WinRT SMTC session control first for playback actions.
        let handled_via_smtc = (|| -> Option<bool> {
            let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .ok()?
                .get()
                .ok()?;
            let session = mgr.GetCurrentSession().ok()?;
            let ok = match command {
                "play" => session.TryPlayAsync().ok()?.get().ok().unwrap_or(false),
                "pause" => session.TryPauseAsync().ok()?.get().ok().unwrap_or(false),
                "play_pause" => session
                    .TryTogglePlayPauseAsync()
                    .ok()?
                    .get()
                    .ok()
                    .unwrap_or(false),
                "next" => session.TrySkipNextAsync().ok()?.get().ok().unwrap_or(false),
                "previous" => session
                    .TrySkipPreviousAsync()
                    .ok()?
                    .get()
                    .ok()
                    .unwrap_or(false),
                _ => false,
            };
            Some(ok)
        })()
        .unwrap_or(false);

        if handled_via_smtc {
            return Ok(());
        }

        // Win32 SendInput media key fallback (also handles volume_up / volume_down).
        match command {
            "play" | "pause" | "play_pause" => send_media_vk(VK_MEDIA_PLAY_PAUSE),
            "next" => send_media_vk(VK_MEDIA_NEXT_TRACK),
            "previous" => send_media_vk(VK_MEDIA_PREV_TRACK),
            "volume_up" => send_media_vk(VK_VOLUME_UP),
            "volume_down" => send_media_vk(VK_VOLUME_DOWN),
            "set_volume" => {}
            other => {
                debug!(command = other, "Unsupported media command on Windows");
            }
        }
        Ok(())
    }
}

fn pick_file_win32(owner_hwnd: HWND) -> Option<PathBuf> {
    unsafe {
        let mut buffer = vec![0u16; 4096];
        let title = to_wide_null("Bifrost — Select File to Send");
        let filter: Vec<u16> = "All Files (*.*)\0*.*\0\0".encode_utf16().collect();

        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner_hwnd;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = buffer.as_mut_ptr();
        ofn.nMaxFile = buffer.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

        let ok: BOOL = GetOpenFileNameW(&mut ofn);
        if ok == 0 {
            return None;
        }
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        if end == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buffer[..end])))
    }
}

unsafe fn update_tray_tooltip(hwnd: HWND, snapshot: &TraySnapshot) {
    let tip = if snapshot.sync_paused {
        format!("Bifrost — {} (Paused)", snapshot.local_device_name)
    } else if snapshot.peers.is_empty() {
        format!("Bifrost — {} (No peers)", snapshot.local_device_name)
    } else if snapshot.peers.len() == 1 {
        format!("Bifrost — 1 device connected")
    } else {
        format!("Bifrost — {} devices connected", snapshot.peers.len())
    };

    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_TIP;
    copy_wide_into(&mut nid.szTip, &tip);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

unsafe fn show_tray_context_menu(hwnd: HWND, state: &TrayWindowState) {
    let snapshot = state
        .snapshot
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();

    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }

    let header = if snapshot.local_device_name.is_empty() {
        "Bifrost Desktop".to_string()
    } else {
        format!("Bifrost — {}", snapshot.local_device_name)
    };
    let header_w = to_wide_null(&header);
    AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, header_w.as_ptr());

    if snapshot.peers.is_empty() {
        let none_w = to_wide_null("No devices connected");
        AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, none_w.as_ptr());
    } else {
        for peer in &snapshot.peers {
            let label = format!("  {}", format_peer_menu_label(peer));
            let label_w = to_wide_null(&label);
            AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, label_w.as_ptr());
        }
    }

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

    let open_dash_w = to_wide_null("Open Bifrost Dashboard");
    AppendMenuW(
        hmenu,
        MF_STRING,
        MENU_ID_OPEN_DASHBOARD,
        open_dash_w.as_ptr(),
    );

    let pause_flags = MF_STRING
        | if snapshot.sync_paused {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
    let pause_w = to_wide_null("Pause Sync");
    AppendMenuW(hmenu, pause_flags, MENU_ID_TOGGLE_PAUSE, pause_w.as_ptr());

    let send_all_w = to_wide_null("Send File to All...");
    AppendMenuW(
        hmenu,
        MF_STRING,
        MENU_ID_SEND_FILE_ALL,
        send_all_w.as_ptr(),
    );

    let peer_targets: Vec<(usize, String, String)> = snapshot
        .peers
        .iter()
        .take(MAX_PEER_SEND_ITEMS)
        .enumerate()
        .map(|(i, p)| {
            (
                MENU_ID_SEND_FILE_PEER_BASE + i,
                p.device_id.clone(),
                p.device_name.clone(),
            )
        })
        .collect();

    for (menu_id, _dev_id, dev_name) in &peer_targets {
        let item_w = to_wide_null(&format!("Send File to {dev_name}..."));
        AppendMenuW(hmenu, MF_STRING, *menu_id, item_w.as_ptr());
    }

    let open_dl_w = to_wide_null("Open Downloads Folder");
    AppendMenuW(
        hmenu,
        MF_STRING,
        MENU_ID_OPEN_DOWNLOADS,
        open_dl_w.as_ptr(),
    );

    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

    let quit_w = to_wide_null("Quit Bifrost");
    AppendMenuW(hmenu, MF_STRING, MENU_ID_QUIT, quit_w.as_ptr());

    SetForegroundWindow(hwnd);
    let mut pt: POINT = std::mem::zeroed();
    GetCursorPos(&mut pt);

    let chosen = TrackPopupMenu(
        hmenu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    ) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);

    DestroyMenu(hmenu);

    match chosen {
        0 => {}
        MENU_ID_OPEN_DASHBOARD => {
            let _ = state.cmd_tx.send(TrayCommand::OpenWindow);
        }
        MENU_ID_TOGGLE_PAUSE => {
            let _ = state.cmd_tx.send(TrayCommand::TogglePause);
        }
        MENU_ID_OPEN_DOWNLOADS => {
            let _ = state.cmd_tx.send(TrayCommand::OpenDownloads);
        }
        MENU_ID_QUIT => {
            let _ = state.cmd_tx.send(TrayCommand::Quit);
        }
        MENU_ID_SEND_FILE_ALL => {
            let tx = state.cmd_tx.clone();
            let _ = thread::Builder::new()
                .name("bifrost-file-picker".to_string())
                .spawn(move || {
                    if let Some(path) = pick_file_win32(null_mut()) {
                        let _ = tx.send(TrayCommand::SendFile {
                            path,
                            target_device_id: None,
                        });
                    }
                });
        }
        other if other >= MENU_ID_SEND_FILE_PEER_BASE => {
            if let Some((_, target_id, _)) = peer_targets.into_iter().find(|(id, _, _)| *id == other)
            {
                let tx = state.cmd_tx.clone();
                let _ = thread::Builder::new()
                    .name("bifrost-file-picker".to_string())
                    .spawn(move || {
                        if let Some(path) = pick_file_win32(null_mut()) {
                            let _ = tx.send(TrayCommand::SendFile {
                                path,
                                target_device_id: Some(target_id),
                            });
                        }
                    });
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = lparam as *const CREATESTRUCTW;
            if !cs.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TRAY_CALLBACK => {
            let mouse_msg = (lparam as u32) & 0xFFFF;
            if mouse_msg == WM_LBUTTONUP {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayWindowState;
                if !ptr.is_null() {
                    let _ = (*ptr).cmd_tx.send(TrayCommand::ToggleWindow);
                }
            } else if mouse_msg == WM_RBUTTONUP || mouse_msg == WM_CONTEXTMENU {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayWindowState;
                if !ptr.is_null() {
                    show_tray_context_menu(hwnd, &*ptr);
                }
            }
            0
        }
        WM_TRAY_REFRESH => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayWindowState;
            if !ptr.is_null() {
                if let Ok(snap) = (*ptr).snapshot.lock() {
                    update_tray_tooltip(hwnd, &snap);
                }
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_ICON_ID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            0
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayWindowState;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn spawn_tray_thread(
    snapshot: Arc<Mutex<TraySnapshot>>,
    cmd_tx: mpsc::UnboundedSender<TrayCommand>,
    tray_hwnd: Arc<AtomicIsize>,
) -> Result<JoinHandle<()>> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();
    let handle = thread::Builder::new()
        .name("bifrost-win-tray".to_string())
        .spawn(move || unsafe {
            let hinstance = GetModuleHandleW(null());
            let class_name = to_wide_null("BifrostTrayWindowClass");
            let app_icon = {
                let embedded = LoadIconW(hinstance, IDI_APPLICATION);
                if !embedded.is_null() {
                    embedded
                } else {
                    LoadIconW(null_mut(), IDI_APPLICATION)
                }
            };
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: app_icon,
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let state = Box::new(TrayWindowState { snapshot, cmd_tx });
            let state_ptr = Box::into_raw(state);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                state_ptr as *const _,
            );

            if hwnd.is_null() {
                drop(Box::from_raw(state_ptr));
                let _ = ready_tx.send(Err(anyhow!("CreateWindowExW failed for system tray")));
                return;
            }

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY_CALLBACK;
            nid.hIcon = app_icon;
            copy_wide_into(&mut nid.szTip, "Bifrost — Multi-Device Sync");

            if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
                DestroyWindow(hwnd);
                let _ = ready_tx.send(Err(anyhow!("Shell_NotifyIconW(NIM_ADD) failed")));
                return;
            }

            tray_hwnd.store(hwnd as isize, Ordering::Release);
            let _ = ready_tx.send(Ok(()));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            tray_hwnd.store(0, Ordering::Release);
        })
        .context("Failed to spawn Windows system tray thread")?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(e)) => Err(e),
        Err(_) => bail!("Timed out waiting for Windows tray initialization"),
    }
}

fn read_windows_battery() -> BatteryStatus {
    unsafe {
        let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut status) == 0 {
            return BatteryStatus::default();
        }
        let has_no_battery = status.BatteryFlag == 128;
        let percent = if !has_no_battery && status.BatteryLifePercent <= 100 {
            Some(status.BatteryLifePercent)
        } else {
            None
        };
        let is_charging = if status.ACLineStatus == 1 {
            Some(true)
        } else if !has_no_battery && (status.BatteryFlag & 8) != 0 {
            Some(true)
        } else if status.ACLineStatus == 0 {
            Some(false)
        } else {
            None
        };
        BatteryStatus {
            percent,
            is_charging,
        }
    }
}

fn detect_windows_wifi_direct_ipv4() -> Option<String> {
    let host_names = NetworkInformation::GetHostNames().ok()?;
    let mut fallback_p2p: Option<String> = None;
    for host in host_names {
        if host.Type().ok() != Some(HostNameType::Ipv4) {
            continue;
        }
        let Ok(name) = host.CanonicalName() else {
            continue;
        };
        let ip_str = name.to_string();
        let Ok(v4) = ip_str.parse::<Ipv4Addr>() else {
            continue;
        };
        let [a, b, c, _] = v4.octets();
        if a == 192 && b == 168 && c == 137 {
            return Some(ip_str);
        }
        if a == 192 && b == 168 && matches!(c, 173 | 49) {
            fallback_p2p = Some(ip_str);
        }
    }
    fallback_p2p
}

struct WindowsWifiDirectInner {
    publisher: Option<WiFiDirectAdvertisementPublisher>,
    listener: Option<WiFiDirectConnectionListener>,
    connected_devices: Arc<Mutex<Vec<WiFiDirectDevice>>>,
    status: WifiDirectStatus,
}

struct WindowsWifiDirectController {
    inner: Mutex<WindowsWifiDirectInner>,
}

impl WindowsWifiDirectController {
    fn new() -> Self {
        let supported = WiFiDirectAdvertisementPublisher::new().is_ok();
        let status = WifiDirectStatus {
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
                Some("Wi-Fi Direct hardware/driver unavailable on this PC".to_string())
            },
        };
        Self {
            inner: Mutex::new(WindowsWifiDirectInner {
                publisher: None,
                listener: None,
                connected_devices: Arc::new(Mutex::new(Vec::new())),
                status,
            }),
        }
    }

    fn stop_locked(guard: &mut WindowsWifiDirectInner) {
        if let Some(pub_ref) = guard.publisher.take() {
            let _ = pub_ref.Stop();
        }
        guard.listener = None;
        if let Ok(mut devs) = guard.connected_devices.lock() {
            for dev in devs.drain(..) {
                let _ = dev.Close();
            }
        }
        guard.status.active = false;
        guard.status.connected_clients = 0;
        guard.status.endpoint_url = None;
    }
}

impl WifiDirectController for WindowsWifiDirectController {
    fn status(&self) -> WifiDirectStatus {
        let Ok(mut guard) = self.inner.lock() else {
            return WifiDirectStatus::default();
        };
        if guard.status.active {
            if let Some(pub_ref) = &guard.publisher {
                if let Ok(pub_status) = pub_ref.Status() {
                    if pub_status == WiFiDirectAdvertisementPublisherStatus::Aborted
                        || pub_status == WiFiDirectAdvertisementPublisherStatus::Stopped
                    {
                        guard.status.active = false;
                        guard.status.endpoint_url = None;
                    }
                }
            }
            if guard.status.active {
                let detected_ip = detect_windows_wifi_direct_ipv4()
                    .or_else(|| guard.status.host_ip.clone())
                    .unwrap_or_else(|| "192.168.137.1".to_string());
                guard.status.host_ip = Some(detected_ip.clone());
                guard.status.endpoint_url = Some(WifiDirectStatus::build_endpoint_url(
                    &detected_ip,
                    guard.status.port,
                ));
                let connected_count = guard
                    .connected_devices
                    .lock()
                    .map(|devs| devs.len())
                    .unwrap_or(0);
                guard.status.connected_clients = connected_count;
            }
        }
        guard.status.clone()
    }

    fn start(&self, device_name: &str, pairing_key: &str, port: u16) -> Result<WifiDirectStatus> {
        let Ok(mut guard) = self.inner.lock() else {
            bail!("Wi-Fi Direct controller mutex poisoned");
        };

        Self::stop_locked(&mut guard);

        let publisher = WiFiDirectAdvertisementPublisher::new()
            .context("Failed to create Windows WiFiDirectAdvertisementPublisher")?;
        let adv = publisher
            .Advertisement()
            .context("Failed to access WiFiDirectAdvertisement")?;

        let _ = adv.SetIsAutonomousGroupOwnerEnabled(true);
        let _ = adv.SetListenStateDiscoverability(
            WiFiDirectAdvertisementListenStateDiscoverability::Intensive,
        );

        let legacy = adv
            .LegacySettings()
            .context("Failed to access WiFiDirectLegacySettings")?;
        legacy
            .SetIsEnabled(true)
            .context("Failed to enable Wi-Fi Direct Legacy SoftAP mode")?;

        let (desired_ssid, desired_pass) = derive_wifi_direct_credentials(device_name, pairing_key);
        if let Err(err) = legacy.SetSsid(&HSTRING::from(&desired_ssid)) {
            debug!(error = %err, ssid = %desired_ssid, "Driver rejected custom Wi-Fi Direct SSID; using Windows default");
        }
        if let Ok(cred) = PasswordCredential::new() {
            if cred.SetPassword(&HSTRING::from(&desired_pass)).is_ok() {
                if let Err(err) = legacy.SetPassphrase(&cred) {
                    debug!(error = %err, "Driver rejected custom Wi-Fi Direct passphrase; using Windows default");
                }
            }
        }

        let last_error = Arc::new(Mutex::new(None::<String>));
        let last_error_cb = Arc::clone(&last_error);
        let status_handler = TypedEventHandler::<
            WiFiDirectAdvertisementPublisher,
            WiFiDirectAdvertisementPublisherStatusChangedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref() {
                let st = args.Status().ok();
                let err = args.Error().ok();
                if st == Some(WiFiDirectAdvertisementPublisherStatus::Aborted) {
                    let msg = match err {
                        Some(WiFiDirectError::RadioNotAvailable) => {
                            "Wi-Fi adapter is turned off or unavailable".to_string()
                        }
                        Some(WiFiDirectError::ResourceInUse) => {
                            "Wi-Fi Direct radio is currently in use (disable Windows Mobile Hotspot first)".to_string()
                        }
                        other => format!("Wi-Fi Direct aborted ({other:?})"),
                    };
                    if let Ok(mut slot) = last_error_cb.lock() {
                        *slot = Some(msg);
                    }
                }
            }
            Ok(())
        });
        let _ = publisher.StatusChanged(&status_handler);

        // Also listen for native P2P connection requests alongside Legacy SoftAP.
        let listener = WiFiDirectConnectionListener::new().ok();
        if let Some(ref l) = listener {
            let devs_ref = Arc::clone(&guard.connected_devices);
            let conn_handler = TypedEventHandler::<
                WiFiDirectConnectionListener,
                WiFiDirectConnectionRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref() {
                    if let Ok(req) = args.GetConnectionRequest() {
                        if let Ok(dev_info) = req.DeviceInformation() {
                            if let Ok(dev_id) = dev_info.Id() {
                                let devs_bg = Arc::clone(&devs_ref);
                                thread::spawn(move || {
                                    if let Ok(op) = WiFiDirectDevice::FromIdAsync(&dev_id) {
                                        if let Ok(wfd_dev) = op.get() {
                                            info!(id = %dev_id, "Accepted native Wi-Fi Direct P2P peer");
                                            if let Ok(mut list) = devs_bg.lock() {
                                                list.push(wfd_dev);
                                            }
                                        }
                                    }
                                });
                            }
                        }
                    }
                }
                Ok(())
            });
            let _ = l.ConnectionRequested(&conn_handler);
        }

        publisher
            .Start()
            .context("Failed to start Windows Wi-Fi Direct Autonomous Group Owner")?;

        // Wait briefly for the WinRT publisher to transition from Created -> Started/Aborted.
        for _ in 0..20 {
            match publisher.Status() {
                Ok(WiFiDirectAdvertisementPublisherStatus::Started) => break,
                Ok(WiFiDirectAdvertisementPublisherStatus::Aborted) => break,
                _ => thread::sleep(Duration::from_millis(75)),
            }
        }

        let pub_status = publisher
            .Status()
            .unwrap_or(WiFiDirectAdvertisementPublisherStatus::Aborted);
        if pub_status != WiFiDirectAdvertisementPublisherStatus::Started {
            let reason = last_error
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| {
                    "Unable to start Wi-Fi Direct (ensure Wi-Fi is enabled and Windows Mobile Hotspot is off)".to_string()
                });
            let _ = publisher.Stop();
            guard.status.active = false;
            guard.status.error = Some(reason.clone());
            bail!("{reason}");
        }

        let actual_ssid = legacy
            .Ssid()
            .map(|s| s.to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or(desired_ssid);
        let actual_pass = legacy
            .Passphrase()
            .and_then(|c| c.Password())
            .map(|s| s.to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or(desired_pass);

        let host_ip = detect_windows_wifi_direct_ipv4()
            .unwrap_or_else(|| "192.168.137.1".to_string());
        let endpoint_url = WifiDirectStatus::build_endpoint_url(&host_ip, port);

        info!(
            ssid = %actual_ssid,
            host_ip = %host_ip,
            port,
            "Windows Wi-Fi Direct Autonomous Group Owner started"
        );

        guard.publisher = Some(publisher);
        guard.listener = listener;
        guard.status = WifiDirectStatus {
            supported: true,
            active: true,
            ssid: Some(actual_ssid),
            passphrase: Some(actual_pass),
            host_ip: Some(host_ip),
            port,
            endpoint_url: Some(endpoint_url),
            connected_clients: 0,
            error: None,
        };

        Ok(guard.status.clone())
    }

    fn stop(&self) -> WifiDirectStatus {
        let Ok(mut guard) = self.inner.lock() else {
            return WifiDirectStatus::default();
        };
        let was_active = guard.publisher.is_some() || guard.status.active;
        Self::stop_locked(&mut guard);
        guard.status.error = None;
        if was_active {
            info!("Windows Wi-Fi Direct Autonomous Group Owner stopped");
        }
        guard.status.clone()
    }
}

pub fn init_windows_platform(
    enable_tray: bool,
    _download_dir: PathBuf,
) -> Result<PlatformRuntime> {
    let (clipboard_tx, clipboard_rx) = mpsc::unbounded_channel();
    let (notif_dismiss_tx, notif_dismiss_rx) = mpsc::unbounded_channel();
    let (tray_cmd_tx, tray_cmd_rx) = mpsc::unbounded_channel();

    let png_format = register_png_format();
    let last_written_seq = Arc::new(AtomicU32::new(0));

    let (clip_hwnd, clip_thread) =
        spawn_clipboard_listener(clipboard_tx, png_format, Arc::clone(&last_written_seq))?;

    let clipboard_writer: Arc<dyn ClipboardWriter> = Arc::new(WindowsClipboardWriter {
        png_format,
        last_written_seq,
    });

    let tray_snapshot = Arc::new(Mutex::new(TraySnapshot::default()));
    let tray_hwnd = Arc::new(AtomicIsize::new(0));
    let mut tray_thread: Option<JoinHandle<()>> = None;

    if enable_tray {
        match spawn_tray_thread(
            Arc::clone(&tray_snapshot),
            tray_cmd_tx,
            Arc::clone(&tray_hwnd),
        ) {
            Ok(handle) => {
                info!("Windows native system tray initialized");
                tray_thread = Some(handle);
            }
            Err(err) => {
                warn!(error = %err, "Failed to start Windows system tray; continuing headless");
            }
        }
    }

    let notifications: Arc<dyn NotificationService> = Arc::new(WindowsNotificationService {
        dismiss_tx: notif_dismiss_tx,
        tag_map: Arc::new(Mutex::new(HashMap::new())),
        tray_hwnd: Arc::clone(&tray_hwnd),
        fallback_warned: AtomicBool::new(false),
    });

    let tray_updater: Arc<dyn Fn(TraySnapshot) + Send + Sync> = {
        let snapshot_ref = Arc::clone(&tray_snapshot);
        let hwnd_ref = Arc::clone(&tray_hwnd);
        Arc::new(move |new_snap: TraySnapshot| {
            if let Ok(mut guard) = snapshot_ref.lock() {
                *guard = new_snap;
            }
            let hwnd_val = hwnd_ref.load(Ordering::Acquire);
            if hwnd_val != 0 {
                unsafe {
                    PostMessageW(hwnd_val as HWND, WM_TRAY_REFRESH, 0, 0);
                }
            }
        })
    };

    let read_battery: Arc<dyn Fn() -> BatteryStatus + Send + Sync> =
        Arc::new(read_windows_battery);
    let media_controller: Arc<dyn MediaController> = Arc::new(WindowsMediaController);
    let ring_controller = Arc::new(RingController::new());
    let ring_shutdown = Arc::clone(&ring_controller);
    let wifi_direct: Arc<dyn WifiDirectController> = Arc::new(WindowsWifiDirectController::new());
    let wfd_shutdown = Arc::clone(&wifi_direct);

    let shutdown = Box::new(move || {
        ring_shutdown.stop();
        let _ = wfd_shutdown.stop();
        let clip_h = clip_hwnd.load(Ordering::Acquire);
        if clip_h != 0 {
            unsafe {
                PostMessageW(clip_h as HWND, WM_CLOSE, 0, 0);
            }
        }
        let tray_h = tray_hwnd.load(Ordering::Acquire);
        if tray_h != 0 {
            unsafe {
                PostMessageW(tray_h as HWND, WM_CLOSE, 0, 0);
            }
        }
        let _ = clip_thread.join();
        if let Some(handle) = tray_thread {
            let _ = handle.join();
        }
    });

    Ok(PlatformRuntime {
        clipboard_mode: "win32_event".to_string(),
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
