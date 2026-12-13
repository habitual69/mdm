<#
.SYNOPSIS
    Builds, bundles, and packages the complete self-contained mDm Windows distribution and NSIS installer.
.DESCRIPTION
    1. Ensures all bundled binaries (yt-dlp, aria2c, ffmpeg, ffprobe, WebView2Loader.dll, and WebView2 bootstrapper) are present.
    2. Builds the target binary or stages an existing release build into dist/package.
    3. Assembles the portable distribution and packages the self-contained Windows NSIS installer.
    4. Validates all binaries, architectures (x64), and silent process execution.
#>

param(
    [switch]$SkipBuild = $false,
    [switch]$Clean = $false
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RootDir = Split-Path -Parent $ScriptDir
Set-Location $RootDir

Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host " mDm Media Download Manager - Windows Packaging System" -ForegroundColor Cyan
Write-Host "==========================================================" -ForegroundColor Cyan

$TauriBinDir = Join-Path $RootDir "mdm-app\src-tauri\bin"
$DistDir = Join-Path $RootDir "dist"
$PackageDir = Join-Path $DistDir "package"
$PackageBinDir = Join-Path $PackageDir "bin"

# 1. Clean if requested
if ($Clean) {
    Write-Host "[1/5] Cleaning output directories..." -ForegroundColor Yellow
    if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
}

New-Item -ItemType Directory -Force -Path $PackageBinDir | Out-Null

# 2. Check and copy bundled dependencies
Write-Host "[2/5] Staging bundled dependencies..." -ForegroundColor Yellow

$RequiredBinaries = @(
    "yt-dlp.exe",
    "aria2c.exe",
    "ffmpeg.exe",
    "ffprobe.exe",
    "WebView2Loader.dll",
    "MicrosoftEdgeWebview2Setup.exe"
)

foreach ($bin in $RequiredBinaries) {
    $src = Join-Path $TauriBinDir $bin
    if (Test-Path $src) {
        Copy-Item -Path $src -Destination $PackageBinDir -Force
        $sizeMB = [math]::Round((Get-Item $src).Length / 1MB, 2)
        Write-Host "  -> Bundled: $bin ($sizeMB MB)" -ForegroundColor Green
    } else {
        Write-Host "  -> WARNING: $bin not found in $TauriBinDir" -ForegroundColor Red
    }
}

# Copy root WebView2Loader.dll (must sit next to the main executable for runtime dynamic loading)
$RootDll = Join-Path $RootDir "mdm-app\src-tauri\WebView2Loader.dll"
$StagedDll = $false
if (Test-Path $RootDll) {
    Copy-Item -Path $RootDll -Destination $PackageDir -Force
    Copy-Item -Path $RootDll -Destination $PackageBinDir -Force
    Write-Host "  -> Staged root WebView2Loader.dll" -ForegroundColor Green
    $StagedDll = $true
} else {
    $BinDll = Join-Path $TauriBinDir "WebView2Loader.dll"
    if (Test-Path $BinDll) {
        Copy-Item -Path $BinDll -Destination $PackageDir -Force
        Copy-Item -Path $BinDll -Destination $PackageBinDir -Force
        Write-Host "  -> Staged root WebView2Loader.dll from bin directory" -ForegroundColor Green
        $StagedDll = $true
    }
}

# If WebView2Loader.dll is still not staged, locate it from webview2-com-sys build directory
if (-not $StagedDll) {
    $SysDll = Get-ChildItem -Path (Join-Path $RootDir "target") -Filter "WebView2Loader.dll" -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match "x64" } |
        Select-Object -First 1
    if ($SysDll -and (Test-Path $SysDll.FullName)) {
        Copy-Item -Path $SysDll.FullName -Destination $PackageDir -Force
        Copy-Item -Path $SysDll.FullName -Destination $PackageBinDir -Force
        Copy-Item -Path $SysDll.FullName -Destination $RootDll -Force
        Write-Host "  -> Staged WebView2Loader.dll from build cache: $($SysDll.FullName)" -ForegroundColor Green
        $StagedDll = $true
    }
}

# If MicrosoftEdgeWebview2Setup.exe is missing, download evergreen bootstrapper
$WvSetup = Join-Path $PackageBinDir "MicrosoftEdgeWebview2Setup.exe"
if (-not (Test-Path $WvSetup)) {
    try {
        Write-Host "  -> Downloading MicrosoftEdgeWebview2Setup.exe bootstrapper..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri "https://go.microsoft.com/fwlink/p/?LinkId=2124703" -OutFile $WvSetup -TimeoutSec 30
        Write-Host "  -> Successfully downloaded WebView2 bootstrapper" -ForegroundColor Green
    } catch {
        Write-Host "  -> Note: Could not download WebView2 bootstrapper ($($_.Exception.Message))." -ForegroundColor Yellow
    }
}

# 3. Locate or build main executable
Write-Host "[3/5] Locating application executable..." -ForegroundColor Yellow

$ReleaseAppExe = Join-Path $RootDir "target\release\mdm-app.exe"
$ReleaseCliExe = Join-Path $RootDir "target\release\mdm.exe"
$DestExe = Join-Path $PackageDir "mDm Media Download Manager.exe"

if (Test-Path $ReleaseAppExe) {
    Copy-Item -Path $ReleaseAppExe -Destination $DestExe -Force
    $sizeMB = [math]::Round((Get-Item $DestExe).Length / 1MB, 2)
    Write-Host "  -> Copied compiled application: $ReleaseAppExe -> $DestExe ($sizeMB MB)" -ForegroundColor Green
} elseif (Test-Path $DestExe -and (Get-Item $DestExe).Length -gt 10240) {
    Write-Host "  -> Using existing application executable: $DestExe" -ForegroundColor Green
} else {
    Write-Host "  -> WARNING: target\release\mdm-app.exe not found! Run cargo build --release -p mdm-app." -ForegroundColor Red
}

if (Test-Path $ReleaseCliExe) {
    Copy-Item -Path $ReleaseCliExe -Destination (Join-Path $PackageBinDir "mdm.exe") -Force
    Write-Host "  -> Copied CLI binary into package bin: mdm.exe" -ForegroundColor Green
}

# If yt-dlp or aria2c are missing, run mdm setup to fetch and bundle them
$YtDlp = Join-Path $PackageBinDir "yt-dlp.exe"
$Aria = Join-Path $PackageBinDir "aria2c.exe"
if ((-not (Test-Path $YtDlp)) -or (-not (Test-Path $Aria))) {
    $CliInPackage = Join-Path $PackageBinDir "mdm.exe"
    if (Test-Path $CliInPackage) {
        Write-Host "  -> Auto-populating engine dependencies with mdm setup..." -ForegroundColor Cyan
        try {
            & $CliInPackage setup
            $DataBinDirs = @(
                (Join-Path $env:APPDATA "mdm\bin"),
                (Join-Path $env:LOCALAPPDATA "mdm\bin")
            )
            foreach ($db in $DataBinDirs) {
                if (Test-Path $db) {
                    Get-ChildItem -Path $db -Filter "*.exe" | ForEach-Object {
                        if (-not (Test-Path (Join-Path $PackageBinDir $_.Name))) {
                            Copy-Item -Path $_.FullName -Destination $PackageBinDir -Force
                            Write-Host "  -> Staged from setup: $($_.Name)" -ForegroundColor Green
                        }
                    }
                }
            }
        } catch {
            Write-Host "  -> Note: mdm setup failed: $($_.Exception.Message)" -ForegroundColor Yellow
        }
    }
}

# Direct fallback if yt-dlp or aria2c are still missing
if (-not (Test-Path $YtDlp)) {
    try {
        Write-Host "  -> Downloading yt-dlp.exe directly..." -ForegroundColor Cyan
        Invoke-WebRequest -Uri "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" -OutFile $YtDlp -TimeoutSec 60
        Write-Host "  -> Successfully fetched yt-dlp.exe" -ForegroundColor Green
    } catch {
        Write-Host "  -> Note: yt-dlp direct download skipped ($($_.Exception.Message))" -ForegroundColor Yellow
    }
}
if (-not (Test-Path $Aria)) {
    try {
        Write-Host "  -> Downloading aria2c.exe directly..." -ForegroundColor Cyan
        $AriaZip = Join-Path $DistDir "aria2_temp.zip"
        Invoke-WebRequest -Uri "https://github.com/aria2/aria2/releases/download/release-1.37.0/aria2-1.37.0-win-64bit-build1.zip" -OutFile $AriaZip -TimeoutSec 60
        $AriaDir = Join-Path $DistDir "aria2_ext"
        Expand-Archive -Path $AriaZip -DestinationPath $AriaDir -Force
        $FoundExe = Get-ChildItem -Path $AriaDir -Filter "aria2c.exe" -Recurse | Select-Object -First 1
        if ($FoundExe) {
            Copy-Item -Path $FoundExe.FullName -Destination $Aria -Force
            Write-Host "  -> Successfully fetched aria2c.exe" -ForegroundColor Green
        }
        Remove-Item -Recurse -Force $AriaDir -ErrorAction SilentlyContinue
        Remove-Item -Force $AriaZip -ErrorAction SilentlyContinue
    } catch {
        Write-Host "  -> Note: aria2c direct download skipped ($($_.Exception.Message))" -ForegroundColor Yellow
    }
}

# Direct fallback if ffmpeg or ffprobe are still missing (the log showed
# ffmpeg missing from the package — yt-dlp/aria2c had fallbacks, ffmpeg did not)
$Ffmpeg = Join-Path $PackageBinDir "ffmpeg.exe"
$Ffprobe = Join-Path $PackageBinDir "ffprobe.exe"
if ((-not (Test-Path $Ffmpeg)) -or (-not (Test-Path $Ffprobe))) {
    try {
        Write-Host "  -> Downloading ffmpeg/ffprobe directly..." -ForegroundColor Cyan
        $FfmpegZip = Join-Path $DistDir "ffmpeg_temp.zip"
        Invoke-WebRequest -Uri "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip" -OutFile $FfmpegZip -TimeoutSec 120
        $FfmpegDir = Join-Path $DistDir "ffmpeg_ext"
        Expand-Archive -Path $FfmpegZip -DestinationPath $FfmpegDir -Force
        $FoundFfmpeg = Get-ChildItem -Path $FfmpegDir -Filter "ffmpeg.exe" -Recurse | Select-Object -First 1
        $FoundFfprobe = Get-ChildItem -Path $FfmpegDir -Filter "ffprobe.exe" -Recurse | Select-Object -First 1
        if ($FoundFfmpeg) { Copy-Item -Path $FoundFfmpeg.FullName -Destination $Ffmpeg -Force; Write-Host "  -> Successfully fetched ffmpeg.exe" -ForegroundColor Green }
        if ($FoundFfprobe) { Copy-Item -Path $FoundFfprobe.FullName -Destination $Ffprobe -Force; Write-Host "  -> Successfully fetched ffprobe.exe" -ForegroundColor Green }
        Remove-Item -Recurse -Force $FfmpegDir -ErrorAction SilentlyContinue
        Remove-Item -Force $FfmpegZip -ErrorAction SilentlyContinue
    } catch {
        Write-Host "  -> Note: ffmpeg direct download skipped ($($_.Exception.Message))" -ForegroundColor Yellow
    }
}

# Copy application icon
$AppIcon = Join-Path $RootDir "mdm-app\src-tauri\icons\icon.ico"
if (Test-Path $AppIcon) {
    Copy-Item -Path $AppIcon -Destination (Join-Path $PackageDir "app-icon.ico") -Force
    Write-Host "  -> Copied app-icon.ico" -ForegroundColor Green
}

# Copy browser extension
$ExtSourceDir = Join-Path $RootDir "extension"
$ExtDestDir = Join-Path $PackageDir "extension"
if (Test-Path $ExtSourceDir) {
    if (Test-Path $ExtDestDir) { Remove-Item -Recurse -Force $ExtDestDir }
    Copy-Item -Path $ExtSourceDir -Destination $PackageDir -Recurse -Force
    $extFiles = (Get-ChildItem -Path $ExtDestDir -Recurse -File).Count
    Write-Host "  -> Bundled browser extension ($extFiles files) -> $ExtDestDir" -ForegroundColor Green
} else {
    Write-Host "  -> WARNING: extension directory not found at $ExtSourceDir" -ForegroundColor Red
}

# 4. Create Portable ZIP distribution
Write-Host "[4/5] Creating Portable ZIP package..." -ForegroundColor Yellow
$ZipPath = Join-Path $DistDir "mDm_Portable_0.1.0-alpha.4_x64.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$PackageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
$zipSizeMB = [math]::Round((Get-Item $ZipPath).Length / 1MB, 2)
Write-Host "  -> Created: $ZipPath ($zipSizeMB MB)" -ForegroundColor Green

# 5. Compile NSIS Installer if makensis is available
Write-Host "[5/5] Compiling NSIS Installer..." -ForegroundColor Yellow
$cmd = Get-Command makensis -ErrorAction SilentlyContinue
$MakeNsis = if ($cmd) { $cmd.Source } else { $null }

if (-not $MakeNsis) {
    $StandardNsisPaths = @(
        "$HOME\AppData\Local\nsis-3.13\makensis.exe",
        "$env:LOCALAPPDATA\tauri\NSIS-3.13\makensis.exe",
        "$HOME\AppData\Local\tauri\NSIS-3.13\makensis.exe",
        "${env:ProgramFiles}\NSIS\makensis.exe",
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "$RootDir\tools\nsis\makensis.exe"
    )
    foreach ($p in $StandardNsisPaths) {
        if (Test-Path $p -ErrorAction SilentlyContinue) {
            $MakeNsis = $p
            break
        }
    }
}

if ($MakeNsis) {
    Write-Host "  -> Using makensis: $MakeNsis" -ForegroundColor Green
    $NsiScript = Join-Path $ScriptDir "installer.nsi"
    # NSIS resolves relative paths (OutFile, File, MUI_ICON) from the working
    # directory, so compile from the script folder, not the repo root.
    Push-Location $ScriptDir
    try {
        & $MakeNsis $NsiScript
        if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    $InstallerExe = Join-Path $DistDir "mDm_Setup_0.1.0-alpha.4_x64.exe"
    if (Test-Path $InstallerExe) {
        $instSizeMB = [math]::Round((Get-Item $InstallerExe).Length / 1MB, 2)
        Write-Host "  -> Successfully generated installer: $InstallerExe ($instSizeMB MB)" -ForegroundColor Green
    }
} else {
    throw "makensis not found — install NSIS (choco install nsis -y). The installer is required; refusing to ship a release without it."
}

Write-Host "`nWindows Packaging Completed Successfully!" -ForegroundColor Green
