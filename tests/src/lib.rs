//! Bifrost multi-node integration test harness helpers.

use bifrost_core::error::CoreError;
use bifrost_core::mesh::{MeshEvent, MeshNode, MeshNodeConfig, MeshNodeHandle, PeerInfo};
use bifrost_core::protocol::{PlatformKind, DEFAULT_MAX_CLIPBOARD_BYTES, WS_PATH};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout_at, Instant};

static TRACING_INIT: Once = Once::new();

/// Initialize tracing once per test binary (respects `RUST_LOG`).
pub fn init_test_tracing() {
    TRACING_INIT.call_once(|| {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,bifrost_core=info"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_test_writer()
            .try_init();
    });
}

/// Live in-process Bifrost node backed by real TCP/WebSocket sockets and an isolated temp directory.
pub struct TestNode {
    pub handle: MeshNodeHandle,
    pub events: broadcast::Receiver<MeshEvent>,
    pub download_dir: PathBuf,
    pub config: MeshNodeConfig,
    _temp_dir: TempDir,
}

impl TestNode {
    /// Start a listening hub/relay node on `127.0.0.1:0` (OS-assigned ephemeral port).
    pub async fn start_hub(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        platform: PlatformKind,
        pairing_key: impl Into<String>,
        peer_urls: Vec<String>,
    ) -> Result<Self, CoreError> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        Self::start_hub_on(device_id, device_name, platform, pairing_key, addr, peer_urls).await
    }

    /// Start a listening hub/relay node bound to a specific `SocketAddr`.
    pub async fn start_hub_on(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        platform: PlatformKind,
        pairing_key: impl Into<String>,
        listen_addr: SocketAddr,
        peer_urls: Vec<String>,
    ) -> Result<Self, CoreError> {
        Self::start_with_options(
            device_id,
            device_name,
            platform,
            pairing_key,
            Some(listen_addr),
            peer_urls,
            Duration::from_secs(15),
        )
        .await
    }

    /// Start a client-only node (no listening socket) dialing one or more hub URLs.
    pub async fn start_client(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        platform: PlatformKind,
        pairing_key: impl Into<String>,
        peer_urls: Vec<String>,
    ) -> Result<Self, CoreError> {
        Self::start_with_options(
            device_id,
            device_name,
            platform,
            pairing_key,
            None,
            peer_urls,
            Duration::from_secs(15),
        )
        .await
    }

    /// Start a node with explicit listen address and heartbeat interval.
    pub async fn start_with_options(
        device_id: impl Into<String>,
        device_name: impl Into<String>,
        platform: PlatformKind,
        pairing_key: impl Into<String>,
        listen_addr: Option<SocketAddr>,
        peer_urls: Vec<String>,
        heartbeat_interval: Duration,
    ) -> Result<Self, CoreError> {
        let temp_dir = TempDir::new()?;
        let download_dir = temp_dir.path().join("downloads");
        fs::create_dir_all(&download_dir)?;

        let clipboard_mode = match platform {
            PlatformKind::Windows => "win32_event",
            PlatformKind::Linux => "wayland_data_control",
            PlatformKind::Android => "privileged_root",
        }
        .to_string();

        let config = MeshNodeConfig {
            device_id: device_id.into(),
            device_name: device_name.into(),
            platform,
            app_version: "2.0.0-test".to_string(),
            pairing_key: pairing_key.into(),
            listen_addr,
            peer_urls,
            download_dir: download_dir.clone(),
            heartbeat_interval,
            clipboard_mode,
            max_clipboard_bytes: DEFAULT_MAX_CLIPBOARD_BYTES,
        };

        let (handle, events) = MeshNode::start(config.clone()).await?;
        Ok(Self {
            handle,
            events,
            download_dir,
            config,
            _temp_dir: temp_dir,
        })
    }

    /// Returns the bound listening `SocketAddr` for hub nodes.
    pub fn listen_addr(&self) -> SocketAddr {
        self.handle
            .local_listen_addr()
            .expect("TestNode was not started with a listen_addr")
    }

    /// Returns the full WebSocket endpoint URL (`ws://127.0.0.1:<port>/v1/bifrost`).
    pub fn ws_url(&self) -> String {
        format!("ws://{}{}", self.listen_addr(), WS_PATH)
    }

    /// Returns this node's device ID.
    pub fn device_id(&self) -> &str {
        self.handle.device_id()
    }

    /// Gracefully shut down the underlying mesh node.
    pub async fn shutdown(&self) {
        self.handle.shutdown().await;
    }

    /// Drain all currently queued events without blocking.
    pub fn drain_events(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Empty)
                | Err(broadcast::error::TryRecvError::Closed) => break,
            }
        }
    }

    /// Wait until an event matching `predicate` arrives or `timeout` elapses.
    pub async fn wait_event<F, T>(
        &mut self,
        timeout: Duration,
        predicate: F,
    ) -> Result<T, String>
    where
        F: FnMut(&MeshEvent) -> Option<T>,
    {
        wait_for_event(&mut self.events, timeout, predicate).await
    }

    /// Assert that no event matching `predicate` arrives during `window`.
    pub async fn assert_no_event<F>(
        &mut self,
        window: Duration,
        predicate: F,
    ) -> Result<(), String>
    where
        F: FnMut(&MeshEvent) -> bool,
    {
        assert_no_matching_event(&mut self.events, window, predicate).await
    }
}

/// Wait on a `MeshEvent` broadcast receiver until `predicate` returns `Some(T)` or `timeout` expires.
pub async fn wait_for_event<F, T>(
    rx: &mut broadcast::Receiver<MeshEvent>,
    timeout: Duration,
    mut predicate: F,
) -> Result<T, String>
where
    F: FnMut(&MeshEvent) -> Option<T>,
{
    let deadline = Instant::now() + timeout;
    loop {
        match timeout_at(deadline, rx.recv()).await {
            Ok(Ok(event)) => {
                if let Some(matched) = predicate(&event) {
                    return Ok(matched);
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                tracing::warn!("test event receiver lagged by {skipped} events");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return Err("MeshEvent channel closed before expected event arrived".to_string());
            }
            Err(_) => {
                return Err(format!(
                    "timed out after {:?} waiting for matching MeshEvent",
                    timeout
                ));
            }
        }
    }
}

/// Assert that no event satisfying `predicate` arrives on `rx` within `window`.
pub async fn assert_no_matching_event<F>(
    rx: &mut broadcast::Receiver<MeshEvent>,
    window: Duration,
    mut predicate: F,
) -> Result<(), String>
where
    F: FnMut(&MeshEvent) -> bool,
{
    let deadline = Instant::now() + window;
    loop {
        match timeout_at(deadline, rx.recv()).await {
            Ok(Ok(event)) => {
                if predicate(&event) {
                    return Err(format!(
                        "unexpected MeshEvent arrived during {:?} quiet window: {:?}",
                        window, event
                    ));
                }
            }
            Ok(Err(broadcast::error::RecvError::Lagged(skipped))) => {
                return Err(format!(
                    "event receiver lagged by {skipped} events during {:?} quiet window",
                    window
                ));
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return Ok(());
            }
            Err(_) => {
                return Ok(());
            }
        }
    }
}

/// Wait until `handle.connected_peers()` reaches exactly `expected_count`.
pub async fn wait_for_peer_count(
    handle: &MeshNodeHandle,
    expected_count: usize,
    timeout: Duration,
) -> Result<Vec<PeerInfo>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let peers = handle.connected_peers().await;
        if peers.len() == expected_count {
            return Ok(peers);
        }
        if Instant::now() >= deadline {
            let ids: Vec<String> = peers.iter().map(|p| p.device_id.clone()).collect();
            return Err(format!(
                "timed out waiting for node '{}' to reach {} peers (currently {}: {:?})",
                handle.device_id(),
                expected_count,
                peers.len(),
                ids
            ));
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// Wait until `handle.connected_peers()` contains every device ID in `expected_ids`.
pub async fn wait_for_peer_ids(
    handle: &MeshNodeHandle,
    expected_ids: &[&str],
    timeout: Duration,
) -> Result<Vec<PeerInfo>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let peers = handle.connected_peers().await;
        let all_present = expected_ids
            .iter()
            .all(|id| peers.iter().any(|p| p.device_id == *id));
        if all_present {
            return Ok(peers);
        }
        if Instant::now() >= deadline {
            let ids: Vec<String> = peers.iter().map(|p| p.device_id.clone()).collect();
            return Err(format!(
                "timed out waiting for node '{}' to see peers {:?} (currently {:?})",
                handle.device_id(),
                expected_ids,
                ids
            ));
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// Wait until `handle.connected_peers()` contains `target_device_id` matching `predicate`.
pub async fn wait_for_peer_presence<F>(
    handle: &MeshNodeHandle,
    target_device_id: &str,
    timeout: Duration,
    mut predicate: F,
) -> Result<PeerInfo, String>
where
    F: FnMut(&PeerInfo) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let peers = handle.connected_peers().await;
        if let Some(peer) = peers
            .into_iter()
            .find(|p| p.device_id == target_device_id && predicate(p))
        {
            return Ok(peer);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for presence update of '{}' on '{}'",
                target_device_id,
                handle.device_id()
            ));
        }
        sleep(Duration::from_millis(25)).await;
    }
}

/// Deterministic splitmix64 pseudo-random byte generator (reproducible across runs & platforms).
pub fn generate_deterministic_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut state = seed;
    while out.len() < len {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let bytes = z.to_le_bytes();
        let take = (len - out.len()).min(bytes.len());
        out.extend_from_slice(&bytes[..take]);
    }
    out
}

/// Write `len` deterministic pseudo-random bytes to `path` and return its lowercase SHA-256 hex digest.
pub fn write_deterministic_file(path: &Path, seed: u64, len: usize) -> std::io::Result<String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256::new();

    let mut remaining = len;
    let mut chunk_index = 0u64;
    const BUF_SIZE: usize = 64 * 1024;
    while remaining > 0 {
        let take = remaining.min(BUF_SIZE);
        let chunk = generate_deterministic_bytes(seed.wrapping_add(chunk_index), take);
        writer.write_all(&chunk)?;
        hasher.update(&chunk);
        remaining -= take;
        chunk_index += 1;
    }
    writer.flush()?;

    Ok(hex::encode(hasher.finalize()))
}

/// Compute the lowercase hex SHA-256 digest of a file on disk using streaming I/O.
pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Assert that `path` exists on disk, has exact byte length `expected_len`, and matches `expected_sha256_hex`.
pub fn assert_file_sha256(path: &Path, expected_sha256_hex: &str, expected_len: u64) {
    assert!(
        path.exists(),
        "expected received file does not exist: {}",
        path.display()
    );
    let meta = fs::metadata(path).expect("failed to stat received file");
    assert_eq!(
        meta.len(),
        expected_len,
        "received file size mismatch at {}",
        path.display()
    );
    let actual_hex = sha256_file_hex(path).expect("failed to hash received file");
    assert_eq!(
        actual_hex,
        expected_sha256_hex,
        "received file SHA-256 mismatch at {}",
        path.display()
    );
}

/// Assert that `dir` contains zero leftover `.part` temporary transfer files.
pub fn assert_no_part_files(dir: &Path) {
    if !dir.exists() {
        return;
    }
    let mut leftover = Vec::new();
    for entry in fs::read_dir(dir).expect("failed to read download directory") {
        let entry = entry.expect("failed to read directory entry");
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".part") {
            leftover.push(name);
        }
    }
    assert!(
        leftover.is_empty(),
        "leftover .part files found in {}: {:?}",
        dir.display(),
        leftover
    );
}

/// Encode a standards-compliant (RFC 2083) RGBA8 PNG image using an uncompressed zlib DEFLATE stream.
///
/// Passing a different `comment` produces a byte-different, valid PNG with identical RGBA8 pixels
/// (ideal for testing OS PNG re-encoding loop suppression via pixel alias hashes).
pub fn encode_minimal_png_rgba(
    width: u32,
    height: u32,
    rgba8: &[u8],
    comment: Option<&str>,
) -> Vec<u8> {
    let expected_pixels = (width as usize) * (height as usize) * 4;
    assert_eq!(
        rgba8.len(),
        expected_pixels,
        "rgba8 buffer length must equal width * height * 4"
    );

    // Build raw scanlines: each row starts with filter byte 0x00 (None).
    let row_bytes = (width as usize) * 4;
    let mut raw_scanlines = Vec::with_capacity((height as usize) * (1 + row_bytes));
    for y in 0..(height as usize) {
        raw_scanlines.push(0x00);
        let start = y * row_bytes;
        raw_scanlines.extend_from_slice(&rgba8[start..start + row_bytes]);
    }
    assert!(
        raw_scanlines.len() <= u16::MAX as usize,
        "encode_minimal_png_rgba supports small test images (<= 65535 raw scanline bytes)"
    );

    // Wrap raw scanlines in a valid RFC 1950 zlib stream containing one stored DEFLATE block.
    let mut zlib = Vec::with_capacity(2 + 5 + raw_scanlines.len() + 4);
    zlib.extend_from_slice(&[0x78, 0x01]); // CMF=0x78, FLG=0x01 ((0x7801 % 31) == 0)
    let len_u16 = raw_scanlines.len() as u16;
    zlib.push(0x01); // BFINAL=1, BTYPE=00 (stored uncompressed block)
    zlib.extend_from_slice(&len_u16.to_le_bytes());
    zlib.extend_from_slice(&(!len_u16).to_le_bytes());
    zlib.extend_from_slice(&raw_scanlines);
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

    // IHDR chunk
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(6); // color type: RGBA
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);

    // Optional ancillary tEXt chunk (changes raw PNG bytes without changing decoded pixels)
    if let Some(text) = comment {
        let mut text_data = Vec::with_capacity(8 + text.len());
        text_data.extend_from_slice(b"Comment\0");
        text_data.extend_from_slice(text.as_bytes());
        write_png_chunk(&mut png, b"tEXt", &text_data);
    }

    // IDAT and IEND chunks
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    let len = data.len() as u32;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_ieee(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}
