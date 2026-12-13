#!/usr/bin/env bash
set -euo pipefail

# Bifrost Linux User Installer
# Builds bifrost-desktop in release mode, installs the binary and systemd --user service,
# initializes ~/.config/bifrost/bifrost.toml if absent, and enables/starts bifrost.service.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

BIN_DIR="${HOME}/.local/bin"
BIN_PATH="${BIN_DIR}/bifrost-desktop"
CONFIG_DIR="${HOME}/.config/bifrost"
CONFIG_PATH="${CONFIG_DIR}/bifrost.toml"
SYSTEMD_USER_DIR="${HOME}/.config/systemd/user"
SERVICE_SRC="${SCRIPT_DIR}/bifrost.service"
SERVICE_DST="${SYSTEMD_USER_DIR}/bifrost.service"

SKIP_BUILD=0
for arg in "$@"; do
    case "${arg}" in
        --skip-build)
            SKIP_BUILD=1
            ;;
        -h|--help)
            cat <<'EOF'
Usage: ./scripts/linux/install-linux.sh [--skip-build]

Builds and installs bifrost-desktop for the current user without requiring root:
  - Binary:  ~/.local/bin/bifrost-desktop
  - Config:  ~/.config/bifrost/bifrost.toml (created only if absent)
  - Service: ~/.config/systemd/user/bifrost.service (enabled and started)

Options:
  --skip-build   Install an already-built target/release/bifrost-desktop binary.
  -h, --help     Show this help message.
EOF
            exit 0
            ;;
        *)
            echo "Unknown option: ${arg}" >&2
            exit 1
            ;;
    esac
done

if ! command -v cargo >/dev/null 2>&1; then
    echo "Error: 'cargo' was not found in PATH. Install Rust via https://rustup.rs first." >&2
    exit 1
fi

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    echo "==> Building bifrost-desktop (release)..."
    (cd "${REPO_ROOT}" && cargo build --release -p bifrost-desktop)
fi

BUILT_BIN="${REPO_ROOT}/target/release/bifrost-desktop"
if [[ ! -f "${BUILT_BIN}" ]]; then
    echo "Error: release binary not found at ${BUILT_BIN}" >&2
    exit 1
fi

# Stop existing user service before replacing binary if active.
if command -v systemctl >/dev/null 2>&1; then
    if systemctl --user is-active --quiet bifrost.service 2>/dev/null; then
        echo "==> Stopping running bifrost.service before updating binary..."
        systemctl --user stop bifrost.service
    fi
fi

echo "==> Installing binary to ${BIN_PATH}..."
mkdir -p "${BIN_DIR}"
install -m 0755 "${BUILT_BIN}" "${BIN_PATH}"

if [[ ! -f "${CONFIG_PATH}" ]]; then
    echo "==> Initializing default configuration at ${CONFIG_PATH}..."
    mkdir -p "${CONFIG_DIR}"
    "${BIN_PATH}" --init-config
else
    echo "==> Preserving existing configuration at ${CONFIG_PATH}."
fi

echo "==> Installing systemd --user unit to ${SERVICE_DST}..."
mkdir -p "${SYSTEMD_USER_DIR}"
install -m 0644 "${SERVICE_SRC}" "${SERVICE_DST}"

if command -v systemctl >/dev/null 2>&1; then
    echo "==> Reloading systemd --user and enabling bifrost.service..."
    systemctl --user daemon-reload
    systemctl --user import-environment \
        DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR \
        2>/dev/null || true
    systemctl --user enable --now bifrost.service
    echo "==> Bifrost installed and started successfully."
    echo "    Status: systemctl --user status bifrost.service"
    echo "    Logs:   journalctl --user -u bifrost.service -f"
else
    echo "==> Warning: 'systemctl' not found; binary and service file were installed but not started." >&2
fi

echo "    Config: ${CONFIG_PATH} (set matching pairing_key and peer_urls across devices)"
