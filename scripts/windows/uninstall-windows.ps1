<#
.SYNOPSIS
    Uninstalls Bifrost Desktop for the current Windows user.
.DESCRIPTION
    Cleanly stops any running `bifrost-desktop.exe` process, removes the HKCU logon autorun entry,
    removes the `Bifrost.Desktop` WinRT Toast AUMID registry key, and deletes `%LOCALAPPDATA%\Bifrost`.
    User configuration in `%APPDATA%\Bifrost` is preserved unless `-PurgeConfig` is specified.
.PARAMETER PurgeConfig
    Also delete `%APPDATA%\Bifrost` (including `bifrost.toml`).
#>
[CmdletBinding()]
param(
    [switch]$PurgeConfig
)

$ErrorActionPreference = "Stop"

$InstallDir = Join-Path -Path $env:LOCALAPPDATA -ChildPath "Bifrost"
$ConfigDir = Join-Path -Path $env:APPDATA -ChildPath "Bifrost"
$RunRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$RunValueName = "Bifrost"
$AumidRegPath = "HKCU:\Software\Classes\AppUserModelId\Bifrost.Desktop"

$running = Get-Process -Name "bifrost-desktop" -ErrorAction SilentlyContinue
if ($null -ne $running) {
    Write-Host "==> Stopping bifrost-desktop.exe..."
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 500
}
else {
    Write-Host "==> bifrost-desktop.exe is not currently running."
}

if (Test-Path -Path "$RunRegPath") {
    $runProp = Get-ItemProperty -Path "$RunRegPath" -Name "$RunValueName" -ErrorAction SilentlyContinue
    if ($null -ne $runProp) {
        Write-Host "==> Removing HKCU logon autorun entry ($RunValueName)..."
        Remove-ItemProperty -Path "$RunRegPath" -Name "$RunValueName" -Force
    }
}

if (Test-Path -Path "$AumidRegPath") {
    Write-Host "==> Removing WinRT Toast AUMID key ($AumidRegPath)..."
    Remove-Item -Path "$AumidRegPath" -Recurse -Force
}

if (Test-Path -LiteralPath "$InstallDir") {
    Write-Host "==> Removing installed binary directory ('$InstallDir')..."
    Remove-Item -LiteralPath "$InstallDir" -Recurse -Force
}

if ($PurgeConfig) {
    if (Test-Path -LiteralPath "$ConfigDir") {
        Write-Host "==> Purging user configuration directory ('$ConfigDir')..."
        Remove-Item -LiteralPath "$ConfigDir" -Recurse -Force
    }
}
else {
    if (Test-Path -LiteralPath "$ConfigDir") {
        Write-Host "==> Preserved user configuration at '$ConfigDir' (pass -PurgeConfig to remove)."
    }
}

Write-Host ""
Write-Host "Bifrost Desktop uninstalled successfully."
