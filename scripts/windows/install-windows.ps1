<#
.SYNOPSIS
    Installs Bifrost Desktop for the current Windows user (no Administrator privileges required).
.DESCRIPTION
    Builds `bifrost-desktop.exe` in release mode, installs it to `%LOCALAPPDATA%\Bifrost\bifrost-desktop.exe`,
    initializes `%APPDATA%\Bifrost\bifrost.toml` if absent, registers non-admin logon autorun in HKCU
    with `--minimized`, registers the `Bifrost.Desktop` AppUserModelId for native WinRT Toast notifications,
    and starts Bifrost silently in the system tray.
.PARAMETER SkipBuild
    Install an existing `target\release\bifrost-desktop.exe` without invoking Cargo.
.PARAMETER NoStart
    Do not launch `bifrost-desktop.exe` after installation completes.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$NoStart
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path -LiteralPath (Join-Path -Path $PSScriptRoot -ChildPath "..\..")).Path
$InstallDir = Join-Path -Path $env:LOCALAPPDATA -ChildPath "Bifrost"
$InstalledExe = Join-Path -Path $InstallDir -ChildPath "bifrost-desktop.exe"
$ConfigDir = Join-Path -Path $env:APPDATA -ChildPath "Bifrost"
$ConfigPath = Join-Path -Path $ConfigDir -ChildPath "bifrost.toml"
$BuiltExe = Join-Path -Path $RepoRoot -ChildPath "target\release\bifrost-desktop.exe"

$RunRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$RunValueName = "Bifrost"
$AumidRegPath = "HKCU:\Software\Classes\AppUserModelId\Bifrost.Desktop"

function Invoke-WorkspaceCargo {
    param([string[]]$CargoArgs)
    $ToolchainWrapper = Join-Path -Path $RepoRoot -ChildPath ".toolchain\invoke-cargo.ps1"
    if (Test-Path -LiteralPath "$ToolchainWrapper") {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$ToolchainWrapper" @CargoArgs
        return $LASTEXITCODE
    }
    $CargoCmd = Get-Command -Name "cargo" -ErrorAction SilentlyContinue
    if ($null -eq $CargoCmd) {
        throw "Neither '.toolchain\invoke-cargo.ps1' nor 'cargo' on PATH was found. Install Rust from https://rustup.rs first."
    }
    & "$($CargoCmd.Source)" @CargoArgs
    return $LASTEXITCODE
}

if (-not $SkipBuild) {
    $UiPkg = Join-Path -Path $RepoRoot -ChildPath "desktop\ui\package.json"
    if (Test-Path -LiteralPath "$UiPkg") {
        Write-Host "==> Building Desktop React/Tailwind UI (desktop/ui)..."
        $NpmWrapper = Join-Path -Path $RepoRoot -ChildPath ".toolchain\invoke-npm.ps1"
        if (Test-Path -LiteralPath "$NpmWrapper") {
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$NpmWrapper" --prefix (Join-Path -Path $RepoRoot -ChildPath "desktop\ui") run build
        } else {
            & npm.cmd --prefix (Join-Path -Path $RepoRoot -ChildPath "desktop\ui") run build
        }
        if ($LASTEXITCODE -ne 0) {
            throw "Desktop UI build failed with exit code $LASTEXITCODE."
        }
    }

    Write-Host "==> Building bifrost-desktop (release)..."
    Push-Location -LiteralPath "$RepoRoot"
    try {
        $exitCode = Invoke-WorkspaceCargo -CargoArgs @("build", "--release", "-p", "bifrost-desktop")
        if ($exitCode -ne 0) {
            throw "Cargo release build failed with exit code $exitCode."
        }
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path -LiteralPath "$BuiltExe")) {
    throw "Release binary not found at '$BuiltExe'. Run without -SkipBuild first."
}

$running = Get-Process -Name "bifrost-desktop" -ErrorAction SilentlyContinue
if ($null -ne $running) {
    Write-Host "==> Stopping running bifrost-desktop process..."
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 500
}

Write-Host "==> Installing binary to '$InstalledExe'..."
New-Item -ItemType Directory -Force -Path "$InstallDir" | Out-Null
Copy-Item -LiteralPath "$BuiltExe" -Destination "$InstalledExe" -Force

if (-not (Test-Path -LiteralPath "$ConfigPath")) {
    Write-Host "==> Initializing default configuration at '$ConfigPath'..."
    New-Item -ItemType Directory -Force -Path "$ConfigDir" | Out-Null
    & "$InstalledExe" --init-config | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "bifrost-desktop --init-config failed with exit code $LASTEXITCODE."
    }
}
else {
    Write-Host "==> Preserving existing configuration at '$ConfigPath'."
}

Write-Host "==> Registering HKCU logon autorun ($RunRegPath\$RunValueName)..."
if (-not (Test-Path -Path "$RunRegPath")) {
    New-Item -Path "$RunRegPath" -Force | Out-Null
}
$RunCommand = "`"$InstalledExe`" --minimized"
New-ItemProperty -Path "$RunRegPath" -Name "$RunValueName" -Value "$RunCommand" -PropertyType String -Force | Out-Null

Write-Host "==> Registering WinRT Toast AUMID ($AumidRegPath)..."
New-Item -Path "$AumidRegPath" -Force | Out-Null
New-ItemProperty -Path "$AumidRegPath" -Name "DisplayName" -Value "Bifrost" -PropertyType String -Force | Out-Null
New-ItemProperty -Path "$AumidRegPath" -Name "ShowInSettings" -Value 1 -PropertyType DWord -Force | Out-Null

if (-not $NoStart) {
    Write-Host "==> Starting Bifrost Desktop silently in system tray..."
    Start-Process -FilePath "$InstalledExe" -ArgumentList "--minimized"
}

Write-Host ""
Write-Host "Bifrost Desktop installed successfully!"
Write-Host "  Binary:   $InstalledExe"
Write-Host "  Config:   $ConfigPath"
Write-Host "  Autorun:  $RunRegPath -> $RunValueName ($RunCommand)"
Write-Host "  AUMID:    Bifrost.Desktop (DisplayName = Bifrost)"
Write-Host ""
Write-Host "Next step: Open Bifrost from the system tray to scan the QR code from Android or edit '$ConfigPath'."
Write-Host "Tip (Wi-Fi Direct): If Windows Firewall prompts on first Wi-Fi Direct connection, allow Private & Public networks for bifrost-desktop.exe (TCP 9477)."
