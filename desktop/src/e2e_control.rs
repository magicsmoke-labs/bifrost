use crate::state::{SharedState, UiAction};
use crate::tauri_gui;
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine;
use bifrost_core::clipboard::ClipboardMime;
use bifrost_core::mesh::MeshNodeHandle;
use bifrost_core::protocol::PacketPayload;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 34 * 1024 * 1024;

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<Option<HttpRequest>> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let header_end;

    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            anyhow::bail!("Unexpected EOF while reading HTTP headers");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            anyhow::bail!("HTTP headers exceeded limit");
        }
    }

    let header_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target
        .split('?')
        .next()
        .unwrap_or("/")
        .to_string();

    let mut content_length: usize = 0;
    for line in lines {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = val.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }

    if content_length > MAX_HTTP_BODY_BYTES {
        anyhow::bail!("HTTP body exceeds maximum allowed size");
    }

    let body_start = header_end + 4;
    let mut body = Vec::with_capacity(content_length);
    if buf.len() > body_start {
        body.extend_from_slice(&buf[body_start..]);
    }
    while body.len() < content_length {
        let to_read = (content_length - body.len()).min(chunk.len());
        let n = stream.read(&mut chunk[..to_read]).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Some(HttpRequest { method, path, body }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_json_response(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(&payload).await;
    let _ = stream.flush().await;
}

#[derive(Deserialize)]
struct ClipboardReq {
    mime: String,
    data_b64: String,
}

#[derive(Deserialize)]
struct SendFileReq {
    path: String,
    #[serde(default)]
    target_id: Option<String>,
}

#[derive(Deserialize)]
struct RingReq {
    #[serde(default)]
    target_id: Option<String>,
    enable: bool,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct OpenUrlReq {
    #[serde(default)]
    target_id: Option<String>,
    url: String,
}

#[derive(Deserialize)]
struct ScreenControlReq {
    #[serde(default)]
    target_id: Option<String>,
    session_id: String,
    action: String,
    #[serde(default = "default_screen_width")]
    max_width: u16,
    #[serde(default = "default_screen_fps")]
    fps: u8,
    #[serde(default = "default_screen_quality")]
    quality: u8,
}

fn default_screen_width() -> u16 {
    1080
}
fn default_screen_fps() -> u8 {
    20
}
fn default_screen_quality() -> u8 {
    70
}

#[derive(Deserialize)]
struct WindowActionReq {
    action: String,
}

#[derive(Deserialize)]
struct WifiDirectReq {
    enabled: bool,
}

async fn handle_request(
    req: HttpRequest,
    mesh: &MeshNodeHandle,
    shared: &SharedState,
    action_tx: &mpsc::UnboundedSender<UiAction>,
    shutdown_tx: &mpsc::UnboundedSender<()>,
) -> (u16, &'static str, Value) {
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/status") => {
            let peers = mesh.connected_peers().await;
            let peers_json: Vec<Value> = peers
                .iter()
                .map(|p| {
                    json!({
                        "device_id": p.device_id,
                        "device_name": p.device_name,
                        "platform": p.platform,
                        "app_version": p.app_version,
                        "battery_percent": p.battery_percent,
                        "is_charging": p.is_charging,
                        "screen_on": p.screen_on,
                        "clipboard_mode": p.clipboard_mode,
                        "sync_paused": p.sync_paused,
                        "transport_kind": p.transport_kind,
                        "rtt_ms": p.rtt_ms,
                    })
                })
                .collect();
            let sync_paused = mesh.is_sync_paused().await;
            let listen_addr = mesh.local_listen_addr().map(|a| a.to_string());
            let snap = shared.lock().ok().map(|s| {
                (
                    s.config.device_id.clone(),
                    s.last_clipboard_sha256.clone(),
                    s.last_clipboard_mime.clone(),
                    s.last_clipboard_text.clone(),
                    s.clipboard_count,
                    s.received_files.clone(),
                    s.received_acks.clone(),
                    s.ring_active,
                    s.last_opened_url.clone(),
                    s.is_window_open(),
                    s.frontend_ready_count
                        .load(std::sync::atomic::Ordering::Acquire),
                    s.wifi_direct.clone(),
                )
            });
            let (
                device_id,
                last_clipboard_sha256,
                last_clipboard_mime,
                last_clipboard_text,
                clipboard_count,
                received_files,
                received_acks,
                ring_active,
                last_opened_url,
                gui_window_open,
                frontend_ready_count,
                wifi_direct,
            ) = snap.unwrap_or_default();

            (
                200,
                "OK",
                json!({
                    "device_id": device_id,
                    "listen_addr": listen_addr,
                    "sync_paused": sync_paused,
                    "connected_peers": peers_json,
                    "last_clipboard_sha256": last_clipboard_sha256,
                    "last_clipboard_mime": last_clipboard_mime,
                    "last_clipboard_text": last_clipboard_text,
                    "clipboard_count": clipboard_count,
                    "received_files": received_files,
                    "received_acks": received_acks,
                    "ring_active": ring_active,
                    "last_opened_url": last_opened_url,
                    "gui_window_open": gui_window_open,
                    "frontend_ready_count": frontend_ready_count,
                    "wifi_direct": wifi_direct,
                }),
            )
        }
        ("POST", "/clipboard") => {
            let parsed: ClipboardReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            let mime = match ClipboardMime::from_mime(&parsed.mime) {
                Some(m) => m,
                None => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Unsupported mime '{}'", parsed.mime) }),
                    );
                }
            };
            let bytes = match BASE64_STD.decode(parsed.data_b64.trim()) {
                Ok(b) => b,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid base64: {err}") }),
                    );
                }
            };
            let sha256 = hex::encode(Sha256::digest(&bytes));
            match mesh.publish_local_clipboard(mime, bytes.clone()).await {
                Ok(published) => {
                    if let Ok(mut s) = shared.lock() {
                        let local_name = s.config.device_name.clone();
                        s.push_clipboard_entry(mime, sha256.clone(), bytes, local_name);
                    }
                    (
                        200,
                        "OK",
                        json!({ "ok": true, "published": published, "sha256": sha256 }),
                    )
                }
                Err(err) => (
                    500,
                    "Internal Server Error",
                    json!({ "ok": false, "error": err.to_string() }),
                ),
            }
        }
        ("POST", "/send-file") => {
            let parsed: SendFileReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            match mesh
                .send_file(PathBuf::from(parsed.path), parsed.target_id)
                .await
            {
                Ok(transfer_id) => (
                    200,
                    "OK",
                    json!({ "ok": true, "transfer_id": transfer_id }),
                ),
                Err(err) => (
                    500,
                    "Internal Server Error",
                    json!({ "ok": false, "error": err.to_string() }),
                ),
            }
        }
        ("POST", "/ring") => {
            let parsed: RingReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            let payload = PacketPayload::RingDevice {
                enable: parsed.enable,
                reason: if parsed.reason.is_empty() {
                    "Find My Device".to_string()
                } else {
                    parsed.reason
                },
            };
            match mesh.send_payload(parsed.target_id, payload).await {
                Ok(()) => (200, "OK", json!({ "ok": true })),
                Err(err) => (
                    500,
                    "Internal Server Error",
                    json!({ "ok": false, "error": err.to_string() }),
                ),
            }
        }
        ("POST", "/open-url") => {
            let parsed: OpenUrlReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            let payload = PacketPayload::OpenUrl { url: parsed.url };
            match mesh.send_payload(parsed.target_id, payload).await {
                Ok(()) => (200, "OK", json!({ "ok": true })),
                Err(err) => (
                    500,
                    "Internal Server Error",
                    json!({ "ok": false, "error": err.to_string() }),
                ),
            }
        }
        ("POST", "/screen-control") => {
            let parsed: ScreenControlReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            let payload = PacketPayload::ScreenControl {
                session_id: parsed.session_id,
                action: parsed.action,
                max_width: parsed.max_width,
                fps: parsed.fps,
                quality: parsed.quality,
                active: true,
                error: None,
            };
            match mesh.send_payload(parsed.target_id, payload).await {
                Ok(()) => (200, "OK", json!({ "ok": true })),
                Err(err) => (
                    500,
                    "Internal Server Error",
                    json!({ "ok": false, "error": err.to_string() }),
                ),
            }
        }
        ("POST", "/window") => {
            let parsed: WindowActionReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            match parsed.action.as_str() {
                "open" => {
                    tauri_gui::open_or_focus_dashboard_window(shared);
                    (200, "OK", json!({ "ok": true, "action": "open" }))
                }
                "close" => {
                    tauri_gui::close_and_destroy_dashboard_window(shared, action_tx);
                    (200, "OK", json!({ "ok": true, "action": "close" }))
                }
                "toggle" => {
                    tauri_gui::toggle_dashboard_window(shared, action_tx);
                    (200, "OK", json!({ "ok": true, "action": "toggle" }))
                }
                other => (
                    400,
                    "Bad Request",
                    json!({ "ok": false, "error": format!("Unknown window action '{other}'") }),
                ),
            }
        }
        ("POST", "/wifi-direct") => {
            let parsed: WifiDirectReq = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(err) => {
                    return (
                        400,
                        "Bad Request",
                        json!({ "ok": false, "error": format!("Invalid JSON: {err}") }),
                    );
                }
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = action_tx.send(UiAction::SetWifiDirectEnabled {
                enabled: parsed.enabled,
                reply: Some(tx),
            });
            let status = match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
                Ok(Ok(st)) => st,
                _ => shared
                    .lock()
                    .ok()
                    .map(|s| s.wifi_direct.clone())
                    .unwrap_or_default(),
            };
            (200, "OK", json!({ "ok": true, "wifi_direct": status }))
        }
        ("POST", "/drop-peers") => {
            mesh.force_disconnect_all().await;
            (200, "OK", json!({ "ok": true }))
        }
        ("POST", "/shutdown") => {
            let _ = shutdown_tx.send(());
            (200, "OK", json!({ "ok": true }))
        }
        _ => (
            404,
            "Not Found",
            json!({ "ok": false, "error": format!("Unknown route {} {}", req.method, req.path) }),
        ),
    }
}

/// Spawns the loopback-only HTTP/1.1 JSON E2E control server on `127.0.0.1:<port>`.
pub async fn spawn_e2e_control_server(
    port: u16,
    mesh: MeshNodeHandle,
    shared: SharedState,
    action_tx: mpsc::UnboundedSender<UiAction>,
    shutdown_tx: mpsc::UnboundedSender<()>,
) -> Result<SocketAddr> {
    let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("Failed to bind E2E control server on {bind_addr}"))?;
    let local_addr = listener.local_addr()?;
    info!(addr = %local_addr, "Loopback E2E control server listening");

    tokio::spawn(async move {
        loop {
            let (mut stream, peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(err) => {
                    warn!(error = %err, "E2E control server accept error");
                    break;
                }
            };
            let mesh_c = mesh.clone();
            let shared_c = shared.clone();
            let action_c = action_tx.clone();
            let shutdown_c = shutdown_tx.clone();
            tokio::spawn(async move {
                match read_http_request(&mut stream).await {
                    Ok(Some(req)) => {
                        debug!(peer = %peer, method = %req.method, path = %req.path, "E2E control request");
                        let (status, reason, body) =
                            handle_request(req, &mesh_c, &shared_c, &action_c, &shutdown_c).await;
                        write_json_response(&mut stream, status, reason, &body).await;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        write_json_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            &json!({ "ok": false, "error": err.to_string() }),
                        )
                        .await;
                    }
                }
            });
        }
    });

    Ok(local_addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_header_end_locates_crlf_crlf() {
        let raw = b"GET /status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n{\"a\":1}";
        let pos = find_header_end(raw).expect("should find header terminator");
        assert_eq!(&raw[pos + 4..], b"{\"a\":1}");
    }
}
