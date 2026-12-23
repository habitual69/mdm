<#
.SYNOPSIS
    Packages mDm for Windows: portable ZIP and NSIS installer.
.DESCRIPTION
    1. Builds the desktop app and the CLI (unless -SkipBuild).
    2. Stages them in dist\package with the engines (yt-dlp, aria2c, ffmpeg,
       ffprobe) and the browser extension.
    3. Creates the ZIP and the installer.
    Anything missing or unverifiable stops the script.
.PARAMETER SkipBuild
    Use the executables already in target\release.
.PARAMETER Clean
    Empty dist first.
.PARAMETER EngineDir
    Take the engines from this folder instead of downloading them. They are not
    verified; meant for offline test builds.
#>

param(
    [switch]$SkipBuild,
    [switch]$Clean,
    [string]$EngineDir
)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent $PSScriptRoot
$DistDir = Join-Path $RootDir "dist"
$PackageDir = Join-Path $DistDir "package"
$PackageBinDir = Join-Path $PackageDir "bin"
$ReleaseDir = Join-Path $RootDir "target\release"

function Write-Step([string]$Text) { Write-Host $Text -ForegroundColor Yellow }

function Copy-Required([string]$Source, [string]$Destination) {
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) { throw "missing file: $Source" }
    Copy-Item -LiteralPath $Source -Destination $Destination -Force
    Write-Host "  -> $(Split-Path -Leaf $Destination)" -ForegroundColor Green
}

# The one place the version is written down.
$CargoToml = Get-Content -Raw (Join-Path $RootDir "Cargo.toml")
if ($CargoToml -notmatch '(?m)^version = "([^"]+)"') { throw "no version in Cargo.toml" }
$Version = $Matches[1]
Write-Host "Packaging mDm $Version for Windows" -ForegroundColor Cyan

Write-Step "[1/5] Building..."
if (-not $SkipBuild) {
    Push-Location $RootDir
    try {
        cargo build --release --locked -p mdm-cli -p mdm-app
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

Write-Step "[2/5] Staging the application..."
# Always from scratch: leftovers of an earlier run must not be shipped.
$Old = if ($Clean) { $DistDir } else { $PackageDir }
if (Test-Path $Old) { Remove-Item -Recurse -Force $Old }
New-Item -ItemType Directory -Force -Path $PackageBinDir | Out-Null

Copy-Required (Join-Path $ReleaseDir "mdm-app.exe") (Join-Path $PackageDir "mDm Media Download Manager.exe")
Copy-Required (Join-Path $ReleaseDir "mdm.exe") (Join-Path $PackageBinDir "mdm.exe")
Copy-Required (Join-Path $RootDir "mdm-app\icons\icon.ico") (Join-Path $PackageDir "app-icon.ico")
Copy-Item -Path (Join-Path $RootDir "extension") -Destination $PackageDir -Recurse
Copy-Required (Join-Path $RootDir "extension\manifest.json") (Join-Path $PackageDir "extension\manifest.json")

Write-Step "[3/5] Staging the engines..."
$Engines = "yt-dlp.exe", "aria2c.exe", "ffmpeg.exe", "ffprobe.exe"
if ($EngineDir) {
    Write-Host "  Engines from $EngineDir are NOT verified. Do not publish this build." -ForegroundColor Red
    foreach ($name in $Engines) { Copy-Required (Join-Path $EngineDir $name) (Join-Path $PackageBinDir $name) }
} else {
    # The CLI installs next to itself and checks every SHA-256. An empty data
    # folder keeps the settings of whoever runs this script out of it.
    $DataDir = Join-Path ([IO.Path]::GetTempPath()) ("mdm-package-" + [guid]::NewGuid())
    $OldDataDir = $env:MDM_DATA_DIR
    $env:MDM_DATA_DIR = $DataDir
    try {
        & (Join-Path $PackageBinDir "mdm.exe") setup --force
        if ($LASTEXITCODE -ne 0) { throw "mdm setup failed ($LASTEXITCODE)" }
    } finally {
        $env:MDM_DATA_DIR = $OldDataDir
        Remove-Item -Recurse -Force $DataDir -ErrorAction SilentlyContinue
    }
    foreach ($name in $Engines) {
        if (-not (Test-Path (Join-Path $PackageBinDir $name))) { throw "mdm setup did not provide $name" }
    }
}

Write-Step "[4/5] Creating the portable ZIP..."
$ZipPath = Join-Path $DistDir "mDm_Portable_${Version}_x64.zip"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$PackageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal

Write-Step "[5/5] Compiling the installer..."
# The uninstaller deletes exactly what the installer wrote. The extension's
# files are listed here so that the list cannot fall behind.
$Lines = Get-ChildItem -Path (Join-Path $PackageDir "extension") -Recurse -File | ForEach-Object {
    'Delete "$INSTDIR' + $_.FullName.Substring($PackageDir.Length) + '"'
}
$UninstallList = Join-Path $DistDir "uninstall-extension.nsh"
[IO.File]::WriteAllLines($UninstallList, [string[]]$Lines)

$MakeNsis = @(
    (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source),
    "$env:LOCALAPPDATA\tauri\NSIS-3.13\makensis.exe",
    "${env:ProgramFiles}\NSIS\makensis.exe",
    "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $MakeNsis) { throw "makensis not found: install NSIS (choco install nsis -y)" }

# NSIS resolves relative paths from the working directory.
Push-Location $PSScriptRoot
try {
    & $MakeNsis /V2 "/DPRODUCT_VERSION=$Version" installer.nsi
    if ($LASTEXITCODE -ne 0) { throw "makensis failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
    Remove-Item -Force $UninstallList
}

foreach ($file in $ZipPath, (Join-Path $DistDir "mDm_Setup_${Version}_x64.exe")) {
    $item = Get-Item -LiteralPath $file
    Write-Host ("  -> {0} ({1:N1} MB)" -f $item.FullName, ($item.Length / 1MB)) -ForegroundColor Green
}
