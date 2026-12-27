use anyhow::{bail, Context, Result};
use bifrost_core::protocol::DEFAULT_PORT;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const APP_NAME: &str = "Bifrost";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesktopConfig {
    #[serde(default = "default_device_id")]
    pub device_id: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
    pub pairing_key: String,
    #[serde(default = "default_listen_addr")]
    pub listen_addr: Option<String>,
    #[serde(default)]
    pub peer_urls: Vec<String>,
    #[serde(default = "default_download_dir")]
    pub download_dir: PathBuf,
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_secs: u64,
    #[serde(default = "default_max_clipboard_mb")]
    pub max_clipboard_mb: u32,
    #[serde(default = "default_true")]
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub enable_notifications: bool,
    #[serde(default = "default_true")]
    pub enable_tray: bool,
    #[serde(default)]
    pub wifi_direct_enabled: bool,
}

impl Default for DesktopConfig {
    fn default() -> Self {
        Self {
            device_id: default_device_id(),
            device_name: default_device_name(),
            pairing_key: generate_pairing_key(),
            listen_addr: default_listen_addr(),
            peer_urls: Vec::new(),
            download_dir: default_download_dir(),
            heartbeat_secs: default_heartbeat_secs(),
            max_clipboard_mb: default_max_clipboard_mb(),
            autostart: true,
            enable_notifications: true,
            enable_tray: true,
            wifi_direct_enabled: false,
        }
    }
}

impl DesktopConfig {
    pub fn parsed_listen_addr(&self) -> Result<Option<SocketAddr>> {
        match &self.listen_addr {
            None => Ok(None),
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Ok(None);
                }
                let addr = trimmed
                    .parse::<SocketAddr>()
                    .with_context(|| format!("Invalid listen_addr '{trimmed}' in bifrost.toml"))?;
                Ok(Some(addr))
            }
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.device_id.trim().is_empty() {
            bail!("device_id must not be empty in bifrost.toml");
        }
        if self.device_name.trim().is_empty() {
            bail!("device_name must not be empty in bifrost.toml");
        }
        if self.pairing_key.trim().is_empty() {
            bail!("pairing_key must not be empty in bifrost.toml");
        }
        if self.heartbeat_secs < 5 {
            bail!("heartbeat_secs must be at least 5 seconds");
        }
        if self.max_clipboard_mb == 0 || self.max_clipboard_mb > 32 {
            bail!("max_clipboard_mb must be between 1 and 32 MiB");
        }
        let _ = self.parsed_listen_addr()?;
        for url in &self.peer_urls {
            let trimmed = url.trim();
            if !(trimmed.starts_with("ws://") || trimmed.starts_with("wss://")) {
                bail!("Invalid peer_url '{trimmed}': must start with ws:// or wss://");
            }
        }
        Ok(())
    }

    pub fn max_clipboard_bytes(&self) -> usize {
        (self.max_clipboard_mb.clamp(1, 32) as usize) * 1024 * 1024
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create config directory {}", parent.display())
                })?;
            }
        }
        let rendered = render_default_config_toml(self);
        std::fs::write(path, rendered)
            .with_context(|| format!("Failed to write configuration file to {}", path.display()))?;
        Ok(())
    }
}

fn default_device_id() -> String {
    format!("desktop-{}", Uuid::new_v4().simple())
}

fn default_device_name() -> String {
    if let Ok(name) = std::env::var("COMPUTERNAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(name) = std::env::var("HOSTNAME") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(contents) = std::fs::read_to_string("/etc/hostname") {
        let trimmed = contents.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "Bifrost-Desktop".to_string()
}

fn default_listen_addr() -> Option<String> {
    Some(format!("0.0.0.0:{DEFAULT_PORT}"))
}

fn default_heartbeat_secs() -> u64 {
    60
}

fn default_max_clipboard_mb() -> u32 {
    16
}

fn default_true() -> bool {
    true
}

pub fn default_config_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Bifrost").join("bifrost.toml");
        }
        PathBuf::from("bifrost.toml")
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("bifrost").join("bifrost.toml");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("bifrost")
                .join("bifrost.toml");
        }
        PathBuf::from("bifrost.toml")
    }
}

pub fn default_download_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(profile).join("Downloads").join("Bifrost");
        }
        PathBuf::from("Downloads").join("Bifrost")
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Downloads").join("Bifrost");
        }
        PathBuf::from("Downloads").join("Bifrost")
    }
}

/// Generates a 32-byte CSPRNG pre-shared pairing key encoded as 64 lowercase hex characters.
pub fn generate_pairing_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

fn toml_quote(value: &str) -> String {
    toml::Value::String(value.to_string()).to_string()
}

/// Renders a well-commented default `bifrost.toml` configuration file.
pub fn render_default_config_toml(cfg: &DesktopConfig) -> String {
    let listen_line = match &cfg.listen_addr {
        Some(addr) => format!("listen_addr = {}", toml_quote(addr)),
        None => "# listen_addr = \"0.0.0.0:9477\"".to_string(),
    };
    let download_str = cfg.download_dir.to_string_lossy();
    let peer_lines = if cfg.peer_urls.is_empty() {
        "peer_urls = [\n    # \"ws://192.168.1.50:9477/v1/bifrost\",\n    # \"ws://100.64.0.2:9477/v1/bifrost\",\n]".to_string()
    } else {
        let items = cfg
            .peer_urls
            .iter()
            .map(|u| format!("    {},", toml_quote(u)))
            .collect::<Vec<_>>()
            .join("\n");
        format!("peer_urls = [\n{items}\n]")
    };

    format!(
        r#"# Bifrost Desktop Configuration (bifrost.toml)
# All devices in your mesh must share the exact same `pairing_key`.

# Unique stable identifier for this device
device_id = {device_id}

# Friendly name shown in system trays and Android companion app
device_name = {device_name}

# 64-char hex Pre-Shared Key (generate a new one with: bifrost-desktop --generate-key)
pairing_key = {pairing_key}

# Hub/Relay WebSocket listen address (set to "" or remove to run as client-only)
{listen_line}

# Explicit LAN and/or Tailscale/VPN peer WebSocket URLs (zero mDNS broadcast spam)
{peer_lines}

# Directory where incoming files are saved atomically
download_dir = {download_dir}

# Keepalive heartbeat interval in seconds (minimum 5, default 60)
heartbeat_secs = {heartbeat_secs}

# Maximum clipboard sync payload size in MiB (1..=32, default 16)
max_clipboard_mb = {max_clipboard_mb}

# Start Bifrost automatically on user logon
autostart = {autostart}

# Enable native desktop notifications (Windows Toast / Linux D-Bus)
enable_notifications = {enable_notifications}

# Enable native system tray icon and menu
enable_tray = {enable_tray}

# Enable Wi-Fi Direct autonomous peer-to-peer hotspot for router-free max-speed transfers
wifi_direct_enabled = {wifi_direct_enabled}
"#,
        device_id = toml_quote(&cfg.device_id),
        device_name = toml_quote(&cfg.device_name),
        pairing_key = toml_quote(&cfg.pairing_key),
        listen_line = listen_line,
        peer_lines = peer_lines,
        download_dir = toml_quote(&download_str),
        heartbeat_secs = cfg.heartbeat_secs,
        max_clipboard_mb = cfg.max_clipboard_mb,
        autostart = cfg.autostart,
        enable_notifications = cfg.enable_notifications,
        enable_tray = cfg.enable_tray,
        wifi_direct_enabled = cfg.wifi_direct_enabled,
    )
}

/// Initializes a new `bifrost.toml` file at `path` if it does not already exist.
pub fn init_config_file(path: &Path) -> Result<DesktopConfig> {
    if path.exists() {
        bail!(
            "Configuration file already exists at {}. Remove or back it up before running --init-config.",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create config directory {}", parent.display())
            })?;
        }
    }
    let cfg = DesktopConfig::default();
    let rendered = render_default_config_toml(&cfg);
    std::fs::write(path, rendered)
        .with_context(|| format!("Failed to write configuration file to {}", path.display()))?;
    Ok(cfg)
}

/// Loads and validates `bifrost.toml` from `path`.
pub fn load_config(path: &Path) -> Result<DesktopConfig> {
    let raw = std::fs::read_to_string(path).with_context(|| {
        format!(
            "Failed to read configuration file at {}. Run `bifrost-desktop --init-config` to create one.",
            path.display()
        )
    })?;
    let cfg: DesktopConfig = toml::from_str(&raw)
        .with_context(|| format!("Failed to parse TOML configuration at {}", path.display()))?;
    cfg.validate()?;
    Ok(cfg)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Run {
        config_path: PathBuf,
        headless: bool,
        minimized: bool,
        log_file: Option<PathBuf>,
        e2e_control_port: Option<u16>,
    },
    InitConfig {
        config_path: PathBuf,
    },
    GenerateKey,
    PrintHelp,
    PrintVersion,
}

pub fn parse_env_args() -> Result<CliAction> {
    parse_cli_args(std::env::args().skip(1))
}

pub fn parse_cli_args<I, S>(args: I) -> Result<CliAction>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut config_path: Option<PathBuf> = None;
    let mut init_config = false;
    let mut generate_key = false;
    let mut headless = false;
    let mut minimized = false;
    let mut log_file: Option<PathBuf> = None;
    let mut e2e_control_port: Option<u16> = None;

    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(CliAction::PrintHelp),
            "--version" | "-V" => return Ok(CliAction::PrintVersion),
            "--generate-key" => generate_key = true,
            "--init-config" => init_config = true,
            "--headless" => headless = true,
            "--minimized" => minimized = true,
            "--config" | "-c" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value for {arg}"))?;
                if value.trim().is_empty() {
                    bail!("Config path for {arg} must not be empty");
                }
                config_path = Some(PathBuf::from(value));
            }
            other if other.starts_with("--config=") => {
                let value = &other["--config=".len()..];
                if value.trim().is_empty() {
                    bail!("Config path for --config= must not be empty");
                }
                config_path = Some(PathBuf::from(value));
            }
            "--log-file" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value for --log-file"))?;
                if value.trim().is_empty() {
                    bail!("Log file path for --log-file must not be empty");
                }
                log_file = Some(PathBuf::from(value));
            }
            other if other.starts_with("--log-file=") => {
                let value = &other["--log-file=".len()..];
                if value.trim().is_empty() {
                    bail!("Log file path for --log-file= must not be empty");
                }
                log_file = Some(PathBuf::from(value));
            }
            "--e2e-control-port" => {
                let value = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value for --e2e-control-port"))?;
                let port = value
                    .trim()
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port '{value}' for --e2e-control-port"))?;
                if port == 0 {
                    bail!("--e2e-control-port must be > 0");
                }
                e2e_control_port = Some(port);
            }
            other if other.starts_with("--e2e-control-port=") => {
                let value = &other["--e2e-control-port=".len()..];
                let port = value
                    .trim()
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port '{value}' for --e2e-control-port="))?;
                if port == 0 {
                    bail!("--e2e-control-port must be > 0");
                }
                e2e_control_port = Some(port);
            }
            unknown => {
                bail!("Unknown CLI argument '{unknown}'. Use --help to see available options.");
            }
        }
    }

    if generate_key {
        return Ok(CliAction::GenerateKey);
    }

    let resolved_path = config_path.unwrap_or_else(default_config_path);
    if init_config {
        return Ok(CliAction::InitConfig {
            config_path: resolved_path,
        });
    }

    Ok(CliAction::Run {
        config_path: resolved_path,
        headless,
        minimized,
        log_file,
        e2e_control_port,
    })
}

pub fn help_text() -> String {
    format!(
        r#"{APP_NAME} Desktop v{APP_VERSION} — Cross-OS HyperConnect-class mesh daemon & GUI

USAGE:
    bifrost-desktop [OPTIONS]

OPTIONS:
    -c, --config <PATH>            Path to bifrost.toml (default: {})
        --init-config              Write a default bifrost.toml with a fresh key and exit
        --generate-key             Generate and print a 64-hex CSPRNG pairing key and exit
        --minimized                Start minimized to the system tray (0% idle GPU/CPU)
        --headless                 Run daemon without GUI or system tray (servers/CI/E2E)
        --log-file <PATH>          Override rotating log file path
        --e2e-control-port <PORT>  Bind loopback E2E JSON control API on 127.0.0.1:<PORT>
    -V, --version                  Print version information and exit
    -h, --help                     Print this help message and exit
"#,
        default_config_path().display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn generate_key_is_64_lowercase_hex_and_unique() {
        let k1 = generate_pairing_key();
        let k2 = generate_pairing_key();
        assert_eq!(k1.len(), 64);
        assert_eq!(k2.len(), 64);
        assert!(k1
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_ne!(k1, k2);
    }

    #[test]
    fn toml_minimal_defaults_parse_cleanly() {
        let raw = r#"
pairing_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
"#;
        let cfg: DesktopConfig = toml::from_str(raw).expect("valid minimal toml");
        cfg.validate().expect("config should validate");
        assert!(!cfg.device_id.is_empty());
        assert!(!cfg.device_name.is_empty());
        assert_eq!(cfg.listen_addr.as_deref(), Some("0.0.0.0:9477"));
        assert_eq!(cfg.heartbeat_secs, 60);
        assert!(cfg.enable_notifications);
        assert!(cfg.enable_tray);
        assert!(cfg.peer_urls.is_empty());
    }

    #[test]
    fn toml_full_config_and_empty_listen_addr() {
        let raw = r#"
device_id = "win-workstation"
device_name = "Workstation"
pairing_key = "deadbeef"
listen_addr = ""
peer_urls = ["ws://192.168.1.20:9477/v1/bifrost", "ws://100.64.0.5:9477/v1/bifrost"]
download_dir = "C:\\Users\\demo\\Downloads\\Bifrost"
heartbeat_secs = 45
enable_notifications = false
enable_tray = false
"#;
        let cfg: DesktopConfig = toml::from_str(raw).expect("valid full toml");
        cfg.validate().expect("config should validate");
        assert_eq!(cfg.device_id, "win-workstation");
        assert_eq!(cfg.device_name, "Workstation");
        assert_eq!(cfg.parsed_listen_addr().unwrap(), None);
        assert_eq!(cfg.peer_urls.len(), 2);
        assert_eq!(cfg.heartbeat_secs, 45);
        assert!(!cfg.enable_notifications);
        assert!(!cfg.enable_tray);
    }

    #[test]
    fn default_rendered_toml_round_trips_and_init_config_protects_existing() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("bifrost.toml");
        let created = init_config_file(&path).expect("init_config_file should succeed");
        assert!(path.exists());

        let loaded = load_config(&path).expect("load_config should succeed");
        assert_eq!(loaded.device_id, created.device_id);
        assert_eq!(loaded.device_name, created.device_name);
        assert_eq!(loaded.pairing_key, created.pairing_key);
        assert_eq!(loaded.listen_addr, created.listen_addr);
        assert_eq!(loaded.download_dir, created.download_dir);
        assert_eq!(loaded.heartbeat_secs, 60);

        let err = init_config_file(&path).expect_err("second init should refuse overwrite");
        assert!(err.to_string().contains("already exists"));
    }

    #[test]
    fn validation_rejects_bad_peer_url_and_low_heartbeat() {
        let mut cfg = DesktopConfig::default();
        cfg.peer_urls = vec!["http://192.168.1.10:9477/v1/bifrost".to_string()];
        assert!(cfg.validate().is_err());

        cfg.peer_urls.clear();
        cfg.heartbeat_secs = 1;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn cli_parsing_variants() {
        assert_eq!(parse_cli_args(["--help"]).unwrap(), CliAction::PrintHelp);
        assert_eq!(parse_cli_args(["-h"]).unwrap(), CliAction::PrintHelp);
        assert_eq!(
            parse_cli_args(["--version"]).unwrap(),
            CliAction::PrintVersion
        );
        assert_eq!(
            parse_cli_args(["--generate-key"]).unwrap(),
            CliAction::GenerateKey
        );
        assert_eq!(
            parse_cli_args(["--config", "/tmp/b.toml", "--init-config"]).unwrap(),
            CliAction::InitConfig {
                config_path: PathBuf::from("/tmp/b.toml")
            }
        );
        assert_eq!(
            parse_cli_args([
                "--config=/tmp/c.toml",
                "--headless",
                "--minimized",
                "--log-file",
                "/tmp/b.log",
                "--e2e-control-port",
                "19477"
            ])
            .unwrap(),
            CliAction::Run {
                config_path: PathBuf::from("/tmp/c.toml"),
                headless: true,
                minimized: true,
                log_file: Some(PathBuf::from("/tmp/b.log")),
                e2e_control_port: Some(19477),
            }
        );
        assert!(parse_cli_args(["--unknown-flag"]).is_err());
        assert!(parse_cli_args(["--config"]).is_err());
        assert!(parse_cli_args(["--e2e-control-port", "0"]).is_err());
    }

    #[test]
    fn save_to_path_persists_v2_fields() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("saved.toml");
        let mut cfg = DesktopConfig::default();
        cfg.max_clipboard_mb = 24;
        cfg.autostart = false;
        cfg.save_to_path(&path).expect("save_to_path should succeed");

        let loaded = load_config(&path).expect("load_config should succeed");
        assert_eq!(loaded.max_clipboard_mb, 24);
        assert_eq!(loaded.max_clipboard_bytes(), 24 * 1024 * 1024);
        assert!(!loaded.autostart);
    }
}
