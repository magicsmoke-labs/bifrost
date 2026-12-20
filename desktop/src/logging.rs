use anyhow::{Context, Result};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB

/// Returns the default platform-specific log file path:
/// - Windows: `%LOCALAPPDATA%\bifrost\bifrost.log`
/// - Linux: `$XDG_STATE_HOME/bifrost/bifrost.log` or `~/.local/state/bifrost/bifrost.log`
pub fn default_log_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            if !local_app_data.is_empty() {
                return PathBuf::from(local_app_data)
                    .join("bifrost")
                    .join("bifrost.log");
            }
        }
        PathBuf::from("bifrost.log")
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg_state) = std::env::var_os("XDG_STATE_HOME") {
            if !xdg_state.is_empty() {
                return PathBuf::from(xdg_state)
                    .join("bifrost")
                    .join("bifrost.log");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("bifrost")
                    .join("bifrost.log");
            }
        }
        PathBuf::from("bifrost.log")
    }
}

/// Computes the rotated sibling path (`bifrost.log` -> `bifrost.log.1`).
pub fn rotated_log_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".1");
    PathBuf::from(os)
}

struct RotatingState {
    path: PathBuf,
    max_bytes: u64,
    current_bytes: u64,
    file: File,
}

impl RotatingState {
    fn open(path: PathBuf, max_bytes: u64) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create log directory {}", parent.display())
                })?;
            }
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("Failed to open log file {}", path.display()))?;
        let current_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            path,
            max_bytes: max_bytes.max(1024),
            current_bytes,
            file,
        })
    }

    fn rotate_if_needed(&mut self, incoming_len: u64) -> io::Result<()> {
        if self.current_bytes.saturating_add(incoming_len) <= self.max_bytes {
            return Ok(());
        }
        let _ = self.file.flush();
        let backup = rotated_log_path(&self.path);
        // Replace existing .1 backup cleanly (Windows rename fails if target exists).
        let _ = fs::remove_file(&backup);
        // Close handle by reopening a fresh file after moving? On Windows, an open file
        // cannot always be renamed cleanly while held open, so we copy+truncate if rename fails.
        if fs::rename(&self.path, &backup).is_ok() {
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.current_bytes = 0;
        } else {
            let _ = fs::copy(&self.path, &backup);
            self.file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.current_bytes = 0;
        }
        Ok(())
    }

    fn write_all_logged(&mut self, buf: &[u8]) -> io::Result<()> {
        self.rotate_if_needed(buf.len() as u64)?;
        self.file.write_all(buf)?;
        self.current_bytes = self.current_bytes.saturating_add(buf.len() as u64);
        Ok(())
    }
}

/// Thread-safe rotating file writer compatible with `tracing_subscriber::fmt().with_writer(...)`.
#[derive(Clone)]
pub struct RotatingFileWriter {
    inner: Arc<Mutex<RotatingState>>,
    also_stderr: bool,
}

impl RotatingFileWriter {
    pub fn new(path: PathBuf, max_bytes: u64, also_stderr: bool) -> Result<Self> {
        let state = RotatingState::open(path, max_bytes)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(state)),
            also_stderr,
        })
    }
}

pub struct RotatingFileGuard {
    inner: Arc<Mutex<RotatingState>>,
    also_stderr: bool,
}

impl Write for RotatingFileGuard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Ok(mut guard) = self.inner.lock() {
            let _ = guard.write_all_logged(buf);
        }
        if self.also_stderr {
            let _ = io::stderr().write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut guard) = self.inner.lock() {
            let _ = guard.file.flush();
        }
        if self.also_stderr {
            let _ = io::stderr().flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for RotatingFileWriter {
    type Writer = RotatingFileGuard;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingFileGuard {
            inner: Arc::clone(&self.inner),
            also_stderr: self.also_stderr,
        }
    }
}

/// Initializes `tracing_subscriber` with the rotating file writer.
/// Falls back to stderr only if the log file cannot be opened.
pub fn init_logging(log_file_override: Option<&Path>, also_stderr: bool) -> PathBuf {
    let path = log_file_override
        .map(PathBuf::from)
        .unwrap_or_else(default_log_path);

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("bifrost_desktop=info,bifrost_core=info"));

    match RotatingFileWriter::new(path.clone(), DEFAULT_MAX_LOG_BYTES, also_stderr) {
        Ok(writer) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_ansi(false)
                .with_target(true)
                .with_writer(writer)
                .try_init();
        }
        Err(_) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(env_filter)
                .with_target(true)
                .try_init();
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rotates_file_when_exceeding_max_bytes() {
        let dir = tempdir().expect("tempdir");
        let log_path = dir.path().join("bifrost.log");
        let writer = RotatingFileWriter::new(log_path.clone(), 1024, false)
            .expect("create rotating writer");

        let chunk = vec![b'A'; 600];
        {
            let mut g = writer.make_writer();
            g.write_all(&chunk).unwrap();
            g.flush().unwrap();
        }
        assert!(log_path.exists());
        assert!(!rotated_log_path(&log_path).exists());

        {
            let mut g = writer.make_writer();
            g.write_all(&chunk).unwrap();
            g.flush().unwrap();
        }
        let backup = rotated_log_path(&log_path);
        assert!(backup.exists(), "expected rotated .log.1 file");
        assert_eq!(fs::metadata(&backup).unwrap().len(), 600);
        assert_eq!(fs::metadata(&log_path).unwrap().len(), 600);
    }

    #[test]
    fn default_log_path_ends_with_bifrost_log() {
        let p = default_log_path();
        assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("bifrost.log"));
    }
}
