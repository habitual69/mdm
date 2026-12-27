# mDm — Media Download Manager

<p align="center">
  <img src="mdm-app/icons/128x128.png" width="96" height="96" alt="mDm Logo">
</p>

<p align="center">
  <b>A fast, unified dual-engine media download manager for Linux, macOS & Windows.</b><br>
  Built with <b>Rust</b>, <b>egui</b>, <b>yt-dlp</b> (1,000+ streaming sites), and <b>aria2</b> (high-throughput multi-connection HTTP, BitTorrent & Magnet).
</p>

<p align="center">
  <a href="https://github.com/habitual69/mdm/releases"><img src="https://img.shields.io/github/v/release/habitual69/mdm?color=brightgreen&style=flat-square" alt="Latest Release"></a>
  <a href="https://github.com/habitual69/mdm/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/habitual69/mdm/ci.yml?branch=master&label=CI&style=flat-square" alt="CI Status"></a>
  <img src="https://img.shields.io/badge/Platform-Linux%20%7C%20macOS%20%7C%20Windows-blue?style=flat-square" alt="Platform">
  <img src="https://img.shields.io/badge/Rust-1.80%2B-orange?style=flat-square&logo=rust" alt="Rust">
  <img src="https://img.shields.io/badge/UI-egui-E8944A?style=flat-square" alt="egui">
  <img src="https://img.shields.io/badge/Engines-yt--dlp%20%7C%20aria2%20%7C%20ffmpeg-success?style=flat-square" alt="Engines">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-green?style=flat-square" alt="License"></a>
</p>

<p align="center">
  <b>Download:</b> <a href="https://habitual69.github.io/mdm">habitual69.github.io/mdm</a> &middot; Full story: <a href="https://www.arbindbuilds.com/blog/i-built-an-open-source-download-manager-in-rust-meet-mdm">arbindbuilds.com</a>
</p>

---

## Overview

**mDm** combines the extraction power of **yt-dlp** with the raw download throughput of **aria2** into a single, cohesive desktop experience and headless daemon. Whether you are downloading a single 4K video, grabbing an entire 200-song playlist with embedded album artwork, downloading large ISOs over 16 parallel connections, or managing torrents and magnet links, mDm handles it all seamlessly.

mDm operates as a standalone native desktop app (built with egui, no web view), a headless background daemon with an embedded Web UI and REST API, and integrates directly with your web browser via a companion Chromium extension.

---

## Screenshots

<div align="center">

### Home & Instant Link Addition
*Paste any URL to automatically detect format, stream quality, playlists, or direct file downloads.*
<br><br>
<img src="docs/screenshots/home.png" width="92%" alt="mDm Home View">

<br><br>

### Active Downloads & Real-Time Speed Activity
*Live bandwidth sparklines, multi-engine progress tracking, pause/resume, and category classification.*
<br><br>
<img src="docs/screenshots/downloads.png" width="92%" alt="mDm Downloads View">

<br><br>

### Settings & Customization
*Tailor appearance themes, accent colors, floating widget shapes, aria2 split counts, and media formats.*
<br><br>
<img src="docs/screenshots/settings.png" width="92%" alt="mDm Settings View">

<br><br>

### Desktop Floating Speed Widget
*Frameless, always-on-top, draggable desktop pill with live aggregate download/upload speeds.*
<br><br>
<img src="docs/screenshots/widget.png" alt="mDm Desktop Floating Speed Widget">

</div>

---

## Key Features

- **Unified Dual-Engine Download Core**:
  - **yt-dlp**: Download video & audio from over 1,000 websites (YouTube, Instagram, TikTok, Twitter/X, Twitch, SoundCloud, Vimeo, Reddit, Bilibili, etc.).
  - **aria2**: High-throughput multi-connection engine for direct files (HTTP/HTTPS/FTP), BitTorrent (`.torrent`), and Magnet URIs.
  - **Smart Acceleration & Fallback**: Offload stream chunks from yt-dlp to aria2 for up to 16 parallel connections, with automatic fallback to native yt-dlp downloader on network retry.

- **Window for Each Download**: Shows progress, speed, time left and the parts of the file with their connections. Set a speed limit for this download alone, or choose what happens when it is finished: open the file, show its folder, close mDm or turn off the computer. Hide the window in the tray and open it again from the tray menu or the list. Playlists open no windows; turn them off for all downloads in **Settings › General**.

- **Temporary Folder**: Unfinished files stay in a folder of their own and move to their place when they are complete. Removing a download also removes its half-finished file. Torrents that keep seeding are written to their place at once.

- **Queue Order**: Drag a waiting download to another place, or choose *Download next*.

- **Duplicate Warning**: mDm tells you when you already have a file and lets you open it or download a second copy.

- **Updates**: mDm looks for a new version once a day and shows what is new. It installs only after your click. The Windows installer, the portable ZIP and the AppImage are updated in place; other packages get a link to the download page. The check asks GitHub and sends nothing about you; turn it off in **Settings › General** or with `check_updates = false`.

- **Desktop Floating Speed Widgets**:
  - Frameless, always-on-top, draggable mini-widgets displaying live download/upload speeds and progress.
  - Eight switchable styles:
    - **Pill**: Ultra-sleek capsule (`[ ● ↓ 0 B/s ↑ 0 B/s | ———— 0% ✕ ]`).
    - **Card**: Compact dashboard card with title, speed graph, and active count.
    - **Minimalistic**: Clean, distraction-free speed badge.
    - **Graph**: Slim strip with the speed beside its curve of the last minute.
    - **Dashboard**: Large card with the speed, curve, active count and progress.
    - **Ring**: Round, with the progress running around the speed.
    - **Gauge**: Dial that measures the speed against the best of the last minute.
    - **Tower**: Narrow and upright, for the edge of the screen.
  - Double-click to restore main window; zero compositor shadow/ghosting artifacts.

- **Companion Browser Extension (Chromium)**:
  - Manifest V3 extension for Google Chrome, Microsoft Edge, Brave, and Chromium browsers.
  - **Download button on videos**: with a quality menu; it can be moved, closed, or switched off for a site.
  - Takes over file downloads of the browser. Files that need your login stay with the browser.
  - The toolbar window lists media found on the page and shows running downloads.
  - Right-click context menu integration to quickly download links, images, or media through mDm.

- **Interactive Playlist & Batch Inspector**:
  - Automatically recognizes media playlists when pasting a URL.
  - Fetches and displays all items with titles, authors, durations, and thumbnails.
  - Flexible controls: select all, custom range checkboxes, title search filter, and format selection (Video or Audio).

- **Rich Audio Extraction & Album Artwork**:
  - Extracts audio to high-bitrate **MP3**, **FLAC**, **M4A**, **Opus**, or **WAV**.
  - Automatically embeds universal JPEG front cover artwork and ID3v2 tags (`Title`, `Artist`, `Album`, `Track Number`) compatible with all media players and file managers (GNOME Files, Windows Explorer, macOS Finder).

- **Zero-Config Self-Healing Engine Setup**:
  - Built-in installer (`mdm setup` and runtime daemon auto-init) downloads required dependencies (`yt-dlp`, `aria2c`, `ffmpeg`, `ffprobe`) into user space with SHA-256 validation. No root or administrative privileges required.

- **Smart Category Sorting**:
  - Automatically routes completed files into organized subfolders:
    - `Videos/` (`.mp4`, `.mkv`, `.webm`, `.avi`, etc.)
    - `Audios/` (`.mp3`, `.flac`, `.m4a`, `.opus`, etc.)
    - `Compress/` (archives, packages and disk images: `.zip`, `.rar`, `.7z`, `.tar`, `.gz`, `.iso`, etc.)
    - `Documents/` (`.pdf`, `.doc`, `.docx`, `.xls`, `.md`, `.html`, etc.)
    - `Torrents/` (torrents and magnet links)
    - `Miscellaneous/` (everything else, such as `.exe` installers)
  - Files whose name only the server knows are sorted when they are finished.

- **System Tray & Live Speed Indicator**:
  - Native system tray icon on Ubuntu, Windows, and macOS.
  - Live upload and download speeds dynamically updated in the tray title and tooltip.

- **Embedded Web UI & REST API**:
  - Embedded web UI on `http://127.0.0.1:5757`, for this computer only unless you [open it to your network](#access-and-security).
  - Complete REST API and real-time WebSocket event stream (`/api/events`) for automation and scripting.

---

## Platform Support

| Platform | Architecture | Supported Formats | Requirements | Notes |
| :--- | :---: | :--- | :--- | :--- |
| **Windows 10 / 11** | `x86_64` | • NSIS Installer (`.exe`)<br>• Portable Archive (`.zip`)<br>• Standalone CLI (`.exe`) | A graphics driver with DirectX 12, Vulkan or OpenGL | Full system tray, floating speed widget, Start menu shortcuts, uninstaller |
| **macOS 11+** | `arm64` (Apple Silicon) | • Disk Image (`.dmg`)<br>• Standalone CLI (`.tar.gz`) | macOS 11 or later | Native tray, floating speed widget. Unsigned build — first launch: right-click the app → Open |
| **Ubuntu / Debian / Mint / Pop!_OS** | `x86_64` | • Debian Package (`.deb`)<br>• Universal AppImage (`.AppImage`)<br>• Standalone CLI (`.tar.gz`) | A graphics driver with Vulkan or OpenGL | Native AppIndicator tray integration, desktop entry, auto-mime routing |
| **Fedora / RHEL / Arch / Generic Linux** | `x86_64` | • Universal AppImage (`.AppImage`)<br>• Standalone Binaries (`.tar.gz`) | Standard glibc, FUSE (for AppImage) | Runs standalone on any modern Linux desktop environment (GNOME, KDE, XFCE) |
| **Browser Extension** | Cross-platform | • Chromium Manifest V3 (`.zip`) | Chrome, Edge, Brave, Vivaldi, Opera | Unpacked developer mode loading with 1-click page media interception |
| **Web / Headless Daemon** | Any | • Web Dashboard (`http://localhost:5757`) | Any modern browser | Local by default; LAN access is [opt-in](#access-and-security) |

---

## Installation & Downloads

Download the latest release for your platform from the **[GitHub Releases](https://github.com/habitual69/mdm/releases)** page.

### Windows

#### Option 1: Self-Contained Installer (Recommended)
1. Download `mDm_Setup_<version>_x64.exe`.
2. Run the installer. It will:
   - Install the application into `%LOCALAPPDATA%\Programs\mDm Media Download Manager`.
   - Bundle all required engines (`yt-dlp`, `aria2c`, `ffmpeg`, `ffprobe`).
   - Create Start Menu and Desktop shortcuts.
   - Provide an optional uninstaller in Windows Add/Remove Programs.

#### Option 2: Portable ZIP
1. Download `mDm_Portable_<version>_x64.zip`.
2. Extract the archive to any folder.
3. Launch `mDm Media Download Manager.exe`.

#### Option 3: Standalone CLI
1. Download `mdm-cli-<version>-windows-x64.zip`.
2. Extract `mdm.exe` and add it to your system `PATH`.

---

### macOS (Apple Silicon)

#### Option 1: Disk Image (.dmg)
1. Download `mDm Media Download Manager_<version>_aarch64.dmg`.
2. Open the .dmg and drag mDm into Applications.
3. First launch: right-click the app and choose **Open**. The build is unsigned, so macOS Gatekeeper blocks a plain double-click the first time.

#### Option 2: Standalone CLI
1. Download `mdm-cli-<version>-macos-aarch64.tar.gz`.
2. Extract it and move `mdm` somewhere on your `PATH` (e.g. `/usr/local/bin`).

---

### Linux

#### Option 1: Debian / Ubuntu Package (.deb)
```bash
# Download and install the .deb package
sudo dpkg -i "mDm Media Download Manager_<version>_amd64.deb"

# Or install with apt to automatically resolve any system dependencies
sudo apt-get install ./"mDm Media Download Manager_<version>_amd64.deb"
```

#### Option 2: Universal AppImage
```bash
# Make the AppImage executable and launch
chmod +x "mDm Media Download Manager_<version>_amd64.AppImage"
./"mDm Media Download Manager_<version>_amd64.AppImage"
```

#### Option 3: Standalone Tarball (CLI / Desktop)
```bash
# Extract CLI binary into your local bin path
tar -xzf "mdm-<version>-linux-x86_64.tar.gz"
mkdir -p ~/.local/bin
mv mdm ~/.local/bin/

# Ensure dependencies are downloaded
mdm setup
```

---

### Browser Extension (Chrome / Edge / Brave)

1. Download `mdm-browser-extension.zip` from [Releases](https://github.com/habitual69/mdm/releases) (or find it in your installed mDm folder under `extension/`).
2. Extract the ZIP into a local folder.
3. In Chrome/Brave/Edge, navigate to `chrome://extensions/` (or `edge://extensions/`).
4. Enable **Developer mode** (toggle in the top-right corner).
5. Click **Load unpacked** and select the extracted `extension` directory.
6. The mDm icon will appear in your browser toolbar, and video links will automatically display the floating download bar.

---

## Quick Start (CLI)

The `mdm` CLI can be run alongside the desktop app or as a standalone headless service:

```bash
# Setup and verify all dependencies (yt-dlp, aria2c, ffmpeg)
mdm setup

# Force reinstall or update a specific engine
mdm setup --force --only yt-dlp

# Download a video from YouTube, Twitter/X, TikTok, or 1000+ sites
mdm add "https://www.youtube.com/watch?v=dQw4w9WgXcQ"

# Download in audio-only mode (extracts to MP3 with album artwork)
mdm add "https://www.youtube.com/watch?v=dQw4w9WgXcQ" -k audio

# Download a direct file or ISO over multi-connection aria2
mdm add "https://releases.ubuntu.com/24.04/ubuntu-24.04-desktop-amd64.iso"

# Download a BitTorrent file or Magnet link
mdm add "magnet:?xt=urn:btih:..."

# Put a waiting download first (the ID is shown by `mdm ls`)
mdm next <id>

# List queue status and live progress (interactive watch mode)
mdm ls --watch

# Start the headless daemon manually
mdm daemon
```

### CLI Command Reference

| Command | Arguments / Flags | Description |
| :--- | :--- | :--- |
| `mdm setup` | `[--force] [--only <engine>]` | Verify and download required binaries into user space (`~/.local/share/mdm/bin` or `%APPDATA%\mdm\bin`). |
| `mdm add <url...>` | `[-f, --format <fmt>] [-k, --kind <kind>] [-o, --out <dir>] [--again]` | Queue one or more URLs for download. Auto-detects video vs direct vs torrent. Skips what you already have, unless you add `--again`. |
| `mdm next <id>` | — | Start this waiting download before all others. |
| `mdm ls` | `[--watch]` | Display active and queued jobs. Use `--watch` for real-time console updates. |
| `mdm daemon` | — | Run the HTTP REST and WebSocket daemon server on `127.0.0.1:5757` in foreground. |
| `mdm --help` | — | Show help information and options. |

---

## Configuration

Configuration is stored in:
- **Linux**: `~/.local/share/mdm/config.toml`
- **Windows**: `%APPDATA%\mdm\config.toml`

Set the environment variable `MDM_DATA_DIR` to keep the configuration, the queue and the engines in another folder. A `config.toml` that cannot be read is renamed to `config.toml.invalid` and the defaults are used.

Settings can be edited directly or modified on-the-fly via the Settings tab in the UI or via REST API:

```toml
# Storage & Queue
output_dir = "~/Downloads/mdm"        # Default download directory
# temp_dir = "D:/Temp"              # Unfinished files; without it "Temp" in output_dir
max_concurrent = 4                  # Maximum concurrent downloads
max_retries = 3                     # Retry attempts on network errors
speed_limit = ""                    # Global bandwidth cap (e.g. "5M", "500K")
proxy = ""                          # HTTP / SOCKS5 proxy URL

# Appearance & Desktop Widgets
theme = "dark"                      # "dark" | "light" | "system"
accent_color = "#e8934a"            # Primary accent color (Hex)
widget_shape = "pill"               # pill, card, minimalistic, graph, dashboard, ring, gauge or tower

# Desktop App
autostart = false                   # Launch at login (Linux & Windows, starts in tray)
progress_window = true              # A window for each new download
notifications_enabled = true        # Native OS notifications on finish/failure
notification_sound = true           # Chime for finished/failed downloads
check_updates = true                # Ask GitHub once a day for a new version of mDm

# aria2 Multi-Connection Tuning
aria2_connections = 8               # Connections per server (1-16)
aria2_splits = 8                    # Split file into N chunks
aria2_offload = true                # Offload yt-dlp stream chunks to aria2
aria2_fallback = true               # Fallback to yt-dlp native if aria2 chunking fails

# Media & yt-dlp Settings
ytdlp_audio_format = "mp3"          # "mp3" | "flac" | "m4a" | "opus" | "wav"
embed_metadata = true               # Embed ID3 tags & chapter markers
embed_thumbnail = true              # Embed front cover album art in audio files
ytdlp_no_check_certificates = false # true accepts invalid TLS certificates (unsafe)

# Server
api_addr = "127.0.0.1:5757"         # Read at startup
```

---

## REST API & WebSocket Events

The embedded server exposes a full REST API on `http://127.0.0.1:5757`.

### Access and security

Every request except `GET /api/health` and `GET /api/pair` needs the access token. mDm creates it at the first start in the file `api.token` in its data folder (`%APPDATA%\mdm` on Windows, `~/.local/share/mdm` on Linux):

```bash
curl -H "Authorization: Bearer $(cat ~/.local/share/mdm/api.token)" http://127.0.0.1:5757/api/jobs
```

- The web UI, the CLI and the browser extension get the token by themselves on this computer. Web pages from other sites are refused.
- WebSocket clients send it as the second subprotocol: `["mdm", "<token>"]`.
- To reach mDm from other devices, set `api_addr = "0.0.0.0:5757"` and restart. The token is then no longer handed out: the web UI asks for it once, and the extension has a field for it in its settings. The connection is not encrypted, so do this only on a network you trust.
- Delete `api.token` and restart mDm to get a new token.

### Endpoints


| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/health` | Status and version (no token needed) |
| `GET` | `/api/pair` | Token for browser extensions on this computer |
| `GET` | `/api/jobs` | Retrieve all jobs (`?state=running`, `?limit=50&offset=100`) |
| `POST` | `/api/jobs` | Submit a new download job (`{"url": "...", "kind": "video", "paused": false}`). With `"check_duplicate": true` it answers `409` and the known job in `duplicate` when you already have it; otherwise a second copy gets a name of its own |
| `POST` | `/api/jobs/batch` | Submit several jobs; answers `added`, the `errors` of refused ones and in `duplicates` the numbers of those left out by `check_duplicate` |
| `POST` | `/api/jobs/{id}/move` | Move a waiting download: `{"first": true}`, `{"before": "<id>"}`, or `{}` for the end |
| `POST` | `/api/jobs/{id}/pause` | Pause an active download |
| `POST` | `/api/jobs/{id}/resume` | Resume a paused download |
| `DELETE` | `/api/jobs/{id}` | Cancel and remove a job from queue |
| `POST` | `/api/playlist-info` | Extract metadata and item list for a playlist URL |
| `GET` | `/api/app/update` | Newest version of mDm and its notes (`?refresh=true` asks GitHub again) |
| `GET` | `/api/config` | Fetch current runtime configuration |
| `PUT` | `/api/config` | Update configuration settings |
| `GET` | `/api/events` | Real-time WebSocket event stream (`job_created`, `job_progress`, `job_completed`) |
| `POST` | `/api/window/{action}` | Control desktop window (`show`, `minimize`, `maximize`, `close`, `toggle-floating`) |
| `POST` | `/api/shutdown` | Stop the headless daemon |

---

## Project Structure & Architecture

```
mdm/
├── .github/workflows/     # CI/CD pipelines (Continuous Integration & Release publication)
├── crates/
│   ├── mdm-core/          # SQLite queue database, job models, configuration manager
│   ├── mdm-engine-ytdlp/  # yt-dlp driver, progress parser, playlist extractor, ID3 tagger
│   ├── mdm-engine-aria2/  # aria2 JSON-RPC daemon client, BitTorrent & multi-connection manager
│   ├── mdm-bins/          # Cross-platform dependency installer (SHA-256 verified)
│   ├── mdm-server/        # Axum HTTP REST server, WebSocket broadcaster, embedded Web UI
│   └── mdm-cli/           # Command-line interface (`mdm setup`, `mdm add`, `mdm ls`)
├── mdm-app/               # Native desktop app (egui): windows, system tray, floating speed widget
├── extension/             # Companion Chromium extension (video button, link capture)
├── tests/js/              # Tests of the extension and the web UI (node --test)
├── scripts/               # Packaging for Windows, Linux and macOS
└── docs/                  # Application screenshots and documentation assets
```

---

## Building from Source

### Prerequisites

- **Rust toolchain** (1.95+): [rustup.rs](https://rustup.rs/)
- **Node.js** (v22+): Only for the JavaScript tests
- **Linux Packages** (Ubuntu / Debian):
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    build-essential \
    pkg-config
  ```

### Build Instructions

```bash
# 1. Clone the repository
git clone https://github.com/habitual69/mdm.git
cd mdm

# 2. Run the tests (Node.js 22+ for the second line)
cargo test --workspace
node --test "tests/js/*.test.mjs"

# 3. Build release CLI binary
cargo build --release -p mdm-cli
# Result: target/release/mdm (or mdm.exe)

# 4. Run the desktop application
cargo run -p mdm-app

# 5. Build the Linux packages: .deb, and .AppImage if APPIMAGETOOL names that program
bash scripts/package-linux.sh
# Result: dist/

# 6. Build the macOS disk image (.dmg), on a Mac
bash scripts/package-macos.sh
# Result: dist/
```

### Windows Packaging

To package the self-contained Windows NSIS installer and portable ZIP distribution:

```powershell
# Compile release binaries, fetch the verified engines and package both
.\scripts\package-windows.ps1

# Result:
# dist\mDm_Setup_<version>_x64.exe
# dist\mDm_Portable_<version>_x64.zip
```

---

## CI/CD Automation

mDm uses GitHub Actions for continuous integration and automated releases:

- **Continuous Integration (`ci.yml`)**: Runs on every push and pull request on Linux, Windows and macOS: lints, Rust and JavaScript tests, and a check for vulnerable dependencies.
- **Automated Releases (`release.yml`)**: Triggered whenever a version tag (`v*`) is pushed (it must match the version in `Cargo.toml`) or manually via GitHub `workflow_dispatch`. Automatically compiles:
  - Linux `.deb` installer and universal `.AppImage`
  - Linux standalone CLI and desktop archives (`.tar.gz`)
  - Windows self-contained NSIS installer (`.exe`)
  - Windows portable ZIP archive (`.zip`)
  - Windows CLI archive (`.zip`)
  - macOS disk image (`.dmg`, Apple Silicon)
  - macOS standalone CLI archive (`.tar.gz`)
  - Companion browser extension package (`.zip`)
  - Cryptographic checksum manifest (`SHA256SUMS.txt`)
  - GitHub Release with auto-generated release notes

---

## License

This project is licensed under the **[MIT License](LICENSE)**.

---

<p align="center">
  <b>mDm — Media Download Manager</b> • Crafted with Rust and egui
</p>
