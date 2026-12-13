#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Cryptographic error: {0}")]
    Crypto(String),
    #[error("Authentication failed: {0}")]
    AuthFailed(String),
    #[error("Protocol violation: {0}")]
    ProtocolViolation(String),
    #[error("Payload too large: {size} bytes (max {max})")]
    PayloadTooLarge { size: usize, max: usize },
    #[error("Hash mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("Transfer not found: {0}")]
    TransferNotFound(String),
    #[error("Channel closed")]
    ChannelClosed,
    #[error("Invalid configuration: {0}")]
    InvalidConfig(String),
}
