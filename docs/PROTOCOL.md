# Bifrost Wire Protocol Specification (v1)

This document is the authoritative, byte-exact wire contract shared across the Rust (`bifrost-core`, `bifrost-desktop`) and Kotlin (`android/` — `com.bifrost.app`) implementations of **Bifrost v1**.

---

## 1. Transport & Endpoint

- **Protocol**: WebSocket (RFC 6455) over TCP (`ws://<host>:<port>/v1/bifrost`).
- **Default Port**: `9477` (`DEFAULT_PORT = 9477`).
- **WebSocket Path**: `/v1/bifrost` (servers SHOULD accept `/v1/bifrost` and optionally `/`).
- **Discovery Policy**: Explicit static/configured LAN and Tailscale/VPN endpoints only. **Zero mDNS/SSDP broadcast spam.**
- **Frame Size Limit**: `MAX_FRAME_BYTES = 16_777_216` (`16 MiB`). Any incoming WebSocket frame exceeding this limit MUST immediately close the connection.
- **Close Codes**:
  - `4001`: Authentication / handshake failure (wrong PSK, invalid tag, unsupported protocol version, self-connection, low-order X25519 key).
  - `4002`: Protocol violation (e.g., Text frame received after handshake completion, malformed binary frame, out-of-order sequence number, AEAD decryption failure).
  - `4003`: Duplicate peer connection closed by deterministic tie-breaker.
- **Handshake Timeout**: `10 seconds` from TCP/WebSocket upgrade completion.

---

## 2. Cryptographic Handshake (Mutual X25519 + PSK + HKDF-SHA256)

The handshake consists of **3 WebSocket Text Frames (UTF-8 JSON)**: `hello`, `hello_ack`, and `auth_confirm`.

### 2.1 Primitives & Encoding Conventions
- **Normalized Pre-Shared Key (`psk`)**:
  ```
  psk = SHA-256(UTF8(pairing_key.trim()))   // 32 bytes
  ```
- **Hex Encoding**: All 32-byte keys, nonces, authentication tags, and SHA-256 hashes serialized in JSON MUST be **64-character lowercase hexadecimal** (`[0-9a-f]{64}`).
- **Base64 Encoding**: Clipboard `data_b64` MUST use **Standard RFC 4648 Base64 with `=` padding** (no line wraps).
- **X25519**: Raw 32-byte RFC 7748 keys (Rust `x25519-dalek` / Kotlin BouncyCastle `org.bouncycastle.math.ec.rfc7748.X25519`). Reject any ECDH shared secret that is all-zero (`[0u8; 32]`).

### 2.2 Step 1 — Client -> Server (`hello`, Text Frame)
```json
{
  "type": "hello",
  "version": 1,
  "client_device_id": "dev-android-01",
  "client_pub": "<64-char lowercase hex of 32-byte ephemeral X25519 public key>",
  "client_nonce": "<64-char lowercase hex of 32-byte CSPRNG random nonce>"
}
```
Server validates:
- `version == 1`
- `client_device_id` is non-empty and `client_device_id != server_device_id`
- `client_pub` and `client_nonce` decode to exactly 32 bytes each.

### 2.3 Key Schedule (RFC 5869 HKDF-SHA256)
Once both `(client_pub, client_nonce)` and `(server_pub, server_nonce)` are known:

1. Ephemeral ECDH shared secret (32 bytes):
   ```
   ecdh_shared = X25519(my_ephemeral_priv_32b, peer_ephemeral_pub_32b)
   ```
   Abort with code `4001` if `ecdh_shared == [0u8; 32]`.

2. Extract & Expand (RFC 5869):
   ```
   ikm  = ecdh_shared || psk                 // 64 bytes
   salt = client_nonce || server_nonce       // 64 bytes
   prk  = HMAC-SHA256(key = salt, data = ikm) // 32 bytes
   ```
   Because `L = 32 == HashLen (32)`, `N = 1`, so RFC 5869 `HKDF-Expand(prk, info, 32)` is identically:
   ```
   HKDF-Expand(prk, info, 32) = HMAC-SHA256(key = prk, data = UTF8(info) || [0x01])
   ```
   Derive three 32-byte keys:
   - `c2s_key  = HKDF-Expand(prk, "bifrost-v1-c2s",  32)` (AES-256-GCM key: Client -> Server)
   - `s2c_key  = HKDF-Expand(prk, "bifrost-v1-s2c",  32)` (AES-256-GCM key: Server -> Client)
   - `auth_key = HKDF-Expand(prk, "bifrost-v1-auth", 32)` (HMAC-SHA256 key for handshake confirmation)

3. Transcript Hash (32 bytes):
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
   (Note: `client_pub_32b`, `server_pub_32b`, `client_nonce_32b`, `server_nonce_32b` are the raw 32-byte binary arrays, NOT hex ASCII strings.)

4. Mutual Confirmation Tags (32 bytes each):
   ```
   server_tag = HMAC-SHA256(key = auth_key, data = UTF8("server-confirm") || transcript)
   client_tag = HMAC-SHA256(key = auth_key, data = UTF8("client-confirm") || transcript)
   ```

### 2.4 Step 2 — Server -> Client (`hello_ack`, Text Frame)
```json
{
  "type": "hello_ack",
  "version": 1,
  "server_device_id": "dev-win-hub",
  "server_pub": "<64-char lowercase hex>",
  "server_nonce": "<64-char lowercase hex>",
  "server_tag": "<64-char lowercase hex>"
}
```
Client validates `version == 1`, `server_device_id != client_device_id`, derives keys and transcript, and verifies `server_tag` in **constant time**. If invalid, close with `4001`.

### 2.5 Step 3 — Client -> Server (`auth_confirm`, Text Frame)
```json
{
  "type": "auth_confirm",
  "client_tag": "<64-char lowercase hex>"
}
```
Server verifies `client_tag` in **constant time**. If invalid, close with `4001`.

**Post-Handshake Lock**: Once `auth_confirm` succeeds, ALL subsequent communication MUST use **WebSocket Binary Frames** encrypted via Section 3. Receiving any WebSocket Text Frame MUST close the connection with code `4002`.

---

## 3. Encrypted Binary Frame Format (AES-256-GCM)

Every post-handshake WebSocket Binary Frame has the exact byte layout:

```
+--------------------+----------------------------------+--------------------+
| seq (8 bytes, BE)  | ciphertext (N bytes)             | gcm_tag (16 bytes) |
+--------------------+----------------------------------+--------------------+
```

- Minimum valid wire frame length: `8 + 1 + 16 = 25` bytes.
- `seq`: Unsigned 64-bit big-endian integer starting at `0` independently in each direction (`0, 1, 2, ...`).
  - Client -> Server encrypts with `c2s_key` and `tx_seq`.
  - Server -> Client encrypts with `s2c_key` and `tx_seq`.
  - Receiver maintains `expected_rx_seq` (starting at `0`). If `wire_seq != expected_rx_seq` (replay, drop, or reorder) or `tx_seq == u64::MAX`, abort connection with code `4002`.
- **AES-256-GCM Parameters**:
  - Key: 32 bytes (`c2s_key` or `s2c_key`).
  - Nonce (IV, 12 bytes): `[0x00, 0x00, 0x00, 0x00] || seq.to_be_bytes()`.
  - AAD (Associated Authenticated Data, 8 bytes): `seq.to_be_bytes()`.
  - Auth Tag Length: 128 bits (16 bytes), appended immediately after ciphertext.
- **Decrypted Inner Plaintext**:
  ```
  +-------------------+-------------------------------+
  | frame_kind (1 B)  | body (N - 1 bytes)            |
  +-------------------+-------------------------------+
  ```
  - `frame_kind = 0x01`: `body` is a UTF-8 JSON `PacketEnvelope` (Section 4).
  - `frame_kind = 0x02`: `body` is a raw binary `FileChunkFrame` (Section 5).
  - Any other `frame_kind` MUST close the connection with code `4002`.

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
  "payload": {
    "type": "ping",
    "seq": 1,
    "sent_at_ms": 1765613214000
  }
}
```
Field rules:
- `msg_id`: UUID v4 string unique per originated message.
- `origin_id`: Device ID of the original creator.
- `target_id`: `null` for mesh broadcast, or `"<device_id>"` for unicast delivery. (Kotlin `Json` MUST set `encodeDefaults = true`, `explicitNulls = true`, `ignoreUnknownKeys = true`, `classDiscriminator = "type"`.)
- `hop_count`: Starts at `0`; incremented by `1` on each relay hop.
- `max_hops`: Default `3`. Relays MUST NOT forward when `hop_count >= max_hops`.
- `lamport_ts`: Sender's logical Lamport timestamp (unsigned 64-bit integer).
- `timestamp_ms`: Wall-clock Unix epoch milliseconds (unsigned 64-bit integer, informational).
- **Relay Invariant**: Relay nodes MUST preserve `msg_id`, `origin_id`, `target_id`, `lamport_ts`, `timestamp_ms`, and `payload` unchanged; ONLY `hop_count` is incremented. Every node maintains a bounded `4,096`-entry FIFO/LRU `seen_msg_ids` set and drops duplicates or `origin_id == local_device_id`.

### 4.2 `PacketPayload` Variants (`"type"` in `snake_case`)

#### 1. `ping`
```json
{
  "type": "ping",
  "seq": 1,
  "sent_at_ms": 1765613214000
}
```

#### 2. `pong`
```json
{
  "type": "pong",
  "seq": 1,
  "ping_sent_at_ms": 1765613214000
}
```

#### 3. `presence_update`
Sent immediately after handshake lock, on state/battery change, and replayed by hubs for all known peers when a new peer joins.
```json
{
  "type": "presence_update",
  "device_id": "dev-android-01",
  "device_name": "Pixel 9 Pro",
  "platform": "android",
  "app_version": "1.0.0",
  "battery_percent": 87,
  "is_charging": false,
  "screen_on": true,
  "clipboard_mode": "privileged_root",
  "sync_paused": false
}
```
- `platform`: `"windows" | "linux" | "android"`
- `battery_percent`: `0..=100` or `null`
- `is_charging`: `bool` or `null`
- `clipboard_mode`: e.g., `"win32_event"`, `"wayland_data_control"`, `"x11_xfixes"`, `"privileged_root"`, `"lsposed_hook"`, `"standard_fallback"`

#### 4. `peer_disconnected`
```json
{
  "type": "peer_disconnected",
  "device_id": "dev-android-01",
  "reason": "connection_closed"
}
```

#### 5. `clipboard_update`
```json
{
  "type": "clipboard_update",
  "mime_type": "text/plain",
  "sha256": "<64-char lowercase hex of decoded raw bytes>",
  "byte_len": 12,
  "data_b64": "SGVsbG8gd29ybGQh"
}
```
- `mime_type`: `"text/plain"` (UTF-8) or `"image/png"` (PNG).
- Size cap: `MAX_CLIPBOARD_BYTES = 8_388_608` (`8 MiB` decoded). Receivers MUST reject payloads where `byte_len > MAX_CLIPBOARD_BYTES`, `decoded.len() != byte_len`, or `sha256(decoded) != sha256`.

#### 6. `file_offer`
```json
{
  "type": "file_offer",
  "transfer_id": "550e8400-e29b-41d4-a716-446655440000",
  "file_name": "report.pdf",
  "mime_type": "application/octet-stream",
  "total_bytes": 1048576,
  "chunk_size": 65536,
  "total_chunks": 16,
  "file_sha256": "<64-char lowercase hex of entire file>"
}
```
- `total_bytes == 0` is valid (`total_chunks == 0`, followed directly by `file_complete`).
- Default `chunk_size = 65536` (`64 KiB`), max `262144` (`256 KiB`).

#### 7. `file_complete`
Sent by sender immediately after the final `FileChunkFrame` (`0x02`).
```json
{
  "type": "file_complete",
  "transfer_id": "550e8400-e29b-41d4-a716-446655440000"
}
```

#### 8. `file_ack`
Sent unicast (`target_id = Some(sender_origin_id)`) by each receiver upon completion or verification failure.
```json
{
  "type": "file_ack",
  "transfer_id": "550e8400-e29b-41d4-a716-446655440000",
  "completed": true,
  "verified": true,
  "error": null
}
```

#### 9. `file_cancel`
```json
{
  "type": "file_cancel",
  "transfer_id": "550e8400-e29b-41d4-a716-446655440000",
  "reason": "cancelled_by_user"
}
```

#### 10. `notification_post`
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
  "dismissible": true
}
```

#### 11. `notification_dismiss`
```json
{
  "type": "notification_dismiss",
  "notif_key": "0|com.whatsapp|1001|null|10234"
}
```

---

## 5. Binary File Chunk Frame (`frame_kind = 0x02`)

Body bytes immediately following `frame_kind` byte (`0x02`):

```
+-----------------------+------------------------+-------------------------+------------------+
| transfer_id (16 B)    | chunk_index (4 B, BE)  | chunk_sha256 (32 B)     | chunk_data (...) |
+-----------------------+------------------------+-------------------------+------------------+
```

- `transfer_id`: 16-byte raw RFC 4122 UUID bytes (matching `file_offer.transfer_id`).
- `chunk_index`: Unsigned 32-bit big-endian zero-based chunk sequence (`0, 1, ..., total_chunks - 1`).
- `chunk_sha256`: Raw 32-byte SHA-256 of `chunk_data`.
- `chunk_data`: Raw file bytes (`len <= chunk_size`).
- **Streaming & Relay Rules**:
  - Receivers verify `chunk_index == expected_chunk_index` and `SHA-256(chunk_data) == chunk_sha256`, update a streaming full-file `SHA-256` hasher, and write directly to `<download_dir>/<sanitized_name>.<transfer_id>.bifrost.part` (`O(chunk_size)` RAM).
  - Relays record `transfer_id -> (origin_peer, target_id)` on `file_offer` and forward `0x02` frames directly to target/other peers in `O(1)` RAM without buffering the file.
  - On `file_complete`, receiver verifies `received_chunks == total_chunks`, `received_bytes == total_bytes`, and `full_sha256 == file_sha256`, atomically renames `.part` to the collision-free final path, and emits unicast `file_ack`. On any mismatch or `file_cancel`, delete the `.part` file immediately.

---

## 6. Clipboard Deduplication & Loop-Prevention State Machine

Every node maintains:
- `local_device_id: String`
- `lamport_clock: u64` (starts at `0`)
- `current_state: Option<{ sha256: String, lamport_ts: u64, origin_id: String }>`
- `recent_hashes: VecDeque<(String, Instant)>` (5-second suppression TTL)
- `alias_hashes: VecDeque<(String, Instant)>` (5-second suppression TTL for decoded RGBA8 pixel hashes `SHA256(width_u32_be || height_u32_be || rgba8_bytes)` when OS clipboard re-compresses PNG bitmaps)

### Local Clipboard Change (`on_local_change(mime, raw_bytes)`)
1. If `raw_bytes.len() > MAX_CLIPBOARD_BYTES` or empty -> ignore.
2. Compute `hash = sha256_hex(raw_bytes)`. If `mime == image/png`, also check `rgba_hash` against `alias_hashes`.
3. **Self-Echo Check**: If `current_state.sha256 == hash`, OR `hash` (or its `rgba_hash`) is present in non-expired `recent_hashes` / `alias_hashes` -> **SUPPRESS** (do not bump clock, do not send).
4. Otherwise:
   - `lamport_clock += 1`
   - `current_state = Some({ sha256: hash, lamport_ts: lamport_clock, origin_id: local_device_id })`
   - Emit `PacketEnvelope` with `lamport_ts = lamport_clock` and `PacketPayload::ClipboardUpdate`.

### Remote Clipboard Update (`on_remote_update(origin_id, remote_ts, payload)`)
1. Reject if `origin_id == local_device_id`.
2. Decode `data_b64`; reject if `decoded.len() != byte_len`, `byte_len > MAX_CLIPBOARD_BYTES`, or `sha256_hex(decoded) != payload.sha256`.
3. Always advance local Lamport clock:
   ```
   lamport_clock = max(lamport_clock, remote_ts) + 1
   ```
4. Total ordering comparison: remote wins iff `current_state.is_none()` OR `(remote_ts, origin_id) > (cur.lamport_ts, cur.origin_id)`.
5. If `current_state.sha256 == payload.sha256`:
   - Content already matches active clipboard -> update `current_state` metadata if remote wins ordering, and return `None` (**do NOT rewrite OS clipboard**).
6. If remote wins ordering:
   - Record `payload.sha256` in `recent_hashes` (5s TTL).
   - Update `current_state = Some({ sha256: payload.sha256, lamport_ts: remote_ts, origin_id })`.
   - Return `Some(ClipboardPayload)` for the OS adapter to write (and if `image/png`, OS adapter registers the decoded RGBA8 pixel hash via `register_os_pixel_alias`).
7. Otherwise (stale/superseded remote update): return `None`.

---

## 7. Deterministic Cross-Language Cryptographic Test Vector

Both Rust (`core/src/crypto.rs`) and Kotlin (`android/app/src/test/java/com/bifrost/app/crypto/BifrostCryptoTest.kt`) MUST test these exact deterministic inputs and verify identical outputs:

- `pairing_key`: `"bifrost-test-psk-2026"`
- `client_device_id`: `"dev-client-a"`
- `server_device_id`: `"dev-server-b"`
- `client_priv`: `[0x11; 32]` (32 bytes of `0x11`)
- `server_priv`: `[0x22; 32]` (32 bytes of `0x22`)
- `client_nonce`: `[0x33; 32]` (32 bytes of `0x33`)
- `server_nonce`: `[0x44; 32]` (32 bytes of `0x44`)
- `frame_kind`: `0x01`
- `frame_body`: `UTF8("{\"hello\":1}")`
- `seq`: `0` (first Client -> Server encrypted frame using `c2s_key`)

Both implementations MUST derive identical 32-byte `psk`, `client_pub`, `server_pub`, `ecdh_shared`, `c2s_key`, `s2c_key`, `auth_key`, `transcript`, `server_tag`, `client_tag`, and byte-for-byte identical encrypted binary frame bytes for `seq = 0`.
