use anyhow::{bail, Context, Result};
use bifrost_core::clipboard::{compute_rgba_pixel_hash, ClipboardMime, ClipboardPayload};
use bifrost_core::mesh::PeerInfo;
use bifrost_core::protocol::{PlatformKind, DEFAULT_PORT, WS_PATH};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder, ImageFormat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::sync::mpsc;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
mod linux;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatteryStatus {
    pub percent: Option<u8>,
    pub is_charging: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct LocalClipboardEvent {
    pub mime: ClipboardMime,
    pub bytes: Vec<u8>,
    pub pixel_alias_hash: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TrayCommand {
    OpenWindow,
    ToggleWindow,
    TogglePause,
    SendFile {
        path: PathBuf,
        target_device_id: Option<String>,
    },
    OpenDownloads,
    Quit,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaStateSnapshot {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub is_playing: bool,
    pub volume_percent: Option<u8>,
}

pub trait MediaController: Send + Sync {
    fn read_media_state(&self) -> Option<MediaStateSnapshot>;
    fn execute_command(&self, command: &str, volume_percent: Option<u8>) -> Result<()>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WifiDirectStatus {
    pub supported: bool,
    pub active: bool,
    pub ssid: Option<String>,
    pub passphrase: Option<String>,
    pub host_ip: Option<String>,
    pub port: u16,
    pub endpoint_url: Option<String>,
    pub connected_clients: usize,
    pub error: Option<String>,
}

impl Default for WifiDirectStatus {
    fn default() -> Self {
        Self {
            supported: false,
            active: false,
            ssid: None,
            passphrase: None,
            host_ip: None,
            port: DEFAULT_PORT,
            endpoint_url: None,
            connected_clients: 0,
            error: None,
        }
    }
}

impl WifiDirectStatus {
    pub fn build_endpoint_url(host_ip: &str, port: u16) -> String {
        format!("ws://{host_ip}:{port}{WS_PATH}")
    }
}

pub trait WifiDirectController: Send + Sync {
    fn status(&self) -> WifiDirectStatus;
    fn start(&self, device_name: &str, pairing_key: &str, port: u16) -> Result<WifiDirectStatus>;
    fn stop(&self) -> WifiDirectStatus;
}

/// Derives a Wi-Fi Direct compliant SSID (`DIRECT-XY-<name>`, <=32 ASCII bytes) and a
/// deterministic 16-char WPA2 passphrase from `pairing_key` so paired peers can reconnect
/// offline without re-scanning QR codes.
pub fn derive_wifi_direct_credentials(device_name: &str, pairing_key: &str) -> (String, String) {
    let mut prefix_hasher = Sha256::new();
    prefix_hasher.update(b"bifrost-wfd-ssid:");
    prefix_hasher.update(pairing_key.trim().as_bytes());
    let prefix_digest = prefix_hasher.finalize();
    const ALNUM: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let c1 = ALNUM[(prefix_digest[0] as usize) % ALNUM.len()] as char;
    let c2 = ALNUM[(prefix_digest[1] as usize) % ALNUM.len()] as char;

    let clean_name: String = device_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(14)
        .collect();
    let suffix = if clean_name.is_empty() {
        "Bifrost".to_string()
    } else {
        format!("Bifrost-{clean_name}")
    };
    let mut ssid = format!("DIRECT-{c1}{c2}-{suffix}");
    if ssid.len() > 32 {
        ssid.truncate(32);
    }

    let mut pass_hasher = Sha256::new();
    pass_hasher.update(b"bifrost-wfd-pass:");
    pass_hasher.update(pairing_key.trim().as_bytes());
    let pass_digest = pass_hasher.finalize();
    let passphrase: String = pass_digest
        .iter()
        .take(16)
        .map(|b| ALNUM[(*b as usize) % ALNUM.len()] as char)
        .collect();

    (ssid, passphrase)
}

/// Cancellable background ring alert controller for Find My Device.
pub struct RingController {
    active: Arc<AtomicBool>,
}

impl RingController {
    pub fn new() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_ringing(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn set_ringing(&self, enable: bool, reason: &str) {
        if !enable {
            self.active.store(false, Ordering::Release);
            return;
        }
        if self.active.swap(true, Ordering::AcqRel) {
            // Already ringing.
            return;
        }
        let flag = Arc::clone(&self.active);
        let reason_owned = reason.to_string();
        let _ = thread::Builder::new()
            .name("bifrost-ring-alert".to_string())
            .spawn(move || {
                tracing::info!(reason = %reason_owned, "Find My Device ring started");
                // Ring for up to 30 seconds unless cancelled.
                for _ in 0..30 {
                    if !flag.load(Ordering::Acquire) {
                        break;
                    }
                    play_ring_pulse();
                    for _ in 0..10 {
                        if !flag.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(65));
                    }
                }
                flag.store(false, Ordering::Release);
                tracing::info!("Find My Device ring stopped");
            });
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::Release);
    }
}

impl Default for RingController {
    fn default() -> Self {
        Self::new()
    }
}

fn play_ring_pulse() {
    #[cfg(target_os = "windows")]
    {
        windows::play_windows_ring_pulse();
    }
    #[cfg(target_os = "linux")]
    {
        linux::play_linux_ring_pulse();
    }
}

#[derive(Debug, Clone, Default)]
pub struct TraySnapshot {
    pub local_device_name: String,
    pub sync_paused: bool,
    pub peers: Vec<PeerInfo>,
}

pub trait ClipboardWriter: Send + Sync {
    /// Writes a remote clipboard payload into the local OS clipboard.
    /// Returns an optional decoded RGBA8 pixel alias hash when writing `image/png`,
    /// enabling loop suppression if the OS re-encodes the PNG stream.
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<Option<String>>;
}

pub trait NotificationService: Send + Sync {
    fn show_notification(
        &self,
        notif_key: &str,
        app_name: &str,
        title: &str,
        body: &str,
        dismissible: bool,
    ) -> Result<()>;

    fn close_notification(&self, notif_key: &str) -> Result<()>;
}

pub struct PlatformRuntime {
    pub clipboard_mode: String,
    pub clipboard_rx: mpsc::UnboundedReceiver<LocalClipboardEvent>,
    pub clipboard_writer: Arc<dyn ClipboardWriter>,
    pub notifications: Arc<dyn NotificationService>,
    pub notif_dismiss_rx: mpsc::UnboundedReceiver<String>,
    pub tray_cmd_rx: mpsc::UnboundedReceiver<TrayCommand>,
    pub tray_updater: Arc<dyn Fn(TraySnapshot) + Send + Sync>,
    pub read_battery: Arc<dyn Fn() -> BatteryStatus + Send + Sync>,
    pub media_controller: Arc<dyn MediaController>,
    pub ring_controller: Arc<RingController>,
    pub wifi_direct: Arc<dyn WifiDirectController>,
    pub shutdown: Box<dyn FnOnce() + Send>,
}

pub fn init_platform(enable_tray: bool, download_dir: PathBuf) -> Result<PlatformRuntime> {
    #[cfg(target_os = "windows")]
    {
        windows::init_windows_platform(enable_tray, download_dir)
    }
    #[cfg(target_os = "linux")]
    {
        linux::init_linux_platform(enable_tray, download_dir)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (enable_tray, download_dir);
        bail!("Unsupported desktop platform; Bifrost Desktop supports Windows and Linux")
    }
}

/// Decodes a PNG buffer to RGBA8 and computes its canonical pixel alias hash via `bifrost-core`.
pub fn compute_png_rgba_alias_hash(png_bytes: &[u8]) -> Result<String> {
    let img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .context("Failed to decode PNG image")?;
    let rgba = img.to_rgba8();
    Ok(compute_rgba_pixel_hash(
        rgba.width(),
        rgba.height(),
        rgba.as_raw(),
    ))
}

/// Converts PNG bytes into a Windows `CF_DIB` (40-byte `BITMAPINFOHEADER` + bottom-up 32-bit BGRA)
/// and returns `(dib_bytes, rgba_pixel_alias_hash)`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn png_to_cf_dib(png_bytes: &[u8]) -> Result<(Vec<u8>, String)> {
    let img = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .context("Failed to decode PNG for CF_DIB conversion")?;
    let rgba = img.to_rgba8();
    let width = rgba.width();
    let height = rgba.height();
    if width == 0 || height == 0 {
        bail!("Cannot convert zero-sized PNG image to CF_DIB");
    }

    let alias_hash = compute_rgba_pixel_hash(width, height, rgba.as_raw());

    let pixel_bytes_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .context("Image dimensions overflow CF_DIB buffer size")?;
    let mut dib = Vec::with_capacity(40 + pixel_bytes_len);

    // BITMAPINFOHEADER (40 bytes, little-endian)
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (positive => bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount (BGRA)
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&(pixel_bytes_len as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let raw = rgba.as_raw();
    let row_stride = (width as usize) * 4;
    for y in (0..height as usize).rev() {
        let row = &raw[y * row_stride..(y + 1) * row_stride];
        for px in row.chunks_exact(4) {
            dib.push(px[2]); // B
            dib.push(px[1]); // G
            dib.push(px[0]); // R
            dib.push(px[3]); // A
        }
    }

    Ok((dib, alias_hash))
}

/// Converts raw Windows `CF_DIB` bytes (`BITMAPINFOHEADER` + pixels) into a PNG byte stream
/// and returns `(png_bytes, rgba_pixel_alias_hash)`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn cf_dib_to_png(dib_bytes: &[u8]) -> Result<(Vec<u8>, String)> {
    if dib_bytes.len() < 40 {
        bail!("CF_DIB buffer too short ({} bytes)", dib_bytes.len());
    }

    let bi_size = u32::from_le_bytes(dib_bytes[0..4].try_into().unwrap());
    if bi_size < 40 || (bi_size as usize) > dib_bytes.len() {
        bail!("Invalid CF_DIB header size: {bi_size}");
    }
    let bi_bit_count = u16::from_le_bytes(dib_bytes[14..16].try_into().unwrap());
    let bi_compression = u32::from_le_bytes(dib_bytes[16..20].try_into().unwrap());
    let bi_clr_used = u32::from_le_bytes(dib_bytes[32..36].try_into().unwrap());

    const BI_BITFIELDS: u32 = 3;
    let extra_palette_bytes: u32 = if bi_clr_used > 0 {
        bi_clr_used.saturating_mul(4)
    } else if bi_bit_count <= 8 {
        (1u32 << bi_bit_count).saturating_mul(4)
    } else if bi_compression == BI_BITFIELDS && bi_size == 40 {
        12
    } else {
        0
    };

    let bf_off_bits = 14u32
        .checked_add(bi_size)
        .and_then(|v| v.checked_add(extra_palette_bytes))
        .context("CF_DIB pixel offset overflow")?;
    let total_file_size = 14u32
        .checked_add(dib_bytes.len() as u32)
        .context("CF_DIB BMP file size overflow")?;

    let mut bmp = Vec::with_capacity(14 + dib_bytes.len());
    // BITMAPFILEHEADER (14 bytes)
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total_file_size.to_le_bytes());
    bmp.extend_from_slice(&0u16.to_le_bytes()); // bfReserved1
    bmp.extend_from_slice(&0u16.to_le_bytes()); // bfReserved2
    bmp.extend_from_slice(&bf_off_bits.to_le_bytes());
    bmp.extend_from_slice(dib_bytes);

    let img = image::load_from_memory_with_format(&bmp, ImageFormat::Bmp)
        .context("Failed to decode CF_DIB as BMP")?;
    let rgba = img.to_rgba8();
    let alias_hash = compute_rgba_pixel_hash(rgba.width(), rgba.height(), rgba.as_raw());

    let mut png_bytes = Vec::new();
    let encoder = PngEncoder::new(&mut png_bytes);
    encoder
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
        .context("Failed to encode RGBA image as PNG")?;

    Ok((png_bytes, alias_hash))
}

/// Formats a connected peer entry for the native system tray menu.
pub fn format_peer_menu_label(peer: &PeerInfo) -> String {
    let platform = match peer.platform {
        PlatformKind::Windows => "Windows",
        PlatformKind::Linux => "Linux",
        PlatformKind::Android => "Android",
    };

    let power_suffix = match (peer.battery_percent, peer.is_charging) {
        (Some(pct), Some(true)) => format!(" — {pct}% (Charging)"),
        (Some(pct), _) => format!(" — {pct}%"),
        (None, Some(true)) => " — AC".to_string(),
        (None, _) => String::new(),
    };

    let paused_suffix = if peer.sync_paused { " [Paused]" } else { "" };
    format!(
        "{} ({platform}){power_suffix}{paused_suffix}",
        peer.device_name
    )
}

/// Escapes special characters for WinRT XML toast templates.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// Derives a deterministic 16-character ASCII hex tag safe for Windows ToastNotification::SetTag.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn make_winrt_toast_tag(notif_key: &str) -> String {
    // 64-bit FNV-1a produces a deterministic 16-char lowercase hex string (<= 16 char WinRT limit).
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in notif_key.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Opens a native OS file picker dialog and returns the selected file path, if any.
pub fn pick_file_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::pick_file_win32_public()
    }
    #[cfg(target_os = "linux")]
    {
        linux::pick_file_linux_public()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// Strictly validates that a URL uses only `http://` or `https://` with a non-empty host
/// and contains no control characters or whitespace.
pub fn validate_web_url(url: &str) -> Result<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        bail!("URL must not be empty");
    }
    if trimmed.len() > 4096 {
        bail!("URL exceeds maximum allowed length");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("URL contains forbidden control or whitespace characters");
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        bail!("Rejected URL scheme: only http:// and https:// URLs are permitted");
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') {
        bail!("URL must contain a valid host");
    }
    Ok(trimmed.to_string())
}

/// Validates and opens an `http://` or `https://` URL in the default OS browser.
/// Strictly rejects any non-`http://`/`https://` scheme.
pub fn open_url_in_browser(url: &str) -> Result<String> {
    let validated = validate_web_url(url)?;
    #[cfg(target_os = "windows")]
    {
        windows::open_windows_url(&validated)?;
        Ok(validated)
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&validated)
            .spawn()
            .with_context(|| format!("Failed to launch xdg-open for {validated}"))?;
        Ok(validated)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        bail!("Opening browser URLs is not supported on this OS")
    }
}

/// Opens a directory in the host OS file manager (Explorer on Windows, xdg-open on Linux).
pub fn open_directory_in_file_manager(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Failed to ensure download directory {}", dir.display()))?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .with_context(|| format!("Failed to launch explorer.exe for {}", dir.display()))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .with_context(|| format!("Failed to launch xdg-open for {}", dir.display()))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        bail!("Opening file manager not supported on this OS")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn make_sample_png() -> Vec<u8> {
        let mut img = RgbaImage::new(3, 2);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([0, 255, 0, 255]));
        img.put_pixel(2, 0, Rgba([0, 0, 255, 255]));
        img.put_pixel(0, 1, Rgba([10, 20, 30, 255]));
        img.put_pixel(1, 1, Rgba([40, 50, 60, 255]));
        img.put_pixel(2, 1, Rgba([70, 80, 90, 255]));

        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(img.as_raw(), 3, 2, ExtendedColorType::Rgba8)
            .expect("encode sample png");
        png
    }

    #[test]
    fn png_dib_png_roundtrip_preserves_pixels_and_alias_hash() {
        let png = make_sample_png();
        let orig_hash = compute_png_rgba_alias_hash(&png).expect("hash original png");
        let (dib, dib_hash) = png_to_cf_dib(&png).expect("convert png to cf_dib");
        assert_eq!(orig_hash, dib_hash);
        assert_eq!(dib.len(), 40 + 3 * 2 * 4);

        let (re_png, re_hash) = cf_dib_to_png(&dib).expect("convert cf_dib back to png");
        assert_eq!(orig_hash, re_hash);

        let decoded = image::load_from_memory_with_format(&re_png, ImageFormat::Png)
            .expect("decode roundtripped png")
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (3, 2));
        assert_eq!(*decoded.get_pixel(0, 0), Rgba([255, 0, 0, 255]));
        assert_eq!(*decoded.get_pixel(2, 1), Rgba([70, 80, 90, 255]));
    }

    #[test]
    fn xml_escape_and_toast_tag_formatting() {
        assert_eq!(
            xml_escape("Alice & <Bob> \"Hi\" 'ok'"),
            "Alice &amp; &lt;Bob&gt; &quot;Hi&quot; &apos;ok&apos;"
        );
        let tag = make_winrt_toast_tag("0|com.whatsapp|1001|null|10234");
        assert_eq!(tag.len(), 16);
        assert!(tag.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(tag, make_winrt_toast_tag("0|com.whatsapp|1001|null|10234"));
        assert_ne!(tag, make_winrt_toast_tag("0|com.whatsapp|1002|null|10234"));
    }

    #[test]
    fn peer_menu_label_formats_power_and_pause() {
        let android = PeerInfo {
            device_id: "dev-1".into(),
            device_name: "Pixel 9 Pro".into(),
            platform: PlatformKind::Android,
            app_version: "2.0.0".into(),
            battery_percent: Some(87),
            is_charging: Some(false),
            screen_on: true,
            clipboard_mode: "privileged_root".into(),
            sync_paused: false,
            transport_kind: bifrost_core::protocol::TransportKind::Lan,
            rtt_ms: Some(4),
        };
        assert_eq!(format_peer_menu_label(&android), "Pixel 9 Pro (Android) — 87%");

        let linux = PeerInfo {
            device_id: "dev-2".into(),
            device_name: "Linux-Laptop".into(),
            platform: PlatformKind::Linux,
            app_version: "2.0.0".into(),
            battery_percent: None,
            is_charging: Some(true),
            screen_on: true,
            clipboard_mode: "wayland_data_control".into(),
            sync_paused: true,
            transport_kind: bifrost_core::protocol::TransportKind::Tailscale,
            rtt_ms: Some(18),
        };
        assert_eq!(
            format_peer_menu_label(&linux),
            "Linux-Laptop (Linux) — AC [Paused]"
        );
    }

    #[test]
    fn derive_wifi_direct_credentials_is_spec_compliant_and_deterministic() {
        let (ssid1, pass1) = derive_wifi_direct_credentials("My Gaming PC!!", "test-key-123");
        let (ssid2, pass2) = derive_wifi_direct_credentials("My Gaming PC!!", "test-key-123");
        assert_eq!(ssid1, ssid2);
        assert_eq!(pass1, pass2);
        assert!(ssid1.starts_with("DIRECT-"));
        assert_eq!(ssid1.as_bytes()[9], b'-');
        assert!(ssid1.len() <= 32);
        assert!(pass1.len() >= 8 && pass1.len() <= 63);
        assert!(pass1.chars().all(|c| c.is_ascii_alphanumeric()));

        let (ssid3, pass3) = derive_wifi_direct_credentials("My Gaming PC!!", "different-key");
        assert_ne!(pass1, pass3);
        assert_ne!(ssid1, ssid3);
    }

    #[test]
    fn validate_web_url_allows_only_http_and_https() {
        assert!(validate_web_url("https://example.com/path?a=1").is_ok());
        assert!(validate_web_url("http://192.168.1.1:8080").is_ok());
        assert!(validate_web_url("HTTPS://Example.COM").is_ok());
        assert!(validate_web_url("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(validate_web_url("javascript:alert(1)").is_err());
        assert!(validate_web_url("ms-msdt:/id").is_err());
        assert!(validate_web_url("https://example.com/a b").is_err());
        assert!(validate_web_url("https://").is_err());
        assert!(validate_web_url("").is_err());
    }
}
