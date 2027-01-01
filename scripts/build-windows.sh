#!/bin/zsh
# Build Windows x86_64 (amd64) artifacts with Docker — no Windows machine needed,
# and no .NET: both executables are standalone Rust binaries.
#
#   scripts/build-windows.sh
#
# Produces dist/windows-x64/ containing:
#   velodrop.exe       Rust CLI/daemon            (x86_64-pc-windows-gnu via mingw)
#   velodrop-gui.exe   native GUI (egui/OpenGL)   (x86_64-pc-windows-gnu via mingw)
#   *.ps1              Explorer context-menu install/uninstall scripts
#
# Each .exe links only against Windows system DLLs, so they run on a stock
# Windows 10/11 x64 machine with nothing else installed.
set -euo pipefail

ROOT=${0:A:h:h}
OUT="$ROOT/dist/windows-x64"
mkdir -p "$OUT"

echo "==> Rust: velodrop.exe + velodrop-gui.exe (x86_64-pc-windows-gnu)"
docker run --rm \
  --mount type=bind,source="$ROOT",target=/work \
  --mount type=volume,source=velodrop-cargo-cache,target=/cargo-cache \
  -e CARGO_HOME=/cargo-cache \
  -w /work \
  rust:1-bookworm \
  bash -euc '
    apt-get update -qq && apt-get install -y -qq gcc-mingw-w64-x86-64 >/dev/null
    # winres (build.rs) invokes plain `windres`; mingw ships it arch-prefixed.
    ln -sf "$(command -v x86_64-w64-mingw32-windres)" /usr/local/bin/windres
    rustup target add x86_64-pc-windows-gnu
    cargo build --release --target x86_64-pc-windows-gnu -p velodrop-cli -p velodrop-gui
  '

cp "$ROOT/target/x86_64-pc-windows-gnu/release/velodrop.exe" "$OUT/velodrop.exe"
cp "$ROOT/target/x86_64-pc-windows-gnu/release/velodrop-gui.exe" "$OUT/velodrop-gui.exe"
cp "$ROOT/apps/windows/install-explorer-menu.ps1" "$OUT/"
cp "$ROOT/apps/windows/uninstall-explorer-menu.ps1" "$OUT/"

echo ""
echo "Done. Artifacts:"
ls -lh "$OUT"
file "$OUT"/*.exe
