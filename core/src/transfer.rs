use crate::crypto::sha256_bytes;
use crate::error::CoreError;
use crate::protocol::{FileChunkFrame, PacketPayload, MAX_CHUNK_SIZE};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufWriter};
use uuid::Uuid;

const HASH_READ_BUFFER: usize = 262_144;
const WRITE_BUFFER_CAPACITY: usize = 1024 * 1024;
const MAX_FILENAME_CHARS: usize = 200;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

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

fn sanitize_fallback_id(fallback_id: &str) -> String {
    let cleaned: String = fallback_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&upper.as_str())
}

pub fn sanitize_filename(raw: &str, fallback_id: &str) -> String {
    let fallback = format!("file_{}", sanitize_fallback_id(fallback_id));

    // Strip NUL and control characters first.
    let no_ctrl: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '\0')
        .collect();

    // Take only the last non-empty path component across both '/' and '\'.
    let mut segment = no_ctrl
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .next_back()
        .unwrap_or("");

    // Strip leading Windows drive prefix like "C:" if present.
    let bytes = segment.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        segment = &segment[2..];
    }

    // Replace filesystem-forbidden characters with '_'.
    let mut cleaned: String = segment
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();

    // Neutralize any remaining ".." sequences.
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", "_");
    }

    // Trim leading/trailing whitespace and dots.
    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let truncated: String = trimmed.chars().take(MAX_FILENAME_CHARS).collect();
    let final_name = truncated.trim_matches(|c: char| c.is_whitespace() || c == '.');

    if final_name.is_empty()
        || final_name.chars().all(|c| c == '_')
        || is_windows_reserved(final_name)
    {
        return fallback;
    }

    final_name.to_string()
}

fn guess_mime_type(path: &Path) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("txt") => "text/plain",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp4") => "video/mp4",
        Some("mp3") => "audio/mpeg",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub async fn prepare_file_offer(
    path: &Path,
    chunk_size: u32,
) -> Result<(Uuid, PacketPayload), CoreError> {
    if chunk_size == 0 || chunk_size > MAX_CHUNK_SIZE {
        return Err(CoreError::InvalidConfig(format!(
            "invalid chunk_size {chunk_size} (must be 1..={MAX_CHUNK_SIZE})"
        )));
    }

    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut buf = vec![0u8; HASH_READ_BUFFER];

    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total_bytes = total_bytes
            .checked_add(n as u64)
            .ok_or_else(|| CoreError::ProtocolViolation("file size overflow".into()))?;
    }

    let total_chunks_u64 = if total_bytes == 0 {
        0
    } else {
        total_bytes.div_ceil(chunk_size as u64)
    };
    let total_chunks = u32::try_from(total_chunks_u64).map_err(|_| CoreError::PayloadTooLarge {
        size: usize::MAX,
        max: u32::MAX as usize,
    })?;

    let transfer_id = Uuid::new_v4();
    let tid_str = transfer_id.to_string();
    let raw_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let file_name = sanitize_filename(raw_name, &tid_str);
    let file_sha256 = hex::encode(hasher.finalize());

    let offer = PacketPayload::FileOffer {
        transfer_id: tid_str,
        file_name,
        mime_type: guess_mime_type(path),
        total_bytes,
        chunk_size,
        total_chunks,
        file_sha256,
    };

    Ok((transfer_id, offer))
}

struct ActiveIncomingTransfer {
    origin_id: String,
    sanitized_name: String,
    part_path: PathBuf,
    file: BufWriter<tokio::fs::File>,
    total_bytes: u64,
    chunk_size: u32,
    total_chunks: u32,
    expected_sha256: String,
    next_chunk_index: u32,
    received_bytes: u64,
    hasher: Sha256,
}

pub struct IncomingTransferManager {
    download_dir: PathBuf,
    max_file_bytes: u64,
    active: HashMap<Uuid, ActiveIncomingTransfer>,
}

impl IncomingTransferManager {
    pub fn new(download_dir: PathBuf, max_file_bytes: u64) -> Self {
        Self {
            download_dir,
            max_file_bytes,
            active: HashMap::new(),
        }
    }

    async fn abort_transfer(&mut self, transfer_id: Uuid) {
        if let Some(state) = self.active.remove(&transfer_id) {
            drop(state.file);
            let _ = tokio::fs::remove_file(&state.part_path).await;
        }
    }

    pub async fn handle_offer(
        &mut self,
        origin_id: &str,
        offer: &PacketPayload,
    ) -> Result<(), CoreError> {
        let (transfer_id, file_name, total_bytes, chunk_size, total_chunks, file_sha256) =
            match offer {
                PacketPayload::FileOffer {
                    transfer_id,
                    file_name,
                    total_bytes,
                    chunk_size,
                    total_chunks,
                    file_sha256,
                    ..
                } => (
                    transfer_id,
                    file_name,
                    *total_bytes,
                    *chunk_size,
                    *total_chunks,
                    file_sha256,
                ),
                _ => {
                    return Err(CoreError::ProtocolViolation(
                        "expected FileOffer payload".into(),
                    ));
                }
            };

        let uuid = Uuid::parse_str(transfer_id)
            .map_err(|e| CoreError::ProtocolViolation(format!("invalid transfer_id UUID: {e}")))?;

        if self.active.contains_key(&uuid) {
            return Err(CoreError::ProtocolViolation(format!(
                "duplicate active transfer_id: {transfer_id}"
            )));
        }

        if total_bytes > self.max_file_bytes {
            return Err(CoreError::PayloadTooLarge {
                size: usize::try_from(total_bytes).unwrap_or(usize::MAX),
                max: usize::try_from(self.max_file_bytes).unwrap_or(usize::MAX),
            });
        }

        if chunk_size == 0 || chunk_size > MAX_CHUNK_SIZE {
            return Err(CoreError::ProtocolViolation(format!(
                "invalid chunk_size: {chunk_size}"
            )));
        }

        let expected_chunks = if total_bytes == 0 {
            0
        } else {
            total_bytes.div_ceil(chunk_size as u64)
        };
        if total_chunks as u64 != expected_chunks {
            return Err(CoreError::ProtocolViolation(format!(
                "total_chunks mismatch: declared {total_chunks}, expected {expected_chunks}"
            )));
        }

        if file_sha256.len() != 64
            || !file_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(CoreError::ProtocolViolation(
                "invalid file_sha256 hex format".into(),
            ));
        }

        tokio::fs::create_dir_all(&self.download_dir).await?;
        let sanitized_name = sanitize_filename(file_name, transfer_id);
        let part_path = self
            .download_dir
            .join(format!("{sanitized_name}.{transfer_id}.bifrost.part"));
        let file = BufWriter::with_capacity(
            WRITE_BUFFER_CAPACITY,
            tokio::fs::File::create(&part_path).await?,
        );

        self.active.insert(
            uuid,
            ActiveIncomingTransfer {
                origin_id: origin_id.to_string(),
                sanitized_name,
                part_path,
                file,
                total_bytes,
                chunk_size,
                total_chunks,
                expected_sha256: file_sha256.clone(),
                next_chunk_index: 0,
                received_bytes: 0,
                hasher: Sha256::new(),
            },
        );

        Ok(())
    }

    pub async fn handle_chunk(
        &mut self,
        chunk: FileChunkFrame,
    ) -> Result<TransferProgress, CoreError> {
        let tid = chunk.transfer_id;
        let state = self
            .active
            .get_mut(&tid)
            .ok_or_else(|| CoreError::TransferNotFound(tid.to_string()))?;

        if chunk.chunk_index != state.next_chunk_index || chunk.chunk_index >= state.total_chunks {
            let expected = state.next_chunk_index;
            self.abort_transfer(tid).await;
            return Err(CoreError::ProtocolViolation(format!(
                "unexpected chunk_index {}: expected {}",
                chunk.chunk_index, expected
            )));
        }

        if chunk.data.len() > state.chunk_size as usize {
            let max = state.chunk_size as usize;
            self.abort_transfer(tid).await;
            return Err(CoreError::PayloadTooLarge {
                size: chunk.data.len(),
                max,
            });
        }

        let new_received = match state.received_bytes.checked_add(chunk.data.len() as u64) {
            Some(v) if v <= state.total_bytes => v,
            _ => {
                let total = state.total_bytes;
                self.abort_transfer(tid).await;
                return Err(CoreError::PayloadTooLarge {
                    size: chunk.data.len(),
                    max: usize::try_from(total).unwrap_or(usize::MAX),
                });
            }
        };

        let actual_chunk_sha = sha256_bytes(&chunk.data);
        if actual_chunk_sha != chunk.chunk_sha256 {
            self.abort_transfer(tid).await;
            return Err(CoreError::HashMismatch {
                expected: hex::encode(chunk.chunk_sha256),
                actual: hex::encode(actual_chunk_sha),
            });
        }

        if let Err(err) = state.file.write_all(&chunk.data).await {
            self.abort_transfer(tid).await;
            return Err(CoreError::Io(err));
        }

        state.hasher.update(&chunk.data);
        state.received_bytes = new_received;
        state.next_chunk_index += 1;

        Ok(TransferProgress {
            transfer_id: tid.to_string(),
            file_name: state.sanitized_name.clone(),
            received_bytes: state.received_bytes,
            total_bytes: state.total_bytes,
        })
    }

    async fn resolve_collision_free_path(&self, sanitized_name: &str) -> Result<PathBuf, CoreError> {
        let initial = self.download_dir.join(sanitized_name);
        if !tokio::fs::try_exists(&initial).await? {
            return Ok(initial);
        }

        let path = Path::new(sanitized_name);
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(sanitized_name);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();

        for idx in 1u32..=100_000 {
            let candidate = self.download_dir.join(format!("{stem} ({idx}){ext}"));
            if !tokio::fs::try_exists(&candidate).await? {
                return Ok(candidate);
            }
        }

        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "unable to find collision-free destination path",
        )))
    }

    pub async fn handle_complete(&mut self, transfer_id: &str) -> Result<CompletedFile, CoreError> {
        let uuid = Uuid::parse_str(transfer_id)
            .map_err(|_| CoreError::TransferNotFound(transfer_id.to_string()))?;
        let mut state = self
            .active
            .remove(&uuid)
            .ok_or_else(|| CoreError::TransferNotFound(transfer_id.to_string()))?;

        let flush_res = async {
            state.file.flush().await?;
            state.file.get_ref().sync_all().await
        }
        .await;
        drop(state.file);

        if let Err(err) = flush_res {
            let _ = tokio::fs::remove_file(&state.part_path).await;
            return Err(CoreError::Io(err));
        }

        if state.next_chunk_index != state.total_chunks || state.received_bytes != state.total_bytes
        {
            let _ = tokio::fs::remove_file(&state.part_path).await;
            return Err(CoreError::ProtocolViolation(format!(
                "incomplete file transfer: received {}/{} chunks, {}/{} bytes",
                state.next_chunk_index, state.total_chunks, state.received_bytes, state.total_bytes
            )));
        }

        let actual_sha256 = hex::encode(state.hasher.finalize());
        if actual_sha256 != state.expected_sha256 {
            let _ = tokio::fs::remove_file(&state.part_path).await;
            return Err(CoreError::HashMismatch {
                expected: state.expected_sha256,
                actual: actual_sha256,
            });
        }

        let final_path = match self.resolve_collision_free_path(&state.sanitized_name).await {
            Ok(p) => p,
            Err(err) => {
                let _ = tokio::fs::remove_file(&state.part_path).await;
                return Err(err);
            }
        };

        if let Err(err) = tokio::fs::rename(&state.part_path, &final_path).await {
            let _ = tokio::fs::remove_file(&state.part_path).await;
            return Err(CoreError::Io(err));
        }

        let file_name = final_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&state.sanitized_name)
            .to_string();

        Ok(CompletedFile {
            transfer_id: transfer_id.to_string(),
            origin_id: state.origin_id,
            final_path,
            file_name,
            total_bytes: state.total_bytes,
            sha256_hex: actual_sha256,
        })
    }

    pub async fn handle_cancel(&mut self, transfer_id: &str) -> Result<(), CoreError> {
        if let Ok(uuid) = Uuid::parse_str(transfer_id) {
            self.abort_transfer(uuid).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::DEFAULT_CHUNK_SIZE;
    use bytes::Bytes;

    #[test]
    fn sanitize_filename_defeats_traversal_and_reserved_names() {
        assert_eq!(sanitize_filename("../../etc/passwd", "id1"), "passwd");
        assert_eq!(
            sanitize_filename(r"C:\Windows\System32\evil.exe", "id1"),
            "evil.exe"
        );
        assert_eq!(sanitize_filename("C:report.pdf", "id1"), "report.pdf");
        assert_eq!(sanitize_filename("..", "id1"), "file_id1");
        assert_eq!(sanitize_filename("CON", "id1"), "file_id1");
        assert_eq!(sanitize_filename("nul.txt", "id1"), "file_id1");
        assert_eq!(sanitize_filename("com1.log", "id1"), "file_id1");
        assert_eq!(sanitize_filename("hello\0world\n.txt", "id1"), "helloworld.txt");
        assert_eq!(sanitize_filename("my:file*name?.png", "id1"), "my_file_name_.png");
        assert_eq!(sanitize_filename("   ...  ", "id1"), "file_id1");
        assert_eq!(sanitize_filename("archive.tar.gz", "id1"), "archive.tar.gz");
    }

    #[tokio::test]
    async fn streaming_transfer_roundtrip_and_collision_rename() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();

        let src_path = src_dir.path().join("sample.bin");
        let payload: Vec<u8> = (0..(DEFAULT_CHUNK_SIZE as usize * 2 + 123))
            .map(|i| (i % 251) as u8)
            .collect();
        tokio::fs::write(&src_path, &payload).await.unwrap();

        let mut mgr = IncomingTransferManager::new(dst_dir.path().to_path_buf(), 10 * 1024 * 1024);

        for run in 0..2 {
            let (tid, offer) = prepare_file_offer(&src_path, DEFAULT_CHUNK_SIZE).await.unwrap();
            mgr.handle_offer("dev-sender", &offer).await.unwrap();

            for (idx, slice) in payload.chunks(DEFAULT_CHUNK_SIZE as usize).enumerate() {
                let frame = FileChunkFrame {
                    transfer_id: tid,
                    chunk_index: idx as u32,
                    chunk_sha256: sha256_bytes(slice),
                    data: Bytes::copy_from_slice(slice),
                };
                let prog = mgr.handle_chunk(frame).await.unwrap();
                assert_eq!(prog.total_bytes, payload.len() as u64);
            }

            let completed = mgr.handle_complete(&tid.to_string()).await.unwrap();
            assert_eq!(completed.origin_id, "dev-sender");
            assert_eq!(completed.total_bytes, payload.len() as u64);
            assert_eq!(tokio::fs::read(&completed.final_path).await.unwrap(), payload);

            if run == 0 {
                assert_eq!(completed.file_name, "sample.bin");
            } else {
                assert_eq!(completed.file_name, "sample (1).bin");
            }
        }
    }

    #[tokio::test]
    async fn zero_byte_file_transfer_succeeds() {
        let src_dir = tempfile::tempdir().unwrap();
        let dst_dir = tempfile::tempdir().unwrap();
        let empty_path = src_dir.path().join("empty.txt");
        tokio::fs::write(&empty_path, b"").await.unwrap();

        let (tid, offer) = prepare_file_offer(&empty_path, DEFAULT_CHUNK_SIZE).await.unwrap();
        assert!(matches!(
            offer,
            PacketPayload::FileOffer {
                total_bytes: 0,
                total_chunks: 0,
                ..
            }
        ));

        let mut mgr = IncomingTransferManager::new(dst_dir.path().to_path_buf(), 1024 * 1024);
        mgr.handle_offer("dev-a", &offer).await.unwrap();
        let done = mgr.handle_complete(&tid.to_string()).await.unwrap();
        assert_eq!(done.total_bytes, 0);
        assert_eq!(tokio::fs::read(&done.final_path).await.unwrap().len(), 0);
    }

    #[tokio::test]
    async fn cancel_and_corrupt_chunk_clean_up_part_files() {
        let dst_dir = tempfile::tempdir().unwrap();
        let mut mgr = IncomingTransferManager::new(dst_dir.path().to_path_buf(), 1024 * 1024);

        let tid1 = Uuid::new_v4();
        let offer1 = PacketPayload::FileOffer {
            transfer_id: tid1.to_string(),
            file_name: "cancel_me.bin".into(),
            mime_type: "application/octet-stream".into(),
            total_bytes: 10,
            chunk_size: DEFAULT_CHUNK_SIZE,
            total_chunks: 1,
            file_sha256: hex::encode(sha256_bytes(b"0123456789")),
        };
        mgr.handle_offer("dev-a", &offer1).await.unwrap();
        mgr.handle_cancel(&tid1.to_string()).await.unwrap();
        let part1 = dst_dir
            .path()
            .join(format!("cancel_me.bin.{tid1}.bifrost.part"));
        assert!(!tokio::fs::try_exists(&part1).await.unwrap());

        let tid2 = Uuid::new_v4();
        let offer2 = PacketPayload::FileOffer {
            transfer_id: tid2.to_string(),
            file_name: "corrupt.bin".into(),
            mime_type: "application/octet-stream".into(),
            total_bytes: 10,
            chunk_size: DEFAULT_CHUNK_SIZE,
            total_chunks: 1,
            file_sha256: hex::encode(sha256_bytes(b"0123456789")),
        };
        mgr.handle_offer("dev-a", &offer2).await.unwrap();
        let bad_chunk = FileChunkFrame {
            transfer_id: tid2,
            chunk_index: 0,
            chunk_sha256: [0xFF; 32],
            data: Bytes::from_static(b"0123456789"),
        };
        assert!(matches!(
            mgr.handle_chunk(bad_chunk).await,
            Err(CoreError::HashMismatch { .. })
        ));
        let part2 = dst_dir
            .path()
            .join(format!("corrupt.bin.{tid2}.bifrost.part"));
        assert!(!tokio::fs::try_exists(&part2).await.unwrap());
    }
}
