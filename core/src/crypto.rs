use crate::error::CoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionKeys {
    pub c2s_key: [u8; 32],
    pub s2c_key: [u8; 32],
    pub auth_key: [u8; 32],
}

pub fn derive_psk(_pairing_key: &str) -> [u8; 32] {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn sha256_bytes(_data: &[u8]) -> [u8; 32] {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn sha256_hex(_data: &[u8]) -> String {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn derive_session_keys(
    _ecdh_shared: &[u8; 32],
    _psk: &[u8; 32],
    _client_nonce: &[u8; 32],
    _server_nonce: &[u8; 32],
) -> SessionKeys {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn compute_transcript_hash(
    _client_id: &str,
    _server_id: &str,
    _client_pub: &[u8; 32],
    _server_pub: &[u8; 32],
    _client_nonce: &[u8; 32],
    _server_nonce: &[u8; 32],
) -> [u8; 32] {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn compute_auth_tag(_auth_key: &[u8; 32], _label: &str, _transcript: &[u8; 32]) -> [u8; 32] {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub fn verify_auth_tag(
    _auth_key: &[u8; 32],
    _label: &str,
    _transcript: &[u8; 32],
    _expected_tag: &[u8; 32],
) -> bool {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub struct FrameCipher;

impl FrameCipher {
    pub fn new_client(_keys: &SessionKeys) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn new_server(_keys: &SessionKeys) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn seal_frame(&mut self, _frame_kind: u8, _body: &[u8]) -> Result<Vec<u8>, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn open_frame(&mut self, _wire_bytes: &[u8]) -> Result<(u8, Vec<u8>), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}
