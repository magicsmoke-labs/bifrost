use crate::clipboard::{ClipboardMime, ClipboardPayload};
use crate::error::CoreError;
use crate::protocol::PlatformKind;
use crate::transfer::CompletedFile;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub struct MeshNodeConfig {
    pub device_id: String,
    pub device_name: String,
    pub platform: PlatformKind,
    pub app_version: String,
    pub pairing_key: String,
    pub listen_addr: Option<SocketAddr>,
    pub peer_urls: Vec<String>,
    pub download_dir: PathBuf,
    pub heartbeat_interval: Duration,
    pub clipboard_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub device_id: String,
    pub device_name: String,
    pub platform: PlatformKind,
    pub app_version: String,
    pub battery_percent: Option<u8>,
    pub is_charging: Option<bool>,
    pub screen_on: bool,
    pub clipboard_mode: String,
    pub sync_paused: bool,
}

#[derive(Debug, Clone)]
pub enum MeshEvent {
    PeerConnected {
        device_id: String,
        presence: Option<PeerInfo>,
    },
    PeerPresenceUpdated(PeerInfo),
    PeerDisconnected {
        device_id: String,
        reason: String,
    },
    ClipboardReceived(ClipboardPayload),
    FileProgress {
        transfer_id: String,
        file_name: String,
        received_bytes: u64,
        total_bytes: u64,
    },
    FileReceived(CompletedFile),
    FileAckReceived {
        transfer_id: String,
        from_device_id: String,
        verified: bool,
        error: Option<String>,
    },
    NotificationPosted {
        from_device_id: String,
        notif_key: String,
        app_package: String,
        app_name: String,
        title: String,
        body: String,
        dismissible: bool,
    },
    NotificationDismissed {
        notif_key: String,
    },
}

pub struct MeshNode;

impl MeshNode {
    pub async fn start(
        _config: MeshNodeConfig,
    ) -> Result<(MeshNodeHandle, broadcast::Receiver<MeshEvent>), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}

#[derive(Clone)]
pub struct MeshNodeHandle;

impl MeshNodeHandle {
    pub fn local_listen_addr(&self) -> Option<SocketAddr> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn device_id(&self) -> &str {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub fn current_lamport(&self) -> u64 {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn connected_peers(&self) -> Vec<PeerInfo> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn set_sync_paused(&self, _paused: bool) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn is_sync_paused(&self) -> bool {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn update_local_battery(
        &self,
        _battery_percent: Option<u8>,
        _is_charging: Option<bool>,
        _screen_on: bool,
    ) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn publish_local_clipboard(
        &self,
        _mime: ClipboardMime,
        _bytes: Vec<u8>,
    ) -> Result<bool, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn publish_local_clipboard_with_alias(
        &self,
        _mime: ClipboardMime,
        _bytes: Vec<u8>,
        _pixel_alias_hash: Option<String>,
    ) -> Result<bool, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn register_clipboard_alias_hash(&self, _alias_sha256_hex: String) {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn send_file(
        &self,
        _file_path: PathBuf,
        _target_device_id: Option<String>,
    ) -> Result<String, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn send_file_with_name(
        &self,
        _file_path: PathBuf,
        _override_file_name: Option<String>,
        _target_device_id: Option<String>,
    ) -> Result<String, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn post_notification(
        &self,
        _notif_key: String,
        _app_package: String,
        _app_name: String,
        _title: String,
        _body: String,
        _ongoing: bool,
        _dismissible: bool,
    ) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn dismiss_notification(&self, _notif_key: String) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn shutdown(&self) {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}
