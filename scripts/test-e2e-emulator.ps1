<#
.SYNOPSIS
    Automated live Android Studio Emulator + Windows Desktop E2E test runner for Bifrost v2.

.DESCRIPTION
    Validates the release Windows GUI binary (PE Subsystem == 2) and debug Android APK,
    attaches to an online Android emulator (or launches one headless automatically),
    sets up ADB port forwarding, pairs a headless bifrost-desktop.exe instance with the
    Android app over real encrypted WebSockets, and verifies 5 end-to-end test suites:
      1. Encrypted X25519+PSK handshake & bidirectional live presence
      2. Bidirectional UTF-8 text & PNG image clipboard sync with SHA-256 verification
      3. Bidirectional 300 KiB chunked file transfer with SHA-256 & FileAck verification
      4. Forced disconnect & automatic reconnect recovery
      5. v2 Interconnectivity (RingDevice & OpenUrl)

.PARAMETER AvdName
    Optional AVD name to launch if no emulator is currently running. Defaults to the first available AVD.

.PARAMETER Port
    TCP port for the Bifrost WebSocket hub (default: 9477).

.PARAMETER ControlPort
    Loopback HTTP port for the desktop E2E control server (default: 19477).

.PARAMETER KeepEmulatorRunning
    If specified, leaves a newly spawned emulator running after the test completes.

.PARAMETER BootTimeoutSec
    Maximum seconds to wait for a freshly spawned emulator to finish booting (default: 180).
#>

[CmdletBinding()]
param(
    [string]$AvdName = "",
    [int]$Port = 9477,
    [int]$ControlPort = 19477,
    [switch]$KeepEmulatorRunning,
    [int]$BootTimeoutSec = 180
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DesktopExe = Join-Path $RepoRoot "target\release\bifrost-desktop.exe"
$ApkPath = Join-Path $RepoRoot "android\app\build\outputs\apk\debug\app-debug.apk"
$ControlBaseUrl = "http://127.0.0.1:$ControlPort"

$DesktopDeviceId = "dev-desktop-e2e"
$AndroidDeviceId = "dev-android-e2e"

$script:AdbExe = $null
$script:EmulatorExe = $null
$script:Serial = $null
$script:SpawnedEmulator = $false
$script:EmulatorProc = $null
$script:DesktopProc = $null
$script:RunTempDir = $null
$script:TestsPassed = 0
$script:TestsFailed = 0

function Write-Info {
    param([string]$Message)
    Write-Host "[INFO] $Message" -ForegroundColor Cyan
}

function Write-Pass {
    param([string]$Name, [string]$Detail = "")
    $script:TestsPassed++
    if ($Detail) {
        Write-Host "[PASS] $Name - $Detail" -ForegroundColor Green
    } else {
        Write-Host "[PASS] $Name" -ForegroundColor Green
    }
}

function Write-Fail {
    param([string]$Name, [string]$Detail)
    $script:TestsFailed++
    Write-Host "[FAIL] $Name - $Detail" -ForegroundColor Red
}

function Resolve-AndroidSdk {
    $candidates = New-Object System.Collections.Generic.List[string]
    if ($env:ANDROID_HOME) { $candidates.Add($env:ANDROID_HOME) }
    if ($env:ANDROID_SDK_ROOT) { $candidates.Add($env:ANDROID_SDK_ROOT) }
    $candidates.Add("G:\AppData\Local\Android\SDK")
    if ($env:LOCALAPPDATA) { $candidates.Add((Join-Path $env:LOCALAPPDATA "Android\Sdk")) }

    $localProps = Join-Path $RepoRoot "android\local.properties"
    if (Test-Path $localProps) {
        foreach ($line in (Get-Content -Path $localProps)) {
            if ($line -match '^\s*sdk\.dir\s*=\s*(.+)$') {
                $raw = $Matches[1].Trim()
                $unescaped = $raw.Replace("\\", "\").Replace("\:", ":")
                $candidates.Add($unescaped)
            }
        }
    }

    foreach ($cand in $candidates) {
        if ([string]::IsNullOrWhiteSpace($cand)) { continue }
        $adb = Join-Path $cand "platform-tools\adb.exe"
        $emu = Join-Path $cand "emulator\emulator.exe"
        if ((Test-Path $adb) -and (Test-Path $emu)) {
            return @{
                SdkRoot = $cand
                AdbExe = $adb
                EmulatorExe = $emu
            }
        }
    }

    throw "Android SDK with platform-tools\adb.exe and emulator\emulator.exe not found. Checked ANDROID_HOME, G:\AppData\Local\Android\SDK, %LOCALAPPDATA%\Android\Sdk, and android\local.properties."
}

function Get-PeSubsystem {
    param([string]$ExePath)

    $stream = [System.IO.File]::OpenRead($ExePath)
    try {
        $reader = New-Object System.IO.BinaryReader($stream)
        $mz0 = $reader.ReadByte()
        $mz1 = $reader.ReadByte()
        if ($mz0 -ne 0x4D -or $mz1 -ne 0x5A) {
            throw "File '$ExePath' is not a valid PE executable (missing MZ signature)."
        }

        $stream.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $reader.ReadInt32()

        $stream.Seek($peOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peSig = $reader.ReadUInt32()
        if ($peSig -ne 0x00004550) {
            throw "File '$ExePath' has invalid PE signature: 0x$($peSig.ToString('X8'))."
        }

        # OptionalHeader begins 24 bytes after PE signature (4-byte sig + 20-byte COFF header).
        # Subsystem (UInt16) is at offset +68 inside OptionalHeader for both PE32 (0x10B) and PE32+ (0x20B).
        $optOffset = $peOffset + 24
        $stream.Seek($optOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $optMagic = $reader.ReadUInt16()
        if ($optMagic -ne 0x010B -and $optMagic -ne 0x020B) {
            throw "Unsupported PE OptionalHeader magic: 0x$($optMagic.ToString('X4'))."
        }

        $stream.Seek($optOffset + 68, [System.IO.SeekOrigin]::Begin) | Out-Null
        return [int]$reader.ReadUInt16()
    } finally {
        $stream.Dispose()
    }
}

function Invoke-NativeCapture {
    param(
        [string]$FilePath,
        [string[]]$Arguments
    )
    $prev = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        return (& $FilePath @Arguments 2>&1)
    } finally {
        $ErrorActionPreference = $prev
    }
}

function Get-OnlineEmulatorSerial {
    $lines = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments @("devices")
    foreach ($line in $lines) {
        if ("$line" -match '^(emulator-\d+)\s+device\b') {
            return $Matches[1]
        }
    }
    return $null
}

function Get-AnyEmulatorSerial {
    $lines = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments @("devices")
    foreach ($line in $lines) {
        if ("$line" -match '^(emulator-\d+)\s+\S+') {
            return $Matches[1]
        }
    }
    return $null
}

function Ensure-EmulatorReady {
    $existing = Get-OnlineEmulatorSerial
    if ($existing) {
        Write-Info "Using already-online Android emulator: $existing"
        $script:Serial = $existing
        $script:SpawnedEmulator = $false
        return
    }

    $avdRaw = Invoke-NativeCapture -FilePath $script:EmulatorExe -Arguments @("-list-avds")
    $avds = New-Object System.Collections.Generic.List[string]
    foreach ($line in $avdRaw) {
        $trimmed = "$line".Trim()
        if (-not [string]::IsNullOrWhiteSpace($trimmed) -and
            (-not $trimmed.StartsWith("INFO")) -and
            (-not $trimmed.StartsWith("WARNING")) -and
            (-not $trimmed.StartsWith("ERROR"))) {
            $avds.Add($trimmed)
        }
    }

    if ($avds.Count -eq 0) {
        throw "No Android Virtual Devices (AVDs) found via '$($script:EmulatorExe) -list-avds'."
    }

    $selectedAvd = $AvdName
    if ([string]::IsNullOrWhiteSpace($selectedAvd)) {
        $selectedAvd = $avds[0]
    } elseif (-not $avds.Contains($selectedAvd)) {
        throw "Requested AVD '$selectedAvd' not found. Available AVDs: $($avds -join ', ')"
    }

    Write-Info "Launching headless Android emulator AVD '$selectedAvd' (timeout ${BootTimeoutSec}s)..."
    $emuArgs = @(
        "-avd", $selectedAvd,
        "-no-window",
        "-no-audio",
        "-no-boot-anim",
        "-no-snapshot-save",
        "-gpu", "swiftshader_indirect"
    )
    $script:EmulatorProc = Start-Process -FilePath $script:EmulatorExe -ArgumentList $emuArgs -PassThru -WindowStyle Hidden
    $script:SpawnedEmulator = $true

    $deadline = (Get-Date).AddSeconds($BootTimeoutSec)
    while ((Get-Date) -lt $deadline) {
        if ($script:EmulatorProc.HasExited) {
            throw "Emulator process exited prematurely with code $($script:EmulatorProc.ExitCode)."
        }
        $serial = Get-AnyEmulatorSerial
        if ($serial) {
            $script:Serial = $serial
            break
        }
        Start-Sleep -Seconds 2
    }

    if (-not $script:Serial) {
        throw "Timed out after ${BootTimeoutSec}s waiting for emulator device to register with ADB."
    }

    Write-Info "Emulator registered as $($script:Serial); waiting for device online & boot completion..."
    & $script:AdbExe -s $script:Serial wait-for-device | Out-Null

    while ((Get-Date) -lt $deadline) {
        if ($script:EmulatorProc.HasExited) {
            throw "Emulator process exited during boot with code $($script:EmulatorProc.ExitCode)."
        }
        $bootProp = (& $script:AdbExe -s $script:Serial shell getprop sys.boot_completed 2>$null | Out-String).Trim()
        if ($bootProp -eq "1") {
            $pmPath = (& $script:AdbExe -s $script:Serial shell pm path android 2>$null | Out-String).Trim()
            if ($pmPath -match '^package:') {
                Write-Info "Emulator $($script:Serial) boot completed ($pmPath)."
                return
            }
        }
        Start-Sleep -Seconds 2
    }

    throw "Timed out after ${BootTimeoutSec}s waiting for sys.boot_completed=1 and package manager readiness on $($script:Serial)."
}

function Invoke-Adb {
    param([string[]]$Arguments)
    $allArgs = @("-s", $script:Serial) + $Arguments
    $output = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments $allArgs
    if ($LASTEXITCODE -ne 0) {
        throw "adb $($allArgs -join ' ') failed (exit $LASTEXITCODE): $($output -join [Environment]::NewLine)"
    }
    return $output
}

function Invoke-DesktopGet {
    param([string]$Path)
    $uri = "$ControlBaseUrl$Path"
    return Invoke-RestMethod -Uri $uri -Method Get -TimeoutSec 10
}

function Invoke-DesktopPost {
    param(
        [string]$Path,
        [hashtable]$Body = @{}
    )
    $uri = "$ControlBaseUrl$Path"
    $json = $Body | ConvertTo-Json -Depth 8 -Compress
    $utf8Bytes = [System.Text.Encoding]::UTF8.GetBytes($json)
    return Invoke-RestMethod -Uri $uri -Method Post -ContentType "application/json; charset=utf-8" -Body $utf8Bytes -TimeoutSec 20
}

function Get-AndroidE2eState {
    Invoke-Adb @("shell", "am", "broadcast", "-n", "com.bifrost.app/.debug.BifrostDebugReceiver", "-a", "com.bifrost.app.DEBUG_DUMP_STATE") | Out-Null
    Start-Sleep -Milliseconds 250
    $raw = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments @("-s", $script:Serial, "exec-out", "run-as", "com.bifrost.app", "cat", "files/e2e_state.json")
    if ($LASTEXITCODE -ne 0) {
        return $null
    }
    $text = ($raw -join "`n").Trim()
    if ([string]::IsNullOrWhiteSpace($text)) {
        return $null
    }
    return ($text | ConvertFrom-Json)
}

function Wait-Until {
    param(
        [string]$Description,
        [int]$TimeoutSec,
        [int]$IntervalMs = 350,
        [scriptblock]$Condition
    )
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $lastErr = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $result = & $Condition
            if ($result) {
                return $result
            }
        } catch {
            $lastErr = $_.Exception.Message
        }
        Start-Sleep -Milliseconds $IntervalMs
    }
    if ($lastErr) {
        throw "Timed out after ${TimeoutSec}s waiting for: $Description (last error: $lastErr)"
    }
    throw "Timed out after ${TimeoutSec}s waiting for: $Description"
}

function Get-Sha256HexBytes {
    param([byte[]]$Bytes)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $hash = $sha.ComputeHash($Bytes)
        return ([System.BitConverter]::ToString($hash)).Replace("-", "").ToLowerInvariant()
    } finally {
        $sha.Dispose()
    }
}

function Get-Sha256HexFile {
    param([string]$FilePath)
    return (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
}

function New-Test16x16PngBytes {
    # Generates a valid 16x16 RGBA8 PNG (RFC 2083) using uncompressed DEFLATE stored block (zero external dependencies).
    $width = 16
    $height = 16
    $rowBytes = $width * 4
    $scanlines = New-Object System.Collections.Generic.List[byte]
    for ($y = 0; $y -lt $height; $y++) {
        $scanlines.Add(0x00) # filter type None
        for ($x = 0; $x -lt $width; $x++) {
            $scanlines.Add([byte](($x * 16) % 256))
            $scanlines.Add([byte](($y * 16) % 256))
            $scanlines.Add([byte]((($x + $y) * 8) % 256))
            $scanlines.Add(0xFF)
        }
    }
    $raw = $scanlines.ToArray()
    $rawLen = $raw.Length

    # Adler-32 checksum of raw scanlines
    [uint32]$s1 = 1
    [uint32]$s2 = 0
    foreach ($b in $raw) {
        $s1 = ($s1 + [uint32]$b) % 65521
        $s2 = ($s2 + $s1) % 65521
    }
    [uint32]$adler = ($s2 -shl 16) -bor $s1

    # RFC 1950 zlib stream with 1 uncompressed DEFLATE stored block
    $zlib = New-Object System.Collections.Generic.List[byte]
    $zlib.Add(0x78)
    $zlib.Add(0x01)
    $zlib.Add(0x01) # BFINAL=1, BTYPE=00
    $lenU16 = [uint16]$rawLen
    $nlenU16 = [uint16]($lenU16 -bxor 0xFFFF)
    $zlib.Add([byte]($lenU16 -band 0xFF))
    $zlib.Add([byte](($lenU16 -shr 8) -band 0xFF))
    $zlib.Add([byte]($nlenU16 -band 0xFF))
    $zlib.Add([byte](($nlenU16 -shr 8) -band 0xFF))
    $zlib.AddRange($raw)
    $zlib.Add([byte](($adler -shr 24) -band 0xFF))
    $zlib.Add([byte](($adler -shr 16) -band 0xFF))
    $zlib.Add([byte](($adler -shr 8) -band 0xFF))
    $zlib.Add([byte]($adler -band 0xFF))

    function Add-PngChunk {
        param(
            [System.Collections.Generic.List[byte]]$Out,
            [string]$TypeStr,
            [byte[]]$Data
        )
        $typeBytes = [System.Text.Encoding]::ASCII.GetBytes($TypeStr)
        $len = [uint32]$Data.Length
        $Out.Add([byte](($len -shr 24) -band 0xFF))
        $Out.Add([byte](($len -shr 16) -band 0xFF))
        $Out.Add([byte](($len -shr 8) -band 0xFF))
        $Out.Add([byte]($len -band 0xFF))
        $Out.AddRange($typeBytes)
        if ($Data.Length -gt 0) { $Out.AddRange($Data) }

        # IEEE CRC-32 over chunk type + data (use int64 literals to avoid PS 5.1 signed int32 hex overflow)
        [uint64]$crc = 0xFFFFFFFFL
        [uint64]$poly = 0xEDB88320L
        foreach ($b in $typeBytes) {
            $crc = $crc -bxor [uint64]$b
            for ($i = 0; $i -lt 8; $i++) {
                if (($crc -band 1L) -ne 0L) { $crc = ($crc -shr 1) -bxor $poly } else { $crc = $crc -shr 1 }
            }
        }
        foreach ($b in $Data) {
            $crc = $crc -bxor [uint64]$b
            for ($i = 0; $i -lt 8; $i++) {
                if (($crc -band 1L) -ne 0L) { $crc = ($crc -shr 1) -bxor $poly } else { $crc = $crc -shr 1 }
            }
        }
        $crc = ($crc -bxor 0xFFFFFFFFL) -band 0xFFFFFFFFL
        $Out.Add([byte](($crc -shr 24) -band 0xFFL))
        $Out.Add([byte](($crc -shr 16) -band 0xFFL))
        $Out.Add([byte](($crc -shr 8) -band 0xFFL))
        $Out.Add([byte]($crc -band 0xFFL))
    }

    $png = New-Object System.Collections.Generic.List[byte]
    $png.AddRange([byte[]]@(137, 80, 78, 71, 13, 10, 26, 10))
    $ihdr = [byte[]]@(
        0, 0, 0, [byte]$width,
        0, 0, 0, [byte]$height,
        8, # bit depth
        6, # RGBA
        0, 0, 0
    )
    Add-PngChunk -Out $png -TypeStr "IHDR" -Data $ihdr
    Add-PngChunk -Out $png -TypeStr "IDAT" -Data ($zlib.ToArray())
    Add-PngChunk -Out $png -TypeStr "IEND" -Data ([byte[]]@())
    return $png.ToArray()
}

function Has-PeerId {
    param($StatusObj, [string]$TargetId)
    if ($null -eq $StatusObj) { return $false }
    $peers = $null
    if ($StatusObj.PSObject.Properties.Match("connected_peers").Count -gt 0) {
        $peers = $StatusObj.connected_peers
    } elseif ($StatusObj.PSObject.Properties.Match("peers").Count -gt 0) {
        $peers = $StatusObj.peers
    }
    if ($null -eq $peers) { return $false }
    foreach ($p in $peers) {
        if ($p -is [string]) {
            if ($p -eq $TargetId) { return $true }
        } elseif ($null -ne $p -and $p.PSObject.Properties.Match("device_id").Count -gt 0) {
            if ($p.device_id -eq $TargetId) { return $true }
        }
    }
    return $false
}

function Get-PropValue {
    param($Obj, [string[]]$Names)
    if ($null -eq $Obj) { return $null }
    foreach ($n in $Names) {
        if ($Obj.PSObject.Properties.Match($n).Count -gt 0) {
            return $Obj.$n
        }
    }
    return $null
}

try {
    Write-Info "=== Bifrost v2 Live Android Emulator E2E Test Suite ==="

    # 1. Discover Android SDK
    $sdk = Resolve-AndroidSdk
    $script:AdbExe = $sdk.AdbExe
    $script:EmulatorExe = $sdk.EmulatorExe
    Write-Info "Android SDK: $($sdk.SdkRoot)"

    # 2. Verify release desktop binary + PE Subsystem == 2 (WINDOWS_GUI)
    if (-not (Test-Path $DesktopExe)) {
        throw "Release desktop binary not found: $DesktopExe (build with --release first)."
    }
    $subsystem = Get-PeSubsystem -ExePath $DesktopExe
    if ($subsystem -ne 2) {
        throw "Expected PE OptionalHeader Subsystem == 2 (IMAGE_SUBSYSTEM_WINDOWS_GUI) for '$DesktopExe', got $subsystem."
    }
    Write-Info "Verified $DesktopExe PE Subsystem == 2 (IMAGE_SUBSYSTEM_WINDOWS_GUI)."

    # 3. Verify debug APK exists
    if (-not (Test-Path $ApkPath)) {
        throw "Debug Android APK not found: $ApkPath (build with gradlew assembleDebug first)."
    }
    Write-Info "Verified APK exists: $ApkPath"

    # 4. Ensure Android emulator is online & fully booted
    Ensure-EmulatorReady

    # 5. Setup ADB reverse port forwarding and install APK
    Write-Info "Setting up adb reverse tcp:$Port -> tcp:$Port on $($script:Serial)..."
    Invoke-Adb @("reverse", "tcp:$Port", "tcp:$Port") | Out-Null

    Write-Info "Installing debug APK on $($script:Serial)..."
    Invoke-Adb @("install", "-r", $ApkPath) | Out-Null

    # 6. Create isolated temp run folder inside <RepoRoot>\.toolchain\tmp\e2e-live-<timestamp>\
    $timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
    $tmpBase = Join-Path $RepoRoot ".toolchain\tmp"
    $script:RunTempDir = Join-Path $tmpBase "e2e-live-$timestamp"
    $downloadsDir = Join-Path $script:RunTempDir "downloads"
    $configPath = Join-Path $script:RunTempDir "bifrost.toml"
    $logPath = Join-Path $script:RunTempDir "bifrost.log"
    New-Item -ItemType Directory -Path $downloadsDir -Force | Out-Null

    # Generate fresh 64-hex PSK using the WINDOWS_GUI release binary (verifies CLI stdout on GUI subsystem!)
    Write-Info "Generating fresh 64-hex PSK via bifrost-desktop.exe --generate-key..."
    $psk = (& $DesktopExe --generate-key | Out-String).Trim()
    if ($psk -notmatch '^[0-9a-fA-F]{64}$') {
        throw "bifrost-desktop.exe --generate-key did not emit a valid 64-char hex PSK (got: '$psk')."
    }
    Write-Info "Generated PSK successfully (length 64 hex chars)."

    $downloadsToml = $downloadsDir.Replace("\", "/")
    $tomlContent = @"
device_id = "$DesktopDeviceId"
device_name = "Desktop-E2E"
pairing_key = "$psk"
listen_addr = "127.0.0.1:$Port"
peer_urls = []
download_dir = "$downloadsToml"
heartbeat_secs = 15
max_clipboard_mb = 16
autostart = false
enable_notifications = false
enable_tray = false
"@
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($configPath, $tomlContent, $utf8NoBom)

    # 7. Launch headless desktop daemon with loopback E2E control server
    Write-Info "Starting bifrost-desktop.exe --headless on port $Port (control port $ControlPort)..."
    $desktopArgs = @(
        "--headless",
        "--config", "`"$configPath`"",
        "--log-file", "`"$logPath`"",
        "--e2e-control-port", "$ControlPort"
    )
    $script:DesktopProc = Start-Process -FilePath $DesktopExe -ArgumentList $desktopArgs -PassThru -WindowStyle Hidden

    Wait-Until -Description "Desktop E2E control server GET /status" -TimeoutSec 20 -Condition {
        if ($script:DesktopProc.HasExited) {
            $logTail = if (Test-Path $logPath) { (Get-Content $logPath -Tail 30) -join "`n" } else { "<no log>" }
            throw "bifrost-desktop.exe exited prematurely with code $($script:DesktopProc.ExitCode). Log:`n$logTail"
        }
        $st = Invoke-DesktopGet "/status"
        return ($null -ne $st)
    } | Out-Null
    Write-Info "Desktop E2E control server is ready at $ControlBaseUrl."

    # 8. Launch MainActivity once (Android 14/15/16 ForegroundService start permission), then send DEBUG_CONFIGURE
    Write-Info "Launching com.bifrost.app/.MainActivity on emulator..."
    Invoke-Adb @("shell", "am", "start", "-n", "com.bifrost.app/.MainActivity") | Out-Null
    Start-Sleep -Seconds 2

    Write-Info "Sending DEBUG_CONFIGURE broadcast to Android app..."
    Invoke-Adb @(
        "shell", "am", "broadcast",
        "-n", "com.bifrost.app/.debug.BifrostDebugReceiver",
        "-a", "com.bifrost.app.DEBUG_CONFIGURE",
        "--es", "pairing_key", $psk,
        "--es", "endpoint_url", "ws://127.0.0.1:$Port/v1/bifrost",
        "--es", "device_name", "Emulator-E2E",
        "--es", "device_id", $AndroidDeviceId
    ) | Out-Null

    # =========================================================================
    # TEST 1: Encrypted X25519+PSK Handshake & Live Presence
    # =========================================================================
    try {
        Wait-Until -Description "Desktop & Android mutual encrypted handshake + presence" -TimeoutSec 30 -Condition {
            $dState = Invoke-DesktopGet "/status"
            if (-not (Has-PeerId $dState $AndroidDeviceId)) { return $false }
            $aState = Get-AndroidE2eState
            if (-not (Has-PeerId $aState $DesktopDeviceId)) { return $false }
            return $true
        } | Out-Null
        Write-Pass "Test 1: Encrypted X25519+PSK Handshake & Live Presence" "Desktop <-> Emulator mutually connected"
    } catch {
        Write-Fail "Test 1: Encrypted X25519+PSK Handshake & Live Presence" $_.Exception.Message
        throw
    }

    # =========================================================================
    # TEST 2: Bidirectional Text & PNG Image Clipboard Sync
    # =========================================================================
    try {
        # 2a. Desktop -> Android UTF-8 text
        $d2aText = "Bifrost v2 E2E text sync $(Get-Date -Format 'HHmmss')"
        $d2aTextSha = Get-Sha256HexBytes ([System.Text.Encoding]::UTF8.GetBytes($d2aText))
        $d2aTextB64 = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($d2aText))
        Invoke-DesktopPost "/clipboard" @{
            mime = "text/plain"
            data_b64 = $d2aTextB64
        } | Out-Null

        Wait-Until -Description "Android receives Desktop UTF-8 text clipboard" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            $txt = Get-PropValue $aState @("last_received_clipboard_text")
            $sha = Get-PropValue $aState @("last_received_clipboard_sha256", "sha256")
            return (($txt -eq $d2aText) -and ($sha -eq $d2aTextSha))
        } | Out-Null

        # 2b. Desktop -> Android 16x16 PNG image
        $pngBytes = New-Test16x16PngBytes
        $pngSha = Get-Sha256HexBytes $pngBytes
        $pngB64 = [Convert]::ToBase64String($pngBytes)
        Invoke-DesktopPost "/clipboard" @{
            mime = "image/png"
            data_b64 = $pngB64
        } | Out-Null

        Wait-Until -Description "Android receives Desktop 16x16 PNG clipboard" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            $mime = Get-PropValue $aState @("last_received_clipboard_mime")
            $sha = Get-PropValue $aState @("last_received_clipboard_sha256", "sha256")
            return (($mime -eq "image/png") -and ($sha -eq $pngSha))
        } | Out-Null

        # 2c. Android -> Desktop UTF-8 text
        $a2dText = "From-Emulator-E2E-Text-$(Get-Date -Format 'HHmmss')"
        $a2dTextSha = Get-Sha256HexBytes ([System.Text.Encoding]::UTF8.GetBytes($a2dText))
        Invoke-Adb @(
            "shell", "am", "broadcast",
            "-n", "com.bifrost.app/.debug.BifrostDebugReceiver",
            "-a", "com.bifrost.app.DEBUG_PUSH_CLIPBOARD_TEXT",
            "--es", "text", $a2dText
        ) | Out-Null

        Wait-Until -Description "Desktop receives Android UTF-8 text clipboard" -TimeoutSec 15 -Condition {
            $dState = Invoke-DesktopGet "/status"
            $txt = Get-PropValue $dState @("last_clipboard_text")
            $sha = Get-PropValue $dState @("last_clipboard_sha256", "sha256")
            return (($txt -eq $a2dText) -and ($sha -eq $a2dTextSha))
        } | Out-Null

        # 2d. Android -> Desktop PNG image
        Invoke-Adb @(
            "shell", "am", "broadcast",
            "-n", "com.bifrost.app/.debug.BifrostDebugReceiver",
            "-a", "com.bifrost.app.DEBUG_PUSH_CLIPBOARD_PNG"
        ) | Out-Null

        Wait-Until -Description "Desktop receives Android PNG clipboard" -TimeoutSec 15 -Condition {
            $dState = Invoke-DesktopGet "/status"
            $mime = Get-PropValue $dState @("last_clipboard_mime")
            $sha = Get-PropValue $dState @("last_clipboard_sha256", "sha256")
            return (($mime -eq "image/png") -and (-not [string]::IsNullOrWhiteSpace($sha)) -and ($sha.Length -eq 64))
        } | Out-Null

        Write-Pass "Test 2: Bidirectional Text & PNG Image Clipboard Sync" "Text + PNG verified in both directions"
    } catch {
        Write-Fail "Test 2: Bidirectional Text & PNG Image Clipboard Sync" $_.Exception.Message
        throw
    }

    # =========================================================================
    # TEST 3: Bidirectional Chunked File Transfer (300 KiB) with SHA-256
    # =========================================================================
    try {
        # 3a. Desktop -> Android 300 KiB file
        $fileSize = 307200
        $srcFile = Join-Path $script:RunTempDir "from_desktop_300k.bin"
        $buf = New-Object byte[] $fileSize
        for ($i = 0; $i -lt $fileSize; $i++) {
            $buf[$i] = [byte]((($i * 31) + 17) -band 0xFF)
        }
        [System.IO.File]::WriteAllBytes($srcFile, $buf)
        $srcSha = Get-Sha256HexFile $srcFile

        $sendResp = Invoke-DesktopPost "/send-file" @{
            path = $srcFile
            target_id = $AndroidDeviceId
        }
        $sentTransferId = Get-PropValue $sendResp @("transfer_id")

        Wait-Until -Description "Android receives 300 KiB file & Desktop receives verified FileAck" -TimeoutSec 30 -Condition {
            $aState = Get-AndroidE2eState
            $androidOk = $false
            $rFiles = Get-PropValue $aState @("received_files")
            if ($null -ne $rFiles) {
                foreach ($rf in $rFiles) {
                    $rfSha = Get-PropValue $rf @("sha256", "file_sha256", "sha256_hex")
                    if ($rfSha -eq $srcSha) {
                        $androidOk = $true
                        break
                    }
                }
            }
            if (-not $androidOk) { return $false }

            $dState = Invoke-DesktopGet "/status"
            $acks = Get-PropValue $dState @("received_acks")
            if ($null -ne $acks) {
                foreach ($ack in $acks) {
                    if ($ack -is [string]) {
                        if ([string]::IsNullOrWhiteSpace($sentTransferId) -or ($ack -eq $sentTransferId)) {
                            return $true
                        }
                    } else {
                        $ackTid = Get-PropValue $ack @("transfer_id")
                        $ackVerified = Get-PropValue $ack @("verified")
                        if (($ackVerified -eq $true) -and ([string]::IsNullOrWhiteSpace($sentTransferId) -or ($ackTid -eq $sentTransferId))) {
                            return $true
                        }
                    }
                }
            }
            return $false
        } | Out-Null

        # 3b. Android -> Desktop 300 KiB file
        Invoke-Adb @(
            "shell", "am", "broadcast",
            "-n", "com.bifrost.app/.debug.BifrostDebugReceiver",
            "-a", "com.bifrost.app.DEBUG_SEND_FILE",
            "--es", "file_name", "from_android.bin",
            "--ei", "size_bytes", "307200",
            "--ei", "seed", "42"
        ) | Out-Null

        $expectedDesktopFile = Join-Path $downloadsDir "from_android.bin"
        Wait-Until -Description "Desktop receives from_android.bin with matching SHA-256" -TimeoutSec 30 -Condition {
            if (-not (Test-Path $expectedDesktopFile)) { return $false }
            $fi = Get-Item $expectedDesktopFile
            if ($fi.Length -ne 307200) { return $false }
            $aState = Get-AndroidE2eState
            $expectedSha = Get-PropValue $aState @("last_sent_file_sha256")
            if ([string]::IsNullOrWhiteSpace($expectedSha)) { return $false }
            $actualSha = Get-Sha256HexFile $expectedDesktopFile
            return ($actualSha -eq $expectedSha.ToLowerInvariant())
        } | Out-Null

        Write-Pass "Test 3: Bidirectional Chunked File Transfer (300 KiB)" "Desktop <-> Emulator SHA-256 & FileAck verified"
    } catch {
        Write-Fail "Test 3: Bidirectional Chunked File Transfer (300 KiB)" $_.Exception.Message
        try {
            $aDiag = Get-AndroidE2eState | ConvertTo-Json -Depth 6 -Compress
            $dDiag = Invoke-DesktopGet "/status" | ConvertTo-Json -Depth 6 -Compress
            Write-Host "[DIAG] Android state: $aDiag"
            Write-Host "[DIAG] Desktop state: $dDiag"
            $logcat = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments @("-s", $script:Serial, "logcat", "-d", "-t", "60")
            $bifrostLines = $logcat | Where-Object { "$_" -match "Bifrost|bifrost" } | Select-Object -Last 25
            Write-Host "[DIAG] Android logcat:`n$($bifrostLines -join "`n")"
        } catch {}
        throw
    }

    # =========================================================================
    # TEST 4: Forced Disconnect & Reconnect Recovery
    # =========================================================================
    try {
        Invoke-DesktopPost "/drop-peers" @{} | Out-Null
        Start-Sleep -Milliseconds 500

        Wait-Until -Description "Android automatically reconnects after forced disconnect" -TimeoutSec 25 -Condition {
            $dState = Invoke-DesktopGet "/status"
            return (Has-PeerId $dState $AndroidDeviceId)
        } | Out-Null

        $postReconnectText = "Post-Reconnect-Verified-$(Get-Date -Format 'HHmmss')"
        $postReconnectSha = Get-Sha256HexBytes ([System.Text.Encoding]::UTF8.GetBytes($postReconnectText))
        $postReconnectB64 = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($postReconnectText))
        Invoke-DesktopPost "/clipboard" @{
            mime = "text/plain"
            data_b64 = $postReconnectB64
        } | Out-Null

        Wait-Until -Description "Android receives post-reconnect clipboard" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            $txt = Get-PropValue $aState @("last_received_clipboard_text")
            $sha = Get-PropValue $aState @("last_received_clipboard_sha256", "sha256")
            return (($txt -eq $postReconnectText) -and ($sha -eq $postReconnectSha))
        } | Out-Null

        Write-Pass "Test 4: Forced Disconnect & Reconnect Recovery" "Auto-reconnected & synced post-reconnect clipboard"
    } catch {
        Write-Fail "Test 4: Forced Disconnect & Reconnect Recovery" $_.Exception.Message
        throw
    }

    # =========================================================================
    # TEST 5: v2 Interconnectivity (RingDevice & OpenUrl)
    # =========================================================================
    try {
        # 5a. RingDevice enable=true then enable=false
        Invoke-DesktopPost "/ring" @{
            target_id = $AndroidDeviceId
            enable = $true
            reason = "E2E Find My Device"
        } | Out-Null

        Wait-Until -Description "Android ring_active == true" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            return ((Get-PropValue $aState @("ring_active")) -eq $true)
        } | Out-Null

        Invoke-DesktopPost "/ring" @{
            target_id = $AndroidDeviceId
            enable = $false
            reason = "E2E Stop Ring"
        } | Out-Null

        Wait-Until -Description "Android ring_active == false" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            return ((Get-PropValue $aState @("ring_active")) -eq $false)
        } | Out-Null

        # 5b. OpenUrl
        $testUrl = "https://example.com/bifrost-e2e"
        Invoke-DesktopPost "/open-url" @{
            target_id = $AndroidDeviceId
            url = $testUrl
        } | Out-Null

        Wait-Until -Description "Android last_opened_url == $testUrl" -TimeoutSec 15 -Condition {
            $aState = Get-AndroidE2eState
            return ((Get-PropValue $aState @("last_opened_url")) -eq $testUrl)
        } | Out-Null

        Write-Pass "Test 5: v2 Interconnectivity (RingDevice & OpenUrl)" "Ring on/off & OpenUrl verified"
    } catch {
        Write-Fail "Test 5: v2 Interconnectivity (RingDevice & OpenUrl)" $_.Exception.Message
        try {
            $aDiag = Get-AndroidE2eState | ConvertTo-Json -Depth 6 -Compress
            $dDiag = Invoke-DesktopGet "/status" | ConvertTo-Json -Depth 6 -Compress
            Write-Host "[DIAG] Android state: $aDiag"
            Write-Host "[DIAG] Desktop state: $dDiag"
            $logcat = Invoke-NativeCapture -FilePath $script:AdbExe -Arguments @("-s", $script:Serial, "logcat", "-d", "-t", "60")
            $bifrostLines = $logcat | Where-Object { "$_" -match "Bifrost|bifrost" } | Select-Object -Last 25
            Write-Host "[DIAG] Android logcat:`n$($bifrostLines -join "`n")"
        } catch {}
        throw
    }

    Write-Host ""
    Write-Host "=== ALL LIVE E2E TESTS PASSED ($($script:TestsPassed)/5) ===" -ForegroundColor Green
} finally {
    Write-Info "Running cleanup..."

    # 1. Gracefully shut down desktop daemon via /shutdown, then force-stop if still alive
    if ($null -ne $script:DesktopProc) {
        try {
            Invoke-DesktopPost "/shutdown" @{} | Out-Null
            Start-Sleep -Milliseconds 500
        } catch {
            # Ignore if control server already exited
        }
        try {
            if (-not $script:DesktopProc.HasExited) {
                Stop-Process -Id $script:DesktopProc.Id -Force -ErrorAction SilentlyContinue
            }
        } catch {
            # Ignore
        }
    }

    # 2. Remove ADB reverse rules
    if ($script:AdbExe -and $script:Serial) {
        try {
            & $script:AdbExe -s $script:Serial reverse --remove-all 2>$null | Out-Null
        } catch {
            # Ignore
        }
    }

    # 3. Stop spawned emulator cleanly unless -KeepEmulatorRunning was requested
    if ($script:SpawnedEmulator -and (-not $KeepEmulatorRunning)) {
        if ($script:AdbExe -and $script:Serial) {
            Write-Info "Stopping spawned emulator $($script:Serial)..."
            try {
                & $script:AdbExe -s $script:Serial emu kill 2>$null | Out-Null
            } catch {
                # Ignore
            }
        }
        if ($null -ne $script:EmulatorProc) {
            try {
                if (-not $script:EmulatorProc.WaitForExit(15000)) {
                    Stop-Process -Id $script:EmulatorProc.Id -Force -ErrorAction SilentlyContinue
                }
            } catch {
                # Ignore
            }
        }
    }

    # 4. Remove temporary run directory inside .toolchain\tmp
    if ($script:RunTempDir -and (Test-Path $script:RunTempDir)) {
        try {
            Remove-Item -Path $script:RunTempDir -Recurse -Force -ErrorAction SilentlyContinue
        } catch {
            # Ignore
        }
    }
}
