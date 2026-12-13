use crate::error::CoreError;
use crate::protocol::{FileChunkFrame, PacketPayload};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub transfer_id: String,
    pub file_name: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedFile {
    pub transfer_id: String,
    pub origin_id: String,
    pub final_path: PathBuf,
    pub file_name: String,
    pub total_bytes: u64,
    pub sha256_hex: String,
}

pub fn sanitize_filename(_raw: &str, _fallback_id: &str) -> String {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub async fn prepare_file_offer(
    _path: &Path,
    _chunk_size: u32,
) -> Result<(Uuid, PacketPayload), CoreError> {
    todo!("Implemented in Phase 1 by Subagent A")
}

pub struct IncomingTransferManager;

impl IncomingTransferManager {
    pub fn new(_download_dir: PathBuf, _max_file_bytes: u64) -> Self {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn handle_offer(
        &mut self,
        _origin_id: &str,
        _offer: &PacketPayload,
    ) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn handle_chunk(
        &mut self,
        _chunk: FileChunkFrame,
    ) -> Result<TransferProgress, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn handle_complete(&mut self, _transfer_id: &str) -> Result<CompletedFile, CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }

    pub async fn handle_cancel(&mut self, _transfer_id: &str) -> Result<(), CoreError> {
        todo!("Implemented in Phase 1 by Subagent A")
    }
}
