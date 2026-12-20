# Bifrost Install, Service & Build Scripts

This directory contains non-root platform installers, the hardened Linux `systemd --user` service unit, reproducible workspace build helpers, and the live Android Studio Emulator E2E test runner for **Bifrost v2**.

## Directory Layout

| Path | Platform | Purpose |
| --- | --- | --- |
| `scripts/linux/bifrost.service` | Linux | Hardened `systemd --user` unit (`MemoryMax=64M`, `Restart=on-failure`, graphical session env forwarding) |
| `scripts/linux/install-linux.sh` | Linux | Builds `bifrost-desktop`, installs binary + unit, initializes config if absent, enables & starts `bifrost.service` |
| `scripts/windows/install-windows.ps1` | Windows | Builds `bifrost-desktop.exe`, installs to `%LOCALAPPDATA%\Bifrost`, initializes config, registers HKCU autorun & WinRT Toast AUMID |
| `scripts/windows/uninstall-windows.ps1` | Windows | Stops `bifrost-desktop.exe`, removes HKCU autorun, AUMID key, and binary (preserves config unless `-PurgeConfig` is passed) |
| `scripts/build-all.ps1` | Windows | Builds Rust workspace (`--release`), runs workspace tests, and builds the Android APK via `android\gradlew.bat` |
| `scripts/build-all.sh` | Linux/macOS | Builds Rust workspace (`--release`), runs workspace tests, and builds the Android APK via `android/gradlew` |
| `scripts/test-e2e-emulator.ps1` | Windows | Automated live Android Studio Emulator + Windows Desktop E2E test runner (PE GUI subsystem check, encrypted handshake, clipboard, 300 KiB file transfer, reconnect recovery, Ring/OpenUrl) |

---

## Linux Installation (`systemd --user`)

```bash
chmod +x scripts/linux/install-linux.sh
./scripts/linux/install-linux.sh
```

What it installs (no `sudo` required):
- Binary: `~/.local/bin/bifrost-desktop`
- Config: `~/.config/bifrost/bifrost.toml` (generated via `bifrost-desktop --init-config` only if missing)
- Unit: `~/.config/systemd/user/bifrost.service` (enabled and started via `systemctl --user enable --now bifrost.service`)

Useful commands after installation:
```bash
systemctl --user status bifrost.service
journalctl --user -u bifrost.service -f
systemctl --user restart bifrost.service
```

---

## Windows Installation (Non-Admin HKCU)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\windows\install-windows.ps1
```

Optional flags:
- `-SkipBuild`: Reuse an already-built `target\release\bifrost-desktop.exe`.
- `-NoStart`: Install and register without launching `bifrost-desktop.exe` immediately.

What it installs:
- Binary: `%LOCALAPPDATA%\Bifrost\bifrost-desktop.exe`
- Config: `%APPDATA%\Bifrost\bifrost.toml` (generated via `bifrost-desktop.exe --init-config` only if missing)
- Autorun: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Bifrost`
- WinRT Toast AUMID: `HKCU\Software\Classes\AppUserModelId\Bifrost.Desktop` (`DisplayName = "Bifrost"`)

### Uninstalling on Windows

```powershell
# Remove binary, autorun, and AUMID while preserving %APPDATA%\Bifrost\bifrost.toml:
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-windows.ps1

# Also delete user configuration:
powershell -ExecutionPolicy Bypass -File .\scripts\windows\uninstall-windows.ps1 -PurgeConfig
```

---

## Reproducible Full Builds (Desktop + Android APK)

### Windows (PowerShell)
```powershell
# Full release build + Rust tests + Release Android APK:
powershell -ExecutionPolicy Bypass -File .\scripts\build-all.ps1

# Debug APK without re-running tests:
powershell -ExecutionPolicy Bypass -File .\scripts\build-all.ps1 -SkipTests -AndroidBuildType Debug

# Rust workspace only:
powershell -ExecutionPolicy Bypass -File .\scripts\build-all.ps1 -SkipAndroid
```

### Linux / macOS (Bash)
```bash
chmod +x scripts/build-all.sh

# Full release build + Rust tests + Release Android APK:
./scripts/build-all.sh

# Debug APK without re-running tests:
./scripts/build-all.sh --skip-tests --debug-apk

# Rust workspace only:
./scripts/build-all.sh --skip-android
```

### Prerequisites
- **Rust**: Stable toolchain (`cargo`, `rustc`) — on Windows, `.toolchain\invoke-cargo.ps1` is used automatically when present.
- **Android APK**: JDK 17+ (`JAVA_HOME`) and Android SDK (`ANDROID_HOME` / `android/local.properties`).

---

## Live Android Studio Emulator E2E Tests

Runs a full end-to-end integration test pairing the compiled release `target\release\bifrost-desktop.exe` (verified as `IMAGE_SUBSYSTEM_WINDOWS_GUI`) against the debug `android\app\build\outputs\apk\debug\app-debug.apk` on a live Android Studio Emulator:

```powershell
# Auto-attach to a running emulator (or launch the first AVD headless) and run all 5 E2E suites:
powershell -ExecutionPolicy Bypass -File .\scripts\test-e2e-emulator.ps1

# Target a specific AVD and leave it running after tests complete:
powershell -ExecutionPolicy Bypass -File .\scripts\test-e2e-emulator.ps1 -AvdName Medium_Phone_API_36.1 -KeepEmulatorRunning
```

Parameters:
- `-AvdName <string>`: Specific AVD to boot if no emulator is currently online (defaults to first available AVD).
- `-Port <int>`: Bifrost WebSocket hub port forwarded via `adb reverse` (default: `9477`).
- `-ControlPort <int>`: Loopback HTTP port for the desktop E2E control API (default: `19477`).
- `-KeepEmulatorRunning`: Keep a newly launched emulator running after cleanup.
- `-BootTimeoutSec <int>`: Maximum seconds to wait for emulator boot completion (default: `180`).
