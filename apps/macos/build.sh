#!/bin/zsh
# Build VeloDrop.app for macOS without Xcode (swiftc + cargo only).
# The Finder Sync extension needs a full Xcode build — see README.md in this folder.
set -euo pipefail

SCRIPT_DIR=${0:A:h}
ROOT=${SCRIPT_DIR:h:h}
APP_DIR="$SCRIPT_DIR/build/VeloDrop.app"
CONTENTS="$APP_DIR/Contents"

echo "==> [1/4] Rust core/CLI"
APP_VERSION="${VELODROP_VERSION:-${VERSION:-$(grep -A3 '^\[workspace.package\]' "$ROOT/Cargo.toml" | grep -m1 '^version' | cut -d'"' -f2)}}"
APP_VERSION="${APP_VERSION#v}"
VELODROP_VERSION="$APP_VERSION" cargo build --release --manifest-path "$ROOT/Cargo.toml" -p velodrop-cli

echo "==> [2/4] SwiftUI GUI (swiftc)"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"
swiftc -parse-as-library -O \
  -o "$CONTENTS/MacOS/VeloDrop" \
  "$SCRIPT_DIR/VeloDropApp.swift" \
  -framework SwiftUI -framework AppKit -framework UniformTypeIdentifiers

echo "==> [3/4] Assemble app bundle (v$APP_VERSION)"
cp "$SCRIPT_DIR/Info.plist" "$CONTENTS/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $APP_VERSION" "$CONTENTS/Info.plist" 2>/dev/null || true
cp "$ROOT/target/release/velodrop" "$CONTENTS/Resources/velodrop"
cp "$SCRIPT_DIR/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
chmod +x "$CONTENTS/Resources/velodrop"

echo "==> [4/4] Ad-hoc code signing (local development only)"
codesign --force --deep -s - "$APP_DIR" 2>/dev/null || echo "warning: codesign failed; the app may still run locally"

if [[ "${1:-}" == "--install" ]]; then
  echo "==> Installing to /Applications"
  rm -rf /Applications/VeloDrop.app
  cp -R "$APP_DIR" /Applications/VeloDrop.app
  echo "Installed. Run: open /Applications/VeloDrop.app"
else
  echo "Built: $APP_DIR"
  echo "Run:   open \"$APP_DIR\""
  echo "Or install to /Applications: $0 --install"
fi
