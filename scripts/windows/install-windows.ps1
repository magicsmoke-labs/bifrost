<#
.SYNOPSIS
    Installs Bifrost Desktop for the current Windows user (no Administrator privileges required).
.DESCRIPTION
    Builds `bifrost-desktop.exe` in release mode, installs it to `%LOCALAPPDATA%\Bifrost\bifrost-desktop.exe`,
    initializes `%APPDATA%\Bifrost\bifrost.toml` if absent, registers non-admin logon autorun in HKCU,
    and registers the `Bifrost.Desktop` AppUserModelId for native WinRT Toast notifications.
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

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$InstallDir = Join-Path $env:LOCALAPPDATA "Bifrost"
$InstalledExe = Join-Path $InstallDir "bifrost-desktop.exe"
$ConfigDir = Join-Path $env:APPDATA "Bifrost"
$ConfigPath = Join-Path $ConfigDir "bifrost.toml"
$BuiltExe = Join-Path $RepoRoot "target\release\bifrost-desktop.exe"

$RunRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$RunValueName = "Bifrost"
$AumidRegPath = "HKCU:\Software\Classes\AppUserModelId\Bifrost.Desktop"

function Invoke-WorkspaceCargo {
    param([string[]]$CargoArgs)
    $ToolchainWrapper = Join-Path $RepoRoot ".toolchain\invoke-cargo.ps1"
    if (Test-Path $ToolchainWrapper) {
        & powershell.exe -ExecutionPolicy Bypass -File $ToolchainWrapper @CargoArgs
        return $LASTEXITCODE
    }
    $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($null -eq $CargoCmd) {
        throw "Neither '.toolchain\invoke-cargo.ps1' nor 'cargo' on PATH was found. Install Rust from https://rustup.rs first."
    }
    & $CargoCmd.Source @CargoArgs
    return $LASTEXITCODE
}

if (-not $SkipBuild) {
    Write-Host "==> Building bifrost-desktop (release)..."
    Push-Location $RepoRoot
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

if (-not (Test-Path $BuiltExe)) {
    throw "Release binary not found at '$BuiltExe'. Run without -SkipBuild first."
}

$running = Get-Process -Name "bifrost-desktop" -ErrorAction SilentlyContinue
if ($null -ne $running) {
    Write-Host "==> Stopping running bifrost-desktop process..."
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 500
}

Write-Host "==> Installing binary to $InstalledExe..."
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Path $BuiltExe -Destination $InstalledExe -Force

if (-not (Test-Path $ConfigPath)) {
    Write-Host "==> Initializing default configuration at $ConfigPath..."
    New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
    & $InstalledExe --init-config
    if ($LASTEXITCODE -ne 0) {
        throw "bifrost-desktop --init-config failed with exit code $LASTEXITCODE."
    }
}
else {
    Write-Host "==> Preserving existing configuration at $ConfigPath."
}

Write-Host "==> Registering HKCU logon autorun ($RunRegPath\$RunValueName)..."
if (-not (Test-Path $RunRegPath)) {
    New-Item -Path $RunRegPath -Force | Out-Null
}
New-ItemProperty -Path $RunRegPath -Name $RunValueName -Value "`"$InstalledExe`"" -PropertyType String -Force | Out-Null

Write-Host "==> Registering WinRT Toast AUMID ($AumidRegPath)..."
New-Item -Path $AumidRegPath -Force | Out-Null
New-ItemProperty -Path $AumidRegPath -Name "DisplayName" -Value "Bifrost" -PropertyType String -Force | Out-Null
New-ItemProperty -Path $AumidRegPath -Name "ShowInSettings" -Value 1 -PropertyType DWord -Force | Out-Null

if (-not $NoStart) {
    Write-Host "==> Starting Bifrost Desktop in background..."
    Start-Process -FilePath $InstalledExe -WindowStyle Hidden
}

Write-Host ""
Write-Host "Bifrost Desktop installed successfully!"
Write-Host "  Binary:   $InstalledExe"
Write-Host "  Config:   $ConfigPath"
Write-Host "  Autorun:  $RunRegPath -> $RunValueName"
Write-Host "  AUMID:    Bifrost.Desktop (DisplayName = Bifrost)"
Write-Host ""
Write-Host "Next step: Edit '$ConfigPath' to set matching 'pairing_key' and 'peer_urls' across your devices."
