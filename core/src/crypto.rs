use crate::error::CoreError;
use crate::protocol::{
    FRAME_KIND_CAMERA_FRAME, FRAME_KIND_CONTROL, FRAME_KIND_FILE_CHUNK, FRAME_KIND_SCREEN_FRAME,
    MAX_FRAME_BYTES,
};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

type HmacSha256 = Hmac<Sha256>;

const MIN_WIRE_FRAME_BYTES: usize = 8 + 1 + 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionKeys {
    pub c2s_key: [u8; 32],
    pub s2c_key: [u8; 32],
    pub auth_key: [u8; 32],
}

pub fn derive_psk(pairing_key: &str) -> [u8; 32] {
    sha256_bytes(pairing_key.trim().as_bytes())
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha256_bytes(data))
}

pub fn generate_ephemeral_keypair() -> (StaticSecret, [u8; 32]) {
    let secret = StaticSecret::random_from_rng(OsRng);
    let public = PublicKey::from(&secret).to_bytes();
    (secret, public)
}

pub fn x25519_public_from_secret(secret_bytes: &[u8; 32]) -> [u8; 32] {
    let secret = StaticSecret::from(*secret_bytes);
    PublicKey::from(&secret).to_bytes()
}

pub fn x25519_diffie_hellman(
    my_secret: &StaticSecret,
    peer_pub_bytes: &[u8; 32],
) -> Result<[u8; 32], CoreError> {
    let peer_pub = PublicKey::from(*peer_pub_bytes);
    let shared = my_secret.diffie_hellman(&peer_pub);
    let bytes = shared.to_bytes();
    if !shared.was_contributory() || bytes == [0u8; 32] {
        return Err(CoreError::AuthFailed(
            "low-order X25519 key produced all-zero shared secret".into(),
        ));
    }
    Ok(bytes)
}

pub fn generate_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    OsRng.fill_bytes(&mut nonce);
    nonce
}

pub fn decode_hex_32(input: &str) -> Result<[u8; 32], CoreError> {
    if input.len() != 64 || !input.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(CoreError::AuthFailed(
            "expected 64-character lowercase hex string".into(),
        ));
    }
    let decoded = hex::decode(input)
        .map_err(|e| CoreError::AuthFailed(format!("invalid hex encoding: {e}")))?;
    decoded
        .try_into()
        .map_err(|_| CoreError::AuthFailed("decoded hex is not 32 bytes".into()))
}

pub fn derive_session_keys(
    ecdh_shared: &[u8; 32],
    psk: &[u8; 32],
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
) -> SessionKeys {
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(ecdh_shared);
    ikm[32..].copy_from_slice(psk);

    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(client_nonce);
    salt[32..].copy_from_slice(server_nonce);

    let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);

    let mut c2s_key = [0u8; 32];
    let mut s2c_key = [0u8; 32];
    let mut auth_key = [0u8; 32];

    hk.expand(b"bifrost-v1-c2s", &mut c2s_key)
        .expect("32-byte HKDF expand cannot fail");
    hk.expand(b"bifrost-v1-s2c", &mut s2c_key)
        .expect("32-byte HKDF expand cannot fail");
    hk.expand(b"bifrost-v1-auth", &mut auth_key)
        .expect("32-byte HKDF expand cannot fail");

    SessionKeys {
        c2s_key,
        s2c_key,
        auth_key,
    }
}

pub fn compute_transcript_hash(
    client_id: &str,
    server_id: &str,
    client_pub: &[u8; 32],
    server_pub: &[u8; 32],
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"bifrost-v1");
    hasher.update(client_id.as_bytes());
    hasher.update(b":");
    hasher.update(server_id.as_bytes());
    hasher.update(client_pub);
    hasher.update(server_pub);
    hasher.update(client_nonce);
    hasher.update(server_nonce);
    hasher.finalize().into()
}

pub fn compute_auth_tag(auth_key: &[u8; 32], label: &str, transcript: &[u8; 32]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(auth_key)
        .expect("HMAC-SHA256 accepts keys of any size");
    mac.update(label.as_bytes());
    mac.update(transcript);
    mac.finalize().into_bytes().into()
}

pub fn verify_auth_tag(
    auth_key: &[u8; 32],
    label: &str,
    transcript: &[u8; 32],
    expected_tag: &[u8; 32],
) -> bool {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(auth_key)
        .expect("HMAC-SHA256 accepts keys of any size");
    mac.update(label.as_bytes());
    mac.update(transcript);
    mac.verify_slice(expected_tag).is_ok()
}

pub(crate) struct FrameSealer {
    cipher: Aes256Gcm,
    tx_seq: u64,
}

impl FrameSealer {
    pub(crate) fn seal_frame(&mut self, frame_kind: u8, body: &[u8]) -> Result<Vec<u8>, CoreError> {
        if self.tx_seq == u64::MAX {
            return Err(CoreError::ProtocolViolation(
                "TX sequence counter exhausted".into(),
            ));
        }

        let wire_len = 8usize
            .checked_add(1)
            .and_then(|v| v.checked_add(body.len()))
            .and_then(|v| v.checked_add(16))
            .ok_or(CoreError::PayloadTooLarge {
                size: usize::MAX,
                max: MAX_FRAME_BYTES,
            })?;
        if wire_len > MAX_FRAME_BYTES {
            return Err(CoreError::PayloadTooLarge {
                size: wire_len,
                max: MAX_FRAME_BYTES,
            });
        }

        let seq_bytes = self.tx_seq.to_be_bytes();
        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[4..12].copy_from_slice(&seq_bytes);

        let mut plaintext = Vec::with_capacity(1 + body.len());
        plaintext.push(frame_kind);
        plaintext.extend_from_slice(body);

        let ciphertext = self
            .cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &plaintext,
                    aad: &seq_bytes,
                },
            )
            .map_err(|_| CoreError::Crypto("AES-256-GCM encryption failed".into()))?;

        let mut wire = Vec::with_capacity(8 + ciphertext.len());
        wire.extend_from_slice(&seq_bytes);
        wire.extend_from_slice(&ciphertext);

        self.tx_seq += 1;
        Ok(wire)
    }
}

pub(crate) struct FrameOpener {
    cipher: Aes256Gcm,
    rx_seq: u64,
}

impl FrameOpener {
    pub(crate) fn open_frame(&mut self, wire_bytes: &[u8]) -> Result<(u8, Vec<u8>), CoreError> {
        if wire_bytes.len() > MAX_FRAME_BYTES {
            return Err(CoreError::PayloadTooLarge {
                size: wire_bytes.len(),
                max: MAX_FRAME_BYTES,
            });
        }
        if wire_bytes.len() < MIN_WIRE_FRAME_BYTES {
            return Err(CoreError::ProtocolViolation(format!(
                "encrypted frame too short: {} bytes (min {})",
                wire_bytes.len(),
                MIN_WIRE_FRAME_BYTES
            )));
        }
        if self.rx_seq == u64::MAX {
            return Err(CoreError::ProtocolViolation(
                "RX sequence counter exhausted".into(),
            ));
        }

        let seq_bytes = &wire_bytes[0..8];
        let wire_seq = u64::from_be_bytes(
            seq_bytes
                .try_into()
                .expect("8-byte slice always fits u64"),
        );
        if wire_seq != self.rx_seq {
            return Err(CoreError::ProtocolViolation(format!(
                "out-of-order or replayed frame: expected seq {}, got {}",
                self.rx_seq, wire_seq
            )));
        }

        let mut nonce_bytes = [0u8; 12];
        nonce_bytes[4..12].copy_from_slice(seq_bytes);

        let plaintext = self
            .cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &wire_bytes[8..],
                    aad: seq_bytes,
                },
            )
            .map_err(|_| CoreError::Crypto("AES-256-GCM decryption/authentication failed".into()))?;

        if plaintext.is_empty() {
            return Err(CoreError::ProtocolViolation(
                "decrypted frame plaintext is empty".into(),
            ));
        }

        let frame_kind = plaintext[0];
        if !matches!(
            frame_kind,
            FRAME_KIND_CONTROL
                | FRAME_KIND_FILE_CHUNK
                | FRAME_KIND_SCREEN_FRAME
                | FRAME_KIND_CAMERA_FRAME
        ) {
            return Err(CoreError::ProtocolViolation(format!(
                "unknown frame kind: 0x{frame_kind:02x}"
            )));
        }

        self.rx_seq += 1;
        Ok((frame_kind, plaintext[1..].to_vec()))
    }
}

pub struct FrameCipher {
    sealer: FrameSealer,
    opener: FrameOpener,
}

impl FrameCipher {
    pub fn new_client(keys: &SessionKeys) -> Self {
        Self {
            sealer: FrameSealer {
                cipher: Aes256Gcm::new_from_slice(&keys.c2s_key)
                    .expect("32-byte AES-256-GCM key is valid"),
                tx_seq: 0,
            },
            opener: FrameOpener {
                cipher: Aes256Gcm::new_from_slice(&keys.s2c_key)
                    .expect("32-byte AES-256-GCM key is valid"),
                rx_seq: 0,
            },
        }
    }

    pub fn new_server(keys: &SessionKeys) -> Self {
        Self {
            sealer: FrameSealer {
                cipher: Aes256Gcm::new_from_slice(&keys.s2c_key)
                    .expect("32-byte AES-256-GCM key is valid"),
                tx_seq: 0,
            },
            opener: FrameOpener {
                cipher: Aes256Gcm::new_from_slice(&keys.c2s_key)
                    .expect("32-byte AES-256-GCM key is valid"),
                rx_seq: 0,
            },
        }
    }

    pub fn seal_frame(&mut self, frame_kind: u8, body: &[u8]) -> Result<Vec<u8>, CoreError> {
        self.sealer.seal_frame(frame_kind, body)
    }

    pub fn open_frame(&mut self, wire_bytes: &[u8]) -> Result<(u8, Vec<u8>), CoreError> {
        self.opener.open_frame(wire_bytes)
    }

    pub(crate) fn into_split(self) -> (FrameSealer, FrameOpener) {
        (self.sealer, self.opener)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_protocol_v1_vector() {
        let pairing_key = "bifrost-test-psk-2026";
        let client_device_id = "dev-client-a";
        let server_device_id = "dev-server-b";
        let client_priv = [0x11u8; 32];
        let server_priv = [0x22u8; 32];
        let client_nonce = [0x33u8; 32];
        let server_nonce = [0x44u8; 32];
        let frame_kind = FRAME_KIND_CONTROL;
        let frame_body = br#"{"hello":1}"#;

        let psk = derive_psk(pairing_key);
        let client_secret = StaticSecret::from(client_priv);
        let server_secret = StaticSecret::from(server_priv);
        let client_pub = x25519_public_from_secret(&client_priv);
        let server_pub = x25519_public_from_secret(&server_priv);

        let ecdh_client = x25519_diffie_hellman(&client_secret, &server_pub).unwrap();
        let ecdh_server = x25519_diffie_hellman(&server_secret, &client_pub).unwrap();
        assert_eq!(ecdh_client, ecdh_server);

        let keys = derive_session_keys(&ecdh_client, &psk, &client_nonce, &server_nonce);
        let transcript = compute_transcript_hash(
            client_device_id,
            server_device_id,
            &client_pub,
            &server_pub,
            &client_nonce,
            &server_nonce,
        );
        let server_tag = compute_auth_tag(&keys.auth_key, "server-confirm", &transcript);
        let client_tag = compute_auth_tag(&keys.auth_key, "client-confirm", &transcript);

        assert!(verify_auth_tag(
            &keys.auth_key,
            "server-confirm",
            &transcript,
            &server_tag
        ));
        assert!(verify_auth_tag(
            &keys.auth_key,
            "client-confirm",
            &transcript,
            &client_tag
        ));
        assert!(!verify_auth_tag(
            &keys.auth_key,
            "server-confirm",
            &transcript,
            &client_tag
        ));

        let mut client_cipher = FrameCipher::new_client(&keys);
        let mut server_cipher = FrameCipher::new_server(&keys);

        let sealed = client_cipher.seal_frame(frame_kind, frame_body).unwrap();
        assert_eq!(sealed.len(), 8 + 1 + frame_body.len() + 16);
        assert_eq!(&sealed[0..8], &0u64.to_be_bytes());

        let (decoded_kind, decoded_body) = server_cipher.open_frame(&sealed).unwrap();
        assert_eq!(decoded_kind, frame_kind);
        assert_eq!(decoded_body, frame_body);

        // Cross-check RFC 5869 HKDF against explicit HMAC-SHA256 Extract/Expand
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(&client_nonce);
        salt[32..].copy_from_slice(&server_nonce);
        let mut ikm = [0u8; 64];
        ikm[..32].copy_from_slice(&ecdh_client);
        ikm[32..].copy_from_slice(&psk);
        let mut extract = <HmacSha256 as Mac>::new_from_slice(&salt).unwrap();
        extract.update(&ikm);
        let prk: [u8; 32] = extract.finalize().into_bytes().into();
        for (info, derived) in [
            (&b"bifrost-v1-c2s"[..], keys.c2s_key),
            (&b"bifrost-v1-s2c"[..], keys.s2c_key),
            (&b"bifrost-v1-auth"[..], keys.auth_key),
        ] {
            let mut expand = <HmacSha256 as Mac>::new_from_slice(&prk).unwrap();
            expand.update(info);
            expand.update(&[0x01]);
            let expected: [u8; 32] = expand.finalize().into_bytes().into();
            assert_eq!(derived, expected);
        }

        // Pin deterministic protocol v1 vector values for cross-language verification
        assert_eq!(
            hex::encode(psk),
            "1fc060babb16549c49de641b92964b553d6492445d4b913d34e9ce2eeb16fbcd"
        );
        assert_eq!(
            hex::encode(client_pub),
            "7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13"
        );
        assert_eq!(
            hex::encode(server_pub),
            "0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20"
        );
        assert_eq!(
            hex::encode(ecdh_client),
            "9e004098efc091d4ec2663b4e9f5cfd4d7064571690b4bea97ab146ab9f35056"
        );
        assert_eq!(
            hex::encode(keys.c2s_key),
            "f966f6dd2ee4187f12be815d61f30577776d90a12af94a7e52a58a3fc76bae7c"
        );
        assert_eq!(
            hex::encode(keys.s2c_key),
            "571ea0db3def3e1c0579d32dcfbbed06ceb018df4aae490a3679624c9b5baf52"
        );
        assert_eq!(
            hex::encode(keys.auth_key),
            "612fb95990a7c77108c8d688a6c9fd4daf1dd5e5c14c58fe6f9ea3f8b87724ad"
        );
        assert_eq!(
            hex::encode(transcript),
            "f8c45e37b966c274beb4bfbbec98018f877ee0b947644264cd95a87b76808fdc"
        );
        assert_eq!(
            hex::encode(server_tag),
            "eeb9dc99f83a9952b58e43c165056f0ed19e7b045f1d2d8309950fcda0e2f7c2"
        );
        assert_eq!(
            hex::encode(client_tag),
            "1597382b146312137c860dc7f65f805c728a55c61b2db21a9a485cbc564effc1"
        );
        assert_eq!(
            hex::encode(&sealed),
            "0000000000000000267edbd527333383061cb2eb8aca8a54180191bfe0f632d672598b0d"
        );

        println!("=== BIFROST V1 DETERMINISTIC VECTOR ===");
        println!("psk          = {}", hex::encode(psk));
        println!("client_pub   = {}", hex::encode(client_pub));
        println!("server_pub   = {}", hex::encode(server_pub));
        println!("ecdh_shared  = {}", hex::encode(ecdh_client));
        println!("c2s_key      = {}", hex::encode(keys.c2s_key));
        println!("s2c_key      = {}", hex::encode(keys.s2c_key));
        println!("auth_key     = {}", hex::encode(keys.auth_key));
        println!("transcript   = {}", hex::encode(transcript));
        println!("server_tag   = {}", hex::encode(server_tag));
        println!("client_tag   = {}", hex::encode(client_tag));
        println!("sealed_seq0  = {}", hex::encode(&sealed));
        println!("=======================================");
    }

    #[test]
    fn psk_trims_whitespace() {
        assert_eq!(
            derive_psk("  bifrost-test-psk-2026 \n\t "),
            derive_psk("bifrost-test-psk-2026")
        );
    }

    #[test]
    fn rejects_low_order_x25519_public_key() {
        let (secret, _) = generate_ephemeral_keypair();
        let zero_pub = [0u8; 32];
        assert!(matches!(
            x25519_diffie_hellman(&secret, &zero_pub),
            Err(CoreError::AuthFailed(_))
        ));
    }

    #[test]
    fn frame_cipher_rejects_replay_reorder_tamper_and_bad_kind() {
        let keys = SessionKeys {
            c2s_key: [0xA1; 32],
            s2c_key: [0xB2; 32],
            auth_key: [0xC3; 32],
        };
        let mut client = FrameCipher::new_client(&keys);
        let mut server = FrameCipher::new_server(&keys);

        let f0 = client.seal_frame(FRAME_KIND_CONTROL, b"first").unwrap();
        let f1 = client.seal_frame(FRAME_KIND_FILE_CHUNK, b"second").unwrap();

        // Out-of-order rejected before advancing rx_seq
        assert!(matches!(
            server.open_frame(&f1),
            Err(CoreError::ProtocolViolation(_))
        ));

        // Normal seq 0 succeeds
        assert_eq!(
            server.open_frame(&f0).unwrap(),
            (FRAME_KIND_CONTROL, b"first".to_vec())
        );

        // Replay of seq 0 rejected
        assert!(matches!(
            server.open_frame(&f0),
            Err(CoreError::ProtocolViolation(_))
        ));

        // Tampered ciphertext rejected
        let mut bad_f1 = f1.clone();
        *bad_f1.last_mut().unwrap() ^= 0x01;
        assert!(matches!(
            server.open_frame(&bad_f1),
            Err(CoreError::Crypto(_))
        ));

        // Valid seq 1 still succeeds since failed open did not increment rx_seq
        assert_eq!(
            server.open_frame(&f1).unwrap(),
            (FRAME_KIND_FILE_CHUNK, b"second".to_vec())
        );

        // v2 video frame kinds (0x03 screen, 0x04 camera) accepted
        let f2 = client.seal_frame(FRAME_KIND_SCREEN_FRAME, b"screen").unwrap();
        assert_eq!(
            server.open_frame(&f2).unwrap(),
            (FRAME_KIND_SCREEN_FRAME, b"screen".to_vec())
        );
        let f3 = client.seal_frame(FRAME_KIND_CAMERA_FRAME, b"camera").unwrap();
        assert_eq!(
            server.open_frame(&f3).unwrap(),
            (FRAME_KIND_CAMERA_FRAME, b"camera".to_vec())
        );

        // Unknown frame_kind rejected
        let bad_kind = client.seal_frame(0x99, b"bad").unwrap();
        assert!(matches!(
            server.open_frame(&bad_kind),
            Err(CoreError::ProtocolViolation(_))
        ));
    }
}
