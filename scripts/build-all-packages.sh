#!/bin/zsh
# Build release packages for Windows (x64), Linux (x64) and macOS (universal)
# into dist/.
#
#   scripts/build-all-packages.sh [windows|linux|macos|all]
#
# Outputs:
#   dist/velodrop-<ver>-windows-x64.zip
#   dist/velodrop-<ver>-linux-x64.tar.gz
#   dist/velodrop-<ver>-macos-universal.dmg
#   dist/SHA256SUMS
#
# Prerequisites: Docker (windows/linux builds), Xcode Command Line Tools
# (macOS build), and for the macOS x86_64 slice a Rust std for that target
# (e.g. `rustup target add x86_64-apple-darwin`).
set -euo pipefail

ROOT=${0:A:h:h}
DIST="$ROOT/dist"
STAGE="$DIST/_staging"
# Version may be overridden via environment (e.g. release.yml passes the
# workflow_dispatch input); otherwise fall back to Cargo.toml.
if [[ -z "${VERSION:-}" ]]; then
  VERSION=$(grep -A3 '^\[workspace.package\]' "$ROOT/Cargo.toml" | grep -m1 '^version' | cut -d'"' -f2)
fi
VERSION=${VERSION:-1.0.0}
PHASE=${1:-all}
mkdir -p "$DIST" "$STAGE"

readme_common() {
  cat <<EOF
VeloDrop $VERSION — 같은 네트워크의 Mac/Windows/Linux 기기끼리 파일을 주고받습니다.

포함 내용:
  velodrop        CLI/데몬 (send, receive, peers, daemon ...)
  velodrop-gui    네이티브 GUI (없는 플랫폼 패키지 제외)
EOF
}

package_windows() {
  echo "==> [windows] 빌드/패키징"
  if [[ ! -f "$DIST/windows-x64/velodrop.exe" || ! -f "$DIST/windows-x64/velodrop-gui.exe" ]]; then
    "$ROOT/scripts/build-windows.sh"
  fi
  local dir="$STAGE/velodrop-windows-x64"
  rm -rf "$dir"; mkdir -p "$dir"
  cp "$DIST/windows-x64/velodrop.exe" "$DIST/windows-x64/velodrop-gui.exe" "$dir/"
  cp "$ROOT/apps/windows/install-explorer-menu.ps1" "$ROOT/apps/windows/uninstall-explorer-menu.ps1" "$dir/"
  { readme_common; cat <<'EOF'

실행:
  velodrop-gui.exe 를 실행하면 데몬이 자동으로 시작됩니다.
  탐색기 우클릭 메뉴 등록:  powershell -File install-explorer-menu.ps1
  (Windows 11에서는 "더 많은 옵션 표시" 안에 나타납니다.)
  SmartScreen 경고가 나오면 "추가 정보 -> 계속 실행"을 선택하세요.
EOF
  } > "$dir/README.txt"
  rm -f "$DIST/velodrop-$VERSION-windows-x64.zip"
  (cd "$STAGE" && zip -qr "$DIST/velodrop-$VERSION-windows-x64.zip" "velodrop-windows-x64")
  echo "    -> dist/velodrop-$VERSION-windows-x64.zip"
}

package_linux() {
  echo "==> [linux] amd64 네이티브 빌드 (Docker --platform linux/amd64)"
  local ldir="$STAGE/velodrop-linux-x64"
  rm -rf "$ldir"; mkdir -p "$ldir"
  docker run --platform linux/amd64 --rm \
    --mount type=bind,source="$ROOT",target=/work \
    --mount type=volume,source=velodrop-cargo-cache-linux-amd64,target=/cargo-cache \
    -e CARGO_HOME=/cargo-cache \
    -e CARGO_TARGET_DIR=/work/target-linux-amd64 \
    -w /work \
    rust:1-bookworm \
    bash -euc '
      apt-get update -qq && apt-get install -y -qq libgl1-mesa-dev libwayland-dev libxkbcommon-dev >/dev/null
      cargo build --release -p velodrop-cli -p velodrop-gui
      strip /work/target-linux-amd64/release/velodrop /work/target-linux-amd64/release/velodrop-gui || true
    '
  cp "$ROOT/target-linux-amd64/release/velodrop" "$ldir/velodrop"
  cp "$ROOT/target-linux-amd64/release/velodrop-gui" "$ldir/velodrop-gui"
  chmod +x "$ldir/velodrop" "$ldir/velodrop-gui"
  { readme_common; cat <<'EOF'

실행:
  ./velodrop-gui            GUI (데몬 자동 시작)
  ./velodrop peers          근처 기기 목록
  ./velodrop send <기기> <파일...>

GUI는 OpenGL/X11 또는 Wayland 세션이 필요합니다 (CLI만 쓰면 불필요).
EOF
  } > "$ldir/README.txt"
  rm -f "$DIST/velodrop-$VERSION-linux-x64.tar.gz"
  (cd "$STAGE" && tar -czf "$DIST/velodrop-$VERSION-linux-x64.tar.gz" "velodrop-linux-x64")
  echo "    -> dist/velodrop-$VERSION-linux-x64.tar.gz"
}

package_macos() {
  echo "==> [macos] universal 빌드 (arm64 + x86_64)"
  local mdir="$STAGE/velodrop-macos-universal"
  rm -rf "$mdir"; mkdir -p "$mdir/bin"

  # arm64 앱 (기존 build.sh)
  "$ROOT/apps/macos/build.sh" >/dev/null
  cp -R "$ROOT/apps/macos/build/VeloDrop.app" "$mdir/VeloDrop.app"

  # x86_64 Swift GUI
  local x86bin="$STAGE/.x86bin"; mkdir -p "$x86bin"
  swiftc -parse-as-library -target x86_64-apple-macos13.0 -O \
    -o "$x86bin/VeloDrop" "$ROOT/apps/macos/VeloDropApp.swift" \
    -framework SwiftUI -framework AppKit -framework UniformTypeIdentifiers

  # x86_64 Rust CLI (rustup cargo 우선, 없으면 기본 cargo)
  local cargo_cmd="cargo"
  [[ -x "$HOME/.cargo/bin/cargo" ]] && cargo_cmd="$HOME/.cargo/bin/cargo"
  "$cargo_cmd" build --release --target x86_64-apple-darwin --manifest-path "$ROOT/Cargo.toml" -p velodrop-cli

  # universal 병합
  local appbin="$mdir/VeloDrop.app/Contents/MacOS/VeloDrop"
  local tmpbin="$x86bin/VeloDrop.universal"
  lipo -create "$appbin" "$x86bin/VeloDrop" -output "$tmpbin" && mv "$tmpbin" "$appbin"
  local resbin="$mdir/VeloDrop.app/Contents/Resources/velodrop"
  lipo -create "$resbin" "$ROOT/target/x86_64-apple-darwin/release/velodrop" -output "$x86bin/velodrop.universal" \
    && mv "$x86bin/velodrop.universal" "$resbin"
  cp "$resbin" "$mdir/bin/velodrop"
  chmod +x "$appbin" "$resbin" "$mdir/bin/velodrop"
  codesign --force --deep -s - "$mdir/VeloDrop.app" >/dev/null 2>&1 || true
  echo "    app: $(lipo -info "$appbin")"
  echo "    cli: $(lipo -info "$mdir/bin/velodrop")"

  { readme_common; cat <<'EOF'

실행:
  VeloDrop.app 을 열면 GUI가 실행되고 데몬이 자동으로 시작됩니다.
  Finder 우클릭 확장은 Xcode로 빌드해야 합니다 (apps/macos/README.md 참고).
  ad-hoc 서명만 적용되어 있어, 처음 실행 시 Gatekeeper가 막으면
  앱을 우클릭 -> 열기 로 실행하세요.

포함 파일:
  VeloDrop.app    universal (Apple Silicon + Intel) GUI 앱
  bin/velodrop    universal CLI/데몬
EOF
  } > "$mdir/README.txt"
  # DMG 패키징: 앱 + Applications 심볼릭 링크(드래그 설치) + README/CLI
  ln -s /Applications "$mdir/Applications"
  local dmg="$DIST/velodrop-$VERSION-macos-universal.dmg"
  rm -f "$dmg" "$DIST/velodrop-$VERSION-macos-universal.tar.gz"
  hdiutil create -volname "VeloDrop" -srcfolder "$mdir" -ov -format UDZO "$dmg" >/dev/null
  hdiutil verify "$dmg" >/dev/null && echo "    DMG verify OK"
  echo "    -> dist/velodrop-$VERSION-macos-universal.dmg"
}

case "$PHASE" in
  windows) package_windows ;;
  linux)   package_linux ;;
  macos)   package_macos ;;
  all)     package_windows; package_linux; package_macos ;;
  *) echo "usage: $0 [windows|linux|macos|all]" >&2; exit 2 ;;
esac

echo "==> SHA256SUMS"
rm -f "$DIST/SHA256SUMS"
(cd "$DIST" && for f in velodrop-$VERSION-*.zip(N) velodrop-$VERSION-*.tar.gz(N) velodrop-$VERSION-*.dmg(N); do shasum -a 256 "$f" >> SHA256SUMS; done)
cat "$DIST/SHA256SUMS"

echo ""
echo "패키지 목록:"
ls -lh "$DIST"/velodrop-$VERSION-* 2>/dev/null || true
# 스테이징 폴더는 정리 (빌드 산출물 target-* 는 .gitignore 대상)
rm -rf "$STAGE"
