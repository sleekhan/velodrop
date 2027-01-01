# VeloDrop

**English** | [한국어 (Korean)](README.ko.md)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: macOS · Windows · Linux](https://img.shields.io/badge/Platform-macOS%20·%20Windows%20·%20Linux-black.svg)](#installation)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-orange.svg)](https://www.rust-lang.org/)

**VeloDrop** is a fast, lightweight LAN file-transfer app for **macOS, Windows, and Linux**, written from scratch in **Rust**.

Devices on the same network discover each other automatically via **mDNS (Bonjour)** — no IP addresses to type. Transfers are confirmed by the receiver, verified with **SHA-256**, and work folder-deep. VeloDrop ships a native **SwiftUI GUI on macOS**, a standalone **Rust/egui GUI binary on Windows and Linux** (no .NET or any other runtime), a background daemon, and a CLI — plus **Finder and Windows Explorer right-click integration** on both desktop platforms.

---

## Key Features

- **Zero-Configuration Discovery (mDNS / Bonjour)**
  - Every running instance advertises a `_velodrop._tcp` service; peers appear automatically in the GUI device list and in `velodrop peers`.
  - Send by device name (`velodrop send <name|ip:port> <files...>`), by live mDNS resolution, or directly to an `ip:port`.
- **Native GUIs, Modern & Simple**
  - **macOS**: SwiftUI app (`apps/macos`) — drag & drop zone, device cards, one-tap send, settings sheet dialog.
  - **Windows / Linux**: a single standalone Rust/egui executable (`velodrop-gui`) — no .NET, no installed runtime, system libraries only.
  - Files can be pre-staged from the command line or the shell context menu.
- **Finder & Explorer Integration**
  - **macOS Finder Sync extension**: a "Send with VeloDrop" submenu in Finder's right-click menu with live peer list (built with Xcode, see `apps/macos/README.md`).
  - **Windows Explorer**: classic context-menu verb (`VeloDrop으로 전송`) registered per-user via `install-explorer-menu.ps1` — opens the GUI with the clicked file(s) pre-loaded (on Windows 11 it lives under "Show more options").
- **Safe, Encrypted & Resumable Transfers**
  - **End-to-end encryption (X25519 + ChaCha20-Poly1305)**: every transfer generates ephemeral X25519 keys for forward secrecy and encrypts all metadata, PINs, text, and file streams over AEAD (transparently backward-compatible with v1.0 peers).
  - **Resumable large-file transfers**: interrupted downloads are preserved as `.velodrop.part` staging files; retrying automatically negotiates the exact byte offset, verifies the full-file **SHA-256**, and atomically promotes to the final file.
  - Receiver approval for every transfer (GUI card, CLI prompt, or `velodrop approve`), with optional auto-accept on trusted networks.
  - Per-file **SHA-256** verification with per-file acknowledgement; duplicate names are uniquified instead of overwritten.
  - Path-traversal defense on received files (rejects `..`, absolute paths, and drive-qualified paths).
- **Text/Clipboard Sharing, Pairing PIN, History & Open Folder**
  - **Quick text & clipboard sharing**: send URLs, notes, or clipboard snippets directly from both GUIs or `velodrop send-text`, with preview in approval cards and one-click **Copy** in transfer history.
  - Optional pairing PIN: the receiver can require a PIN (Settings / `pairing_pin` config); senders present it via `--pin` or the GUI pin field, mismatches are rejected before any approval prompt.
  - Transfer history (send/receive) is recorded locally with per-entry **Open Folder** / **Copy**, and the current downloads folder can be opened from the main screen (or `velodrop open`).
  - Live progress everywhere: percent, byte counts, and transfer speed (CLI, daemon progress files, both GUIs).

- **CLI & Background Daemon**
  - `velodrop daemon start|stop|status`, `send [--pin PIN]`, `send-text [--pin PIN]`, `receive`, `peers`, `pending`, `approve|reject`, `open`, `config`, `update`, `shell-install|shell-uninstall`.
  - The daemon advertises/discovers via mDNS and publishes `peers.json` / `pending` / `progress` / `history.json` state files that both GUIs share.
- **Built-in Auto-Update (GitHub Releases)**
  - Checks for the latest release on startup (and on demand via the header button / `velodrop update --check`), verifies the download against the release `SHA256SUMS`, and installs it — atomic app-bundle swap on macOS, in-place executable replacement with relaunch on Windows/Linux.

- **Single-Executable Distribution**
  - Windows/Linux/macOS packages contain only standalone binaries (Windows GUI ~14 MB, CLI ~3 MB) — nothing else to install.

---

## Installation

### 1. Download a Release Package (Recommended)

From the [Releases](../../releases) page, download the package for your platform:

| Platform | File | Notes |
|---|---|---|
| Windows x64 | `velodrop-<version>-windows-x64.zip` | `velodrop.exe` + `velodrop-gui.exe` + Explorer-menu scripts |
| Linux x64 | `velodrop-<version>-linux-x64.tar.gz` | `velodrop` + `velodrop-gui` |
| macOS (Apple Silicon) | `velodrop-<version>-macos-arm64.dmg` | `VeloDrop.app` only (Apple Silicon, arm64; CLI bundled inside the app) |

- **macOS**: open the DMG and drag `VeloDrop.app` onto the `Applications` folder — that's the whole install. The CLI/daemon is bundled inside the app at `VeloDrop.app/Contents/Resources/velodrop`; optionally symlink it for terminal use:

  ```bash
  sudo ln -s /Applications/VeloDrop.app/Contents/Resources/velodrop /usr/local/bin/velodrop
  ``` This open-source build is ad-hoc signed (no notarization); if Gatekeeper blocks the first launch, right-click the app → **Open**, or run:

  ```bash
  xattr -cr /Applications/VeloDrop.app
  ```

- **Windows**: extract anywhere and run `velodrop-gui.exe`. If SmartScreen warns, choose **More info → Run anyway**. To add the Explorer right-click menu:

  ```powershell
  powershell -File install-explorer-menu.ps1
  ```

- **Linux**: extract and run `./velodrop-gui` (GUI needs an X11/Wayland session with OpenGL; the CLI works anywhere).

Opening the GUI starts the background daemon automatically, and nearby VeloDrop devices appear in the device list.

### 2. Quick Start (CLI)

```bash
velodrop daemon start                      # background receiver + mDNS discovery
velodrop peers                             # list nearby devices
velodrop send [--pin PIN] <device-name|ip:port> <file-or-folder...>
velodrop send-text [--pin PIN] <device-name|ip:port> "hello!"   # or `-` for stdin
velodrop pending                           # transfers waiting for approval
velodrop approve <id>                      # approve (or: reject <id>)
velodrop open                              # open the received-files folder
velodrop config --name "My Mac"            # settings (restart daemon to apply)
velodrop daemon stop
```

Received files land in `~/Downloads/VeloDrop/<sender-name>/` by default. All state lives in `~/.velodrop/` (override with `VELODROP_HOME`).

---

## Build from Source

Requirements: Rust (stable). Docker is optional (used for cross-platform packaging below).

```bash
# Run unit tests
cargo test

# Build CLI + GUI
cargo build --release                      # velodrop + velodrop-gui
```

### macOS GUI App (no Xcode needed for the app itself)

```bash
cd apps/macos
./build.sh                     # swiftc + cargo -> build/VeloDrop.app
./build.sh --install           # install to /Applications
```

The Finder Sync extension is an `.appex` and needs a full Xcode build — see [`apps/macos/README.md`](apps/macos/README.md).

### Distribution Packages (Docker cross-builds)

```bash
scripts/build-windows.sh                 # Windows x64 exes -> dist/windows-x64/
scripts/build-all-packages.sh            # windows + linux + macos archives -> dist/
scripts/build-all-packages.sh linux      # single platform: windows|linux|macos
```

Windows binaries are cross-compiled with mingw (`x86_64-pc-windows-gnu`), Linux amd64 binaries are built in a `--platform linux/amd64` container, and macOS app is built natively for Apple Silicon (arm64). Every package gets a `README.txt`, and `dist/SHA256SUMS` covers all archives. The Windows/Linux GUI is pure Rust — **no .NET anywhere**.

---

## Release Automation (GitHub Actions)

This repository includes two GitHub Actions workflows:

- **CI** ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)): Runs `cargo test` on macOS, Windows, and Linux runners for every push to `main` and every Pull Request.
- **Release** ([`.github/workflows/release.yml`](.github/workflows/release.yml)): Builds the Windows, Linux, and macOS (Apple Silicon) packages, generates `SHA256SUMS`, and publishes them to a GitHub Release.

### Publishing a New Release

```bash
git tag v1.0.0
git push origin v1.0.0
```

Pushing a `v*` tag automatically:
1. Builds `velodrop-<version>-windows-x64.zip` (Windows runner)
2. Builds `velodrop-<version>-linux-x64.tar.gz` (Linux runner)
3. Builds `velodrop-<version>-macos-arm64.dmg` (macOS runner, Apple Silicon/arm64)
4. Publishes a **GitHub Release** with all packages and `SHA256SUMS` attached.

> You can also build test packages manually without creating a tag via **Actions → Release → Run workflow**, specifying a **version** (e.g. `1.2.0`) in the input form — packages are then named `velodrop-<version>-*.zip/.tar.gz`. Checking **publish** additionally creates the `v<version>` tag and a GitHub Release. With the version input left empty, the Cargo.toml version is used.

---

## Project Structure

```text
.
├── .github/workflows/         # GitHub Actions CI & release workflows
├── apps/
│   ├── macos/                 # SwiftUI GUI app, Finder Sync extension, build.sh, XcodeGen project
│   └── windows/               # Explorer context-menu install/uninstall scripts
├── crates/
│   ├── velodrop-core/         # Platform-independent engine (protocol, mDNS discovery, transfer, config, state IPC)
│   ├── velodrop-cli/          # `velodrop` CLI & daemon
│   └── velodrop-gui/          # Native egui GUI (Windows/Linux standalone exe)
├── scripts/                   # Docker Windows build & all-platform packaging scripts
├── README.md                  # English documentation (default)
└── README.ko.md               # Korean documentation
```

State shared between the daemon, CLI, and GUIs lives in `~/.velodrop/` (`config.json`, `peers.json`, `history.json`, `pending/`, `decisions/`, `progress/`).

---

## Contributing

Bug reports, feature proposals, and Pull Requests are welcome.

1. Fork this repository and create a feature branch (`git checkout -b feat/my-feature`).
2. Implement your changes and ensure all unit tests pass (`cargo test`).
3. Commit and open a Pull Request.

---

## License & Trademarks

This project is an independent open-source project released under the **MIT License**. See [LICENSE](LICENSE) for details.

VeloDrop is not affiliated with Apple, Microsoft, or the Linux Foundation. Product names mentioned in documentation (macOS, Windows, Finder, Explorer, Bonjour) are trademarks of their respective owners and are referenced solely to describe platform integration.
