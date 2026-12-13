use crate::error::CoreError;
use crate::protocol::PacketPayload;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMime {
    PlainText,
    ImagePng,
}

impl ClipboardMime {
    pub fn as_str(&self) -> &'static str {
        match self {
            ClipboardMime::PlainText => "text/plain",
            ClipboardMime::ImagePng => "image/png",
        }
    }

    pub fn from_mime(s: &str) -> Option<Self> {
        match s {
            "text/plain" => Some(ClipboardMime::PlainText),
            "image/png" => Some(ClipboardMime::ImagePng),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardPayload {
    pub mime: ClipboardMime,
    pub bytes: Vec<u8>,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardStateEntry {
    pub sha256: String,
    pub lamport_ts: u64,
    pub origin_id: String,
}

pub fn compute_rgba_pixel_hash(_width: u32, _height: u32, _rgba8: &[u8]) -> String {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub struct ClipboardTracker;

impl ClipboardTracker {
    pub fn new(_local_device_id: impl Into<String>) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn current_lamport(&self) -> u64 {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn current_state(&self) -> Option<&ClipboardStateEntry> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn tick_lamport(&mut self) -> u64 {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn observe_remote_lamport(&mut self, _remote_ts: u64) -> u64 {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn register_os_pixel_alias(&mut self, _alias_sha256_hex: String) {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn on_local_change(
        &mut self,
        _mime: ClipboardMime,
        _bytes: Vec<u8>,
    ) -> Option<(u64, PacketPayload)> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn on_local_change_with_alias(
        &mut self,
        _mime: ClipboardMime,
        _bytes: Vec<u8>,
        _pixel_alias_hash: Option<&str>,
    ) -> Option<(u64, PacketPayload)> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn on_remote_update(
        &mut self,
        _origin_id: &str,
        _remote_lamport_ts: u64,
        _payload: &PacketPayload,
    ) -> Result<Option<ClipboardPayload>, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}
