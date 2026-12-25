<#
.SYNOPSIS
    Reproducible workspace release build + Android APK build helper for Bifrost (Windows).
.DESCRIPTION
    Builds the Rust workspace (`bifrost-core`, `bifrost-desktop`, `bifrost-tests`) in release mode,
    optionally executes the workspace test suite, and builds the Android APK via Gradle wrapper.
.PARAMETER SkipRust
    Skip building and testing the Rust workspace.
.PARAMETER SkipTests
    Skip running `cargo test --workspace`.
.PARAMETER SkipAndroid
    Skip building the Android APK.
.PARAMETER AndroidBuildType
    Android build variant to assemble: `Release` (default) or `Debug`.
#>
[CmdletBinding()]
param(
    [switch]$SkipRust,
    [switch]$SkipTests,
    [switch]$SkipAndroid,
    [ValidateSet("Debug", "Release")]
    [string]$AndroidBuildType = "Release"
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$AndroidDir = Join-Path $RepoRoot "android"
$GradleWrapper = Join-Path $AndroidDir "gradlew.bat"

function Invoke-WorkspaceCargo {
    param([string[]]$CargoArgs)
    $ToolchainWrapper = Join-Path $RepoRoot ".toolchain\invoke-cargo.ps1"
    if (Test-Path $ToolchainWrapper) {
        & powershell.exe -ExecutionPolicy Bypass -File $ToolchainWrapper @CargoArgs
        return $LASTEXITCODE
    }
    $CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($null -eq $CargoCmd) {
        throw "Neither '.toolchain\invoke-cargo.ps1' nor 'cargo' on PATH was found."
    }
    & $CargoCmd.Source @CargoArgs
    return $LASTEXITCODE
}

$Artifacts = @()

if (-not $SkipRust) {
    Push-Location $RepoRoot
    try {
        $UiPkg = Join-Path $RepoRoot "desktop\ui\package.json"
        if (Test-Path $UiPkg) {
            Write-Host "==> Building Desktop React/Tailwind UI (desktop/ui)..."
            $NpmWrapper = Join-Path $RepoRoot ".toolchain\invoke-npm.ps1"
            if (Test-Path $NpmWrapper) {
                & powershell.exe -ExecutionPolicy Bypass -File $NpmWrapper --prefix (Join-Path $RepoRoot "desktop\ui") run build
            } else {
                & npm.cmd --prefix (Join-Path $RepoRoot "desktop\ui") run build
            }
            if ($LASTEXITCODE -ne 0) {
                throw "Desktop UI build failed with exit code $LASTEXITCODE."
            }
        }

        Write-Host "==> Building Rust workspace (release)..."
        $buildCode = Invoke-WorkspaceCargo -CargoArgs @("build", "--release", "--workspace")
        if ($buildCode -ne 0) {
            throw "Rust workspace release build failed with exit code $buildCode."
        }
        $DesktopBin = Join-Path $RepoRoot "target\release\bifrost-desktop.exe"
        if (Test-Path $DesktopBin) {
            $Artifacts += "Desktop binary: $DesktopBin"
        }

        if (-not $SkipTests) {
            Write-Host "==> Running Rust workspace tests..."
            $testCode = Invoke-WorkspaceCargo -CargoArgs @("test", "--workspace")
            if ($testCode -ne 0) {
                throw "Rust workspace tests failed with exit code $testCode."
            }
        }
    }
    finally {
        Pop-Location
    }
}

if (-not $SkipAndroid) {
    if (-not (Test-Path $GradleWrapper)) {
        throw "Gradle wrapper not found at '$GradleWrapper'."
    }
    $GradleTask = if ($AndroidBuildType -eq "Debug") { ":app:assembleDebug" } else { ":app:assembleRelease" }
    $VariantDir = $AndroidBuildType.ToLowerInvariant()

    Write-Host "==> Building Android APK ($GradleTask)..."
    Push-Location $AndroidDir
    try {
        & $GradleWrapper $GradleTask "--no-daemon"
        if ($LASTEXITCODE -ne 0) {
            throw "Android Gradle build ($GradleTask) failed with exit code $LASTEXITCODE."
        }
    }
    finally {
        Pop-Location
    }

    $ApkOutDir = Join-Path $AndroidDir "app\build\outputs\apk\$VariantDir"
    if (Test-Path $ApkOutDir) {
        $apks = Get-ChildItem -Path $ApkOutDir -Filter "*.apk" -ErrorAction SilentlyContinue
        foreach ($apk in $apks) {
            $Artifacts += "Android APK:    $($apk.FullName)"
        }
    }
}

Write-Host ""
Write-Host "Bifrost build-all completed successfully!"
if ($Artifacts.Count -gt 0) {
    Write-Host "Artifacts:"
    foreach ($item in $Artifacts) {
        Write-Host "  - $item"
    }
}
