# Bifrost Wire Protocol Specification (v2)

This document is the authoritative, byte-exact wire contract shared across the Rust (`bifrost-core`, `bifrost-desktop`) and Kotlin (`android/` — `com.bifrost.app`) implementations of **Bifrost v2**.

---

## 1. Transport, Endpoint & Reliability

- **Protocol**: WebSocket (RFC 6455) over TCP (`ws://<host>:<port>/v1/bifrost`).
- **Protocol Version**: `PROTOCOL_VERSION = 2` (servers and clients MUST accept `version` `1` or `2` during handshake for smooth backward compatibility).
- **Default Port**: `9477` (`DEFAULT_PORT = 9477`).
- **WebSocket Path**: `/v1/bifrost` (servers MUST accept `/v1/bifrost`, `/v2/bifrost`, and `/`).
- **Discovery Policy**: Explicit static/configured LAN and Tailscale/VPN endpoints only (or scanned via Section 8 QR Pairing). **Zero mDNS/SSDP broadcast spam.**
- **Frame & Clipboard Size Limits**:
  - `DEFAULT_MAX_CLIPBOARD_BYTES = 16_777_216` (`16 MiB` decoded, configurable up to `MAX_CLIPBOARD_BYTES`).
  - `MAX_CLIPBOARD_BYTES = 33_554_432` (`32 MiB` hard ceiling).
  - `MAX_FRAME_BYTES = 33_554_432` (`32 MiB` — accommodates Base64 JSON expansion of 16 MiB PNG clipboards).
- **Transport Classification & Smart Failover**:
  - Wi-Fi Direct / P2P subnets (`192.168.49.0/24`, `192.168.137.0/24`, `192.168.173.0/24`) or an explicitly bound Wi-Fi Direct network interface -> `"wifi_direct"`.
  - `100.64.0.0/10` (CGNAT `100.64.x.x` – `100.127.x.x`) or `.ts.net` hostname -> `"tailscale"`.
  - Loopback (`127.0.0.0/8`, `::1`, `localhost`) or other RFC1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) -> `"lan"`.
  - All other hosts -> `"wan"`.
  - **Multi-Path Endpoint Racing**: Priority order is `wifi_direct > lan > tailscale > wan > relay`. When dialing candidate URLs for a peer/hub, clients initiate `"wifi_direct"` and `"lan"` endpoints immediately (`0ms`) and stagger `"tailscale"` endpoints by `750ms`. Wi-Fi Direct provides router-free, full-speed 5 GHz direct peer-to-peer links when no LAN is present or when bypassing slower WAN/Tailscale paths.
- **High-Throughput Bulk Transfers**:
  - `DEFAULT_CHUNK_SIZE = 262_144` (`256 KiB` per binary file chunk; `MAX_CHUNK_SIZE = 1_048_576` / `1 MiB`).
  - TCP sockets SHOULD request `2 MiB` `SO_SNDBUF`/`SO_RCVBUF` alongside `TCP_NODELAY` and pipelined writer flushing + buffered disk I/O to saturate 5 GHz Wi-Fi Direct and Gigabit LAN links.
- **Fast Dead-Peer Detection & Reconnect**:
  - TCP sockets MUST enable `TCP_NODELAY` and `SO_KEEPALIVE` (`15s` idle, `5s` probe interval).
  - Heartbeat: `15s` active / screen-on, `60s` idle / screen-off (sending both WebSocket control `Ping` and encrypted `PacketPayload::Ping`).
  - **Strict `5s` Pong Timeout**: If neither a `Pong` nor any valid incoming frame arrives within `5s` of sending a `Ping`, the peer is declared dead immediately and the socket is closed.
  - **Fast Jittered Reconnect Backoff**: `250ms -> 500ms -> 1s -> 2s -> 5s` cap (±20% jitter).
  - **Zero-Loss Outbound Queue**: Up to `64` recent control/clipboard/URL/ring envelopes (30s TTL; never video frames) are buffered during momentary disconnects and flushed upon reconnect, followed by an automatic `state_sync_request`.
- **Close Codes**:
  - `4001`: Authentication / handshake failure (wrong PSK, invalid tag, unsupported protocol version, self-connection, low-order X25519 key).
  - `4002`: Protocol violation (Text frame after handshake, malformed binary frame, out-of-order seq, AEAD decryption failure).
  - `4003`: Duplicate peer connection closed by deterministic tie-breaker.
- **Handshake Timeout**: `10 seconds`.

---

## 2. Cryptographic Handshake (Mutual X25519 + PSK + HKDF-SHA256)

Unchanged wire-level cryptography from v1 (preserving byte-exact compatibility and Section 7.1 test vector).

### 2.1 Primitives & Encoding Conventions
- **Normalized Pre-Shared Key (`psk`)**:
  ```
  psk = SHA-256(UTF8(pairing_key.trim()))   // 32 bytes
  ```
- **Hex Encoding**: All 32-byte keys, nonces, authentication tags, and SHA-256 hashes serialized in JSON MUST be **64-character lowercase hexadecimal** (`[0-9a-f]{64}`).
- **Base64 Encoding**: Clipboard `data_b64` MUST use **Standard RFC 4648 Base64 with `=` padding** (no line wraps).
- **X25519**: Raw 32-byte RFC 7748 keys (Rust `x25519-dalek` / Kotlin BouncyCastle `org.bouncycastle.math.ec.rfc7748.X25519`). Reject all-zero ECDH shared secrets (`[0u8; 32]`).

### 2.2 Step 1 — Client -> Server (`hello`, Text Frame)
```json
{
  "type": "hello",
  "version": 2,
  "client_device_id": "dev-android-01",
  "client_pub": "<64-char lowercase hex>",
  "client_nonce": "<64-char lowercase hex>"
}
```

### 2.3 Key Schedule (RFC 5869 HKDF-SHA256)
1. `ecdh_shared = X25519(my_ephemeral_priv_32b, peer_ephemeral_pub_32b)` (reject if all-zero).
2. `ikm = ecdh_shared || psk` (64 bytes), `salt = client_nonce || server_nonce` (64 bytes).
3. `prk = HMAC-SHA256(key = salt, data = ikm)` (32 bytes).
4. `HKDF-Expand(prk, info, 32) = HMAC-SHA256(key = prk, data = UTF8(info) || [0x01])`:
   - `c2s_key  = HKDF-Expand(prk, "bifrost-v1-c2s",  32)`
   - `s2c_key  = HKDF-Expand(prk, "bifrost-v1-s2c",  32)`
   - `auth_key = HKDF-Expand(prk, "bifrost-v1-auth", 32)`
5. Transcript hash (32 bytes):
   ```
   transcript = SHA-256(
       UTF8("bifrost-v1") ||
       UTF8(client_device_id) ||
       UTF8(":") ||
       UTF8(server_device_id) ||
       client_pub_32b ||
       server_pub_32b ||
       client_nonce_32b ||
       server_nonce_32b
   )
   ```
6. Confirmation tags (32 bytes each, constant-time verified):
   - `server_tag = HMAC-SHA256(key = auth_key, data = UTF8("server-confirm") || transcript)`
   - `client_tag = HMAC-SHA256(key = auth_key, data = UTF8("client-confirm") || transcript)`

### 2.4 Step 2 — Server -> Client (`hello_ack`, Text Frame)
```json
{
  "type": "hello_ack",
  "version": 2,
  "server_device_id": "dev-win-hub",
  "server_pub": "<64-char lowercase hex>",
  "server_nonce": "<64-char lowercase hex>",
  "server_tag": "<64-char lowercase hex>"
}
```

### 2.5 Step 3 — Client -> Server (`auth_confirm`, Text Frame)
```json
{
  "type": "auth_confirm",
  "client_tag": "<64-char lowercase hex>"
}
```
Once `auth_confirm` succeeds, ALL subsequent traffic MUST use **Encrypted Binary Frames** (Section 3).

---

## 3. Encrypted Binary Frame Format (AES-256-GCM)

```
+--------------------+----------------------------------+--------------------+
| seq (8 bytes, BE)  | ciphertext (N bytes)             | gcm_tag (16 bytes) |
+--------------------+----------------------------------+--------------------+
```

- `seq`: Unsigned 64-bit big-endian counter starting at `0` per direction (`c2s_key` for Client->Server, `s2c_key` for Server->Client).
- Nonce (12 bytes): `[0x00, 0x00, 0x00, 0x00] || seq.to_be_bytes()`.
- AAD (8 bytes): `seq.to_be_bytes()`.
- Decrypted Inner Plaintext: `frame_kind (1 byte) || body`:
  - `0x01`: UTF-8 JSON `PacketEnvelope` (Section 4)
  - `0x02`: Binary `FileChunkFrame` (Section 5.1)
  - `0x03`: Binary `VideoStreamFrame` — Screen Mirroring (Section 5.2)
  - `0x04`: Binary `VideoStreamFrame` — Remote Camera Preview (Section 5.2)

---

## 4. Control Envelope & Payload Schemas (`frame_kind = 0x01`)

### 4.1 `PacketEnvelope`
```json
{
  "msg_id": "550e8400-e29b-41d4-a716-446655440000",
  "origin_id": "dev-android-01",
  "target_id": null,
  "hop_count": 0,
  "max_hops": 3,
  "lamport_ts": 42,
  "timestamp_ms": 1765613214000,
  "payload": { "type": "ping", "seq": 1, "sent_at_ms": 1765613214000 }
}
```
Kotlin `Json` MUST set `classDiscriminator = "type"`, `encodeDefaults = true`, `explicitNulls = true`, `ignoreUnknownKeys = true`.

### 4.2 `PacketPayload` Variants (22 Total, `"type"` in `snake_case`)

1. **`ping`**: `{ "type": "ping", "seq": u64, "sent_at_ms": u64 }`
2. **`pong`**: `{ "type": "pong", "seq": u64, "ping_sent_at_ms": u64 }`
3. **`presence_update`**:
   ```json
   {
     "type": "presence_update",
     "device_id": "dev-android-01",
     "device_name": "Pixel 9 Pro",
     "platform": "android",
     "app_version": "2.0.0",
     "battery_percent": 87,
     "is_charging": false,
     "screen_on": true,
     "clipboard_mode": "privileged_root",
     "sync_paused": false,
     "transport_kind": "lan",
     "rtt_ms": 4
   }
   ```
   (`transport_kind` and `rtt_ms` default to `null` when omitted by v1 peers.)
4. **`peer_disconnected`**: `{ "type": "peer_disconnected", "device_id": str, "reason": str }`
5. **`clipboard_update`**: `{ "type": "clipboard_update", "mime_type": "text/plain"|"image/png", "sha256": "<64-hex>", "byte_len": usize, "data_b64": "<std-b64>" }`
6. **`file_offer`**: `{ "type": "file_offer", "transfer_id": "<uuid>", "file_name": str, "mime_type": str, "total_bytes": u64, "chunk_size": u32, "total_chunks": u32, "file_sha256": "<64-hex>" }`
7. **`file_complete`**: `{ "type": "file_complete", "transfer_id": "<uuid>" }`
8. **`file_ack`**: `{ "type": "file_ack", "transfer_id": "<uuid>", "completed": bool, "verified": bool, "error": str|null }`
9. **`file_cancel`**: `{ "type": "file_cancel", "transfer_id": "<uuid>", "reason": str }`
10. **`notification_post`**:
    ```json
    {
      "type": "notification_post",
      "notif_key": "0|com.whatsapp|1001|null|10234",
      "app_package": "com.whatsapp",
      "app_name": "WhatsApp",
      "title": "Alice",
      "body": "Are we still on for 5pm?",
      "posted_at_ms": 1765613214000,
      "ongoing": false,
      "dismissible": true,
      "can_reply": true
    }
    ```
    (`can_reply` defaults to `false`.)
11. **`notification_dismiss`**: `{ "type": "notification_dismiss", "notif_key": str }`
12. **`notification_action`** (v2 Inline Quick-Reply):
    ```json
    {
      "type": "notification_action",
      "notif_key": "0|com.whatsapp|1001|null|10234",
      "action_id": "reply",
      "reply_text": "On my way!"
    }
    ```
13. **`screen_control`** (v2 Screen Mirroring Control):
    ```json
    {
      "type": "screen_control",
      "session_id": "550e8400-e29b-41d4-a716-446655440000",
      "action": "start",
      "max_width": 1080,
      "fps": 20,
      "quality": 70,
      "active": true,
      "error": null
    }
    ```
    - `action`: `"start" | "stop" | "configure" | "status"`
14. **`input_event`** (v2 Remote Touch / Mouse / Scroll / Keyboard / Nav):
    ```json
    {
      "type": "input_event",
      "session_id": "550e8400-e29b-41d4-a716-446655440000",
      "kind": "tap",
      "norm_x": 0.5,
      "norm_y": 0.35,
      "end_norm_x": 0.5,
      "end_norm_y": 0.35,
      "duration_ms": 50,
      "scroll_dx": 0.0,
      "scroll_dy": 0.0,
      "key_code": null,
      "text": null
    }
    ```
    - `kind`: `"tap" | "swipe" | "pointer_down" | "pointer_move" | "pointer_up" | "scroll" | "text" | "nav_back" | "nav_home" | "nav_recents" | "nav_lock" | "key"`
15. **`camera_control`** (v2 Cross-Device Camera):
    ```json
    {
      "type": "camera_control",
      "session_id": "550e8400-e29b-41d4-a716-446655440000",
      "action": "start_preview",
      "facing": "back",
      "quality": 75,
      "active": true,
      "error": null
    }
    ```
    - `action`: `"start_preview" | "stop_preview" | "switch_camera" | "capture_photo" | "status"`
    - `facing`: `"back" | "front"`
16. **`media_state`** (v2 Active Media Session State):
    ```json
    {
      "type": "media_state",
      "title": "Midnight City",
      "artist": "M83",
      "album": "Hurry Up, We're Dreaming",
      "is_playing": true,
      "volume_percent": 65
    }
    ```
17. **`media_command`** (v2 Bidirectional Media Control):
    ```json
    {
      "type": "media_command",
      "command": "play_pause",
      "volume_percent": null
    }
    ```
    - `command`: `"play" | "pause" | "play_pause" | "next" | "previous" | "volume_up" | "volume_down" | "set_volume"`
18. **`call_state`** (v2 Incoming / Active Call Sync & Control):
    ```json
    {
      "type": "call_state",
      "call_id": "call-01",
      "state": "ringing",
      "caller_name": "Alice",
      "caller_number": "+1-555-0100"
    }
    ```
    - `state`: `"ringing" | "active" | "ended" | "mute_ring" | "decline" | "dismiss"`
19. **`ring_device`** (v2 Find My Device):
    ```json
    {
      "type": "ring_device",
      "enable": true,
      "reason": "Find My Device"
    }
    ```
20. **`open_url`** (v2 URL Handoff — receivers MUST enforce `http://` or `https://` scheme!):
    ```json
    {
      "type": "open_url",
      "url": "https://example.com"
    }
    ```
21. **`state_sync_request`** (v2 Post-Reconnect State Reconciliation):
    ```json
    {
      "type": "state_sync_request",
      "last_known_lamport_ts": 42,
      "last_clipboard_sha256": null
    }
    ```
22. **`wifi_direct_offer`** (v2 Direct P2P Autonomous Group Owner Advertisement):
    ```json
    {
      "type": "wifi_direct_offer",
      "active": true,
      "ssid": "DIRECT-BF-Workstation",
      "passphrase": "<wpa2-passphrase>",
      "host": "192.168.137.1",
      "port": 9477
    }
    ```

---

## 5. Binary Data Frames (`0x02`, `0x03`, `0x04`)

### 5.1 Binary File Chunk Frame (`frame_kind = 0x02`)
```
+-----------------------+------------------------+-------------------------+------------------+
| transfer_id (16 B)    | chunk_index (4 B, BE)  | chunk_sha256 (32 B)     | chunk_data (...) |
+-----------------------+------------------------+-------------------------+------------------+
```
Fixed header: `52 bytes`.

### 5.2 Binary Video Stream Frame (`frame_kind = 0x03` Screen / `0x04` Camera)
```
+----------------------+----------------------+-------------------+-------------------+
| session_id (16 B)    | frame_seq (4 B, BE)  | timestamp_ms (8B) | width (2 B, BE)   |
+----------------------+----------------------+-------------------+-------------------+
| height (2 B, BE)     | codec (1 B)          | flags (1 B)       | frame_bytes (...) |
+----------------------+----------------------+-------------------+-------------------+
```
Fixed header: `34 bytes`.
- `session_id`: 16-byte raw RFC 4122 UUID matching `screen_control` / `camera_control` `session_id`.
- `frame_seq`: `u32` big-endian monotonic sequence.
- `timestamp_ms`: `u64` big-endian capture timestamp in epoch ms.
- `width`, `height`: `u16` big-endian pixel dimensions.
- `codec`: `0x01 = JPEG`, `0x02 = PNG`, `0x03 = H264_ANNEXB`.
- `flags`: bit 0 = keyframe, bits 1..2 = rotation (`0=0deg, 1=90deg, 2=180deg, 3=270deg`), bit 3 = front_camera.
- **Relay Backpressure**: Relays route `0x03`/`0x04` in `O(1)` RAM by `session_id` and drop stale queued video frames when >2 frames are pending for a peer.

---

## 6. Clipboard Deduplication & Loop-Prevention State Machine

Identical to v1 with default payload ceiling raised to `16 MiB` (`DEFAULT_MAX_CLIPBOARD_BYTES`), configurable per node. Includes SHA-256 content dedup, decoded RGBA8 pixel alias hashing (`SHA256(width_u32_be || height_u32_be || rgba8)`), 5-second echo suppression TTL, `(lamport_ts, origin_id)` total ordering, and cached `current_payload` replay upon `state_sync_request`.

---

## 7. Deterministic Cross-Language Test Vectors

### 7.1 Crypto Vector (Unchanged from v1)
- Inputs: `pairing_key = "bifrost-test-psk-2026"`, `client_device_id = "dev-client-a"`, `server_device_id = "dev-server-b"`, `client_priv = [0x11; 32]`, `server_priv = [0x22; 32]`, `client_nonce = [0x33; 32]`, `server_nonce = [0x44; 32]`, `frame_kind = 0x01`, `frame_body = UTF8("{\"hello\":1}")`, `seq = 0`.
- Expected verified outputs (Rust & Kotlin MUST match byte-for-byte):
  - `psk         = 1fc060babb16549c49de641b92964b553d6492445d4b913d34e9ce2eeb16fbcd`
  - `client_pub  = 7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13`
  - `server_pub  = 0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20`
  - `ecdh_shared = 9e004098efc091d4ec2663b4e9f5cfd4d7064571690b4bea97ab146ab9f35056`
  - `c2s_key     = f966f6dd2ee4187f12be815d61f30577776d90a12af94a7e52a58a3fc76bae7c`
  - `s2c_key     = 571ea0db3def3e1c0579d32dcfbbed06ceb018df4aae490a3679624c9b5baf52`
  - `auth_key    = 612fb95990a7c77108c8d688a6c9fd4daf1dd5e5c14c58fe6f9ea3f8b87724ad`
  - `transcript  = f8c45e37b966c274beb4bfbbec98018f877ee0b947644264cd95a87b76808fdc`
  - `server_tag  = eeb9dc99f83a9952b58e43c165056f0ed19e7b045f1d2d8309950fcda0e2f7c2`
  - `client_tag  = 1597382b146312137c860dc7f65f805c728a55c61b2db21a9a485cbc564effc1`
  - `sealed_seq0 = 0000000000000000267edbd527333383061cb2eb8aca8a54180191bfe0f632d672598b0d`

### 7.2 VideoStreamFrame Binary Vector (v2)
- `session_id = 01020304-0506-0708-090a-0b0c0d0e0f10`
- `frame_seq = 7`, `timestamp_ms = 1765615955792` (`0x0000019b16e96f50`), `width = 1080`, `height = 2400`, `codec = 0x01 (JPEG)`, `flags = 0x01 (keyframe)`, `data = [0xFF, 0xD8, 0xFF, 0xD9]`
- Expected 38-byte body hex:
  `0102030405060708090a0b0c0d0e0f10000000070000019b16e96f50043809600101ffd8ffd9`

---

## 8. QR Code Pairing Payload Schema (v2)

Desktop GUI renders a QR code containing either raw UTF-8 JSON or a `bifrost://pair?data=<base64url_no_pad_json>` URI. Both Desktop and Android parsers MUST accept both formats:

```json
{
  "v": 2,
  "id": "dev-win-hub",
  "name": "Workstation",
  "psk": "<64-hex-or-passphrase>",
  "urls": [
    "ws://192.168.137.1:9477/v1/bifrost",
    "ws://192.168.1.42:9477/v1/bifrost",
    "ws://100.64.0.12:9477/v1/bifrost"
  ],
  "wifi_direct": {
    "ssid": "DIRECT-BF-Workstation",
    "passphrase": "<wpa2-passphrase>",
    "host": "192.168.137.1",
    "port": 9477
  }
}
```
`wifi_direct` is optional (`null`/omitted when Wi-Fi Direct hosting is inactive). Wi-Fi Direct and LAN `ws://` URLs MUST be ordered before Tailscale (`100.64.0.0/10`) URLs so scanners immediately prefer the fastest local path and fail over cleanly when away.
