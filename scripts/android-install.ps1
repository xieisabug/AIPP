# Build Android APK (aarch64 debug by default) and install via adb
# Parse $args manually so both `pnpm run android:install -Device ...` and
# `pnpm run android:install -- -Device ...` (where pnpm forwards "--") work.
$Device = ""
$Target = "aarch64"
$Release = $false
$SkipBuild = $false
$NoLaunch = $false
$allowedTargets = @("aarch64", "armv7", "i686", "x86_64")

for ($i = 0; $i -lt $args.Count; $i++) {
    $arg = [string]$args[$i]
    if ($arg -eq "--") { continue }
    switch -Regex ($arg) {
        '^--?(device|d)$' {
            if ($i + 1 -ge $args.Count) { throw "Missing value for $arg" }
            $i++
            $Device = [string]$args[$i]
        }
        '^--?(target|t)$' {
            if ($i + 1 -ge $args.Count) { throw "Missing value for $arg" }
            $i++
            $Target = [string]$args[$i]
        }
        '^--?release$' { $Release = $true }
        '^--?(skip-?build)$' { $SkipBuild = $true }
        '^--?(no-?launch)$' { $NoLaunch = $true }
        '^--?(help|h)$' {
            Write-Host "Usage: pnpm run android:install [device] [-Device <id>] [-Target aarch64|armv7|i686|x86_64] [-Release] [-SkipBuild] [-NoLaunch]"
            exit 0
        }
        '^-' { throw "Unknown option: $arg" }
        default {
            if (-not $Device) {
                $Device = $arg
            } else {
                throw "Unexpected positional argument: $arg"
            }
        }
    }
}

if ($allowedTargets -notcontains $Target) {
    throw "Invalid target '$Target'. Allowed: $($allowedTargets -join ', ')"
}

$ErrorActionPreference = "Stop"
$OutputEncoding = [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

# 1. Prefer JDK 17 (aligned with scripts/android-dev.ps1)
$androidJdk = $env:AIPP_ANDROID_JAVA_HOME
if (-not $androidJdk) {
    $jdkCandidates = @($env:JAVA_HOME) + @(
        Get-ChildItem -LiteralPath (Join-Path $env:USERPROFILE ".jdks") -Directory -ErrorAction SilentlyContinue |
            Select-Object -ExpandProperty FullName
    )
    $androidJdk = $jdkCandidates | Where-Object {
        $_ -and (Test-Path (Join-Path $_ "release")) -and
        (Select-String -LiteralPath (Join-Path $_ "release") -Pattern '^JAVA_VERSION="17[.\"]' -Quiet)
    } | Select-Object -First 1
}
if ($androidJdk) {
    if (-not (Test-Path (Join-Path $androidJdk "bin/java.exe"))) {
        throw "Invalid Android JDK directory: $androidJdk"
    }
    $env:JAVA_HOME = $androidJdk
    Write-Host "Android JAVA_HOME: $androidJdk" -ForegroundColor Cyan
} else {
    Write-Warning "JDK 17 not found; using current JAVA_HOME=$env:JAVA_HOME"
}

# 2. Locate adb
$adbCandidates = @()
if ($env:ANDROID_HOME) {
    $adbCandidates += (Join-Path $env:ANDROID_HOME "platform-tools/adb.exe")
}
if ($env:LOCALAPPDATA) {
    $adbCandidates += (Join-Path $env:LOCALAPPDATA "Android/Sdk/platform-tools/adb.exe")
}
$adb = $adbCandidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $adb) {
    $adbCmd = Get-Command adb -ErrorAction SilentlyContinue
    if ($adbCmd) { $adb = $adbCmd.Source }
}
if (-not $adb) {
    throw "adb.exe not found. Please check ANDROID_HOME or Android SDK platform-tools."
}

# 3. Select connected Android device
$deviceLines = @(& $adb devices -l)
if ($LASTEXITCODE -ne 0) {
    throw "Unable to enumerate Android devices with adb."
}
$devices = @(foreach ($line in $deviceLines) {
    if ($line -match '^(\S+)\s+device\s+(.*)$') {
        $serial = $Matches[1]
        $meta = $Matches[2]
        $model = if ($meta -match '\bmodel:(\S+)') { $Matches[1] } else { $serial }
        [PSCustomObject]@{ Serial = $serial; Model = $model }
    }
})
if ($devices.Count -eq 0) {
    throw "No authorized Android device connected. Connect a device with USB debugging enabled."
}

$selectedDevice = $null
$wanted = if ($Device) { $Device } elseif ($env:ANDROID_SERIAL) { $env:ANDROID_SERIAL } else { "" }
if ($wanted) {
    $matched = @($devices | Where-Object { $_.Serial -eq $wanted -or $_.Model -eq $wanted })
    if ($matched.Count -ne 1) {
        $available = ($devices | ForEach-Object { "$($_.Model) ($($_.Serial))" }) -join ", "
        throw "Device '$wanted' did not match uniquely. Available: $available"
    }
    $selectedDevice = $matched[0]
} elseif ($devices.Count -eq 1) {
    $selectedDevice = $devices[0]
} else {
    Write-Host "Select Android device:" -ForegroundColor Yellow
    for ($i = 0; $i -lt $devices.Count; $i++) {
        Write-Host "[$($i + 1)] $($devices[$i].Model) ($($devices[$i].Serial))"
    }
    $choice = 0
    $answer = Read-Host "Device number"
    if (-not [int]::TryParse($answer, [ref]$choice) -or $choice -lt 1 -or $choice -gt $devices.Count) {
        throw "Invalid device selection."
    }
    $selectedDevice = $devices[$choice - 1]
}
Write-Host "Target device: $($selectedDevice.Model) ($($selectedDevice.Serial))" -ForegroundColor Cyan

# 4. Build APK
$stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
if (-not $SkipBuild) {
    $buildArgs = @("run", "tauri", "android", "build", "--apk", "--target", $Target)
    if (-not $Release) {
        $buildArgs += "--debug"
    }
    Write-Host "Building APK: pnpm $($buildArgs -join ' ')" -ForegroundColor Yellow
    & pnpm @buildArgs
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

# 5. Locate built APK
$apkRoot = Join-Path $repoRoot "src-tauri/gen/android/app/build/outputs/apk"
$variant = if ($Release) { "release" } else { "debug" }
$apkCandidates = @(
    (Join-Path $apkRoot "universal/$variant/app-universal-$variant.apk"),
    (Join-Path $apkRoot "universal/$variant/app-universal-$variant-unsigned.apk")
)
$apkPath = $apkCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $apkPath -and (Test-Path $apkRoot)) {
    $apkPath = Get-ChildItem -LiteralPath $apkRoot -Recurse -Filter "*-$variant*.apk" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1 -ExpandProperty FullName
}
if (-not $apkPath) {
    throw "No $variant APK found under $apkRoot."
}

# 6. Install APK
Write-Host "Installing APK: $apkPath" -ForegroundColor Yellow
& $adb -s $selectedDevice.Serial install -r $apkPath
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

# 7. Launch app (do not pass -W, which hangs indefinitely when the device screen is locked/off)
if (-not $NoLaunch) {
    Write-Host "Launching AIPP..." -ForegroundColor Green
    & $adb -s $selectedDevice.Serial shell am start -n com.xieisabug.aipp/.MainActivity | Out-Null
}

$stopwatch.Stop()
Write-Host ("Done in {0:mm\:ss}" -f $stopwatch.Elapsed) -ForegroundColor Green
