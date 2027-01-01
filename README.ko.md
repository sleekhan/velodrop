# VeloDrop

[English](README.md) | **한국어 (Korean)**

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platform: macOS · Windows · Linux](https://img.shields.io/badge/Platform-macOS%20·%20Windows%20·%20Linux-black.svg)](#installation)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-orange.svg)](https://www.rust-lang.org/)

**VeloDrop**은 **macOS, Windows, Linux**용으로 **Rust**로 처음부터 작성한 빠르고 가벼운 LAN 파일 전송 프로그램입니다.

같은 네트워크에 있는 기기끼리 **mDNS(Bonjour)**로 자동으로 서로를 찾습니다 — IP 주소를 입력할 필요가 없습니다. 전송은 받는 쪽이 승인하고 **SHA-256**으로 검증하며, 폴더 구조를 그대로 유지합니다. VeloDrop은 macOS용 네이티브 **SwiftUI GUI**, Windows/Linux용 단독 실행되는 **Rust/egui GUI 바이너리**(닷넷 등 런타임 불필요), 백그라운드 데몬과 CLI를 제공하며, 두 데스크톱 플랫폼 모두 **Finder/탐색기 우클릭 연동**을 지원합니다.

---

## 주요 기능

- **무설정 탐색 (mDNS / Bonjour)**
  - 실행 중인 모든 인스턴스가 `_velodrop._tcp` 서비스를 광고하므로, 상대 기기가 GUI 기기 목록과 `velodrop peers`에 자동으로 나타납니다.
  - 기기 이름으로 전송(`velodrop send <name|ip:port> <files...>`), 실시간 mDNS 이름 해석, 직접 `ip:port` 지정 전송을 모두 지원합니다.
- **모던하고 심플한 네이티브 GUI**
  - **macOS**: SwiftUI 앱(`apps/macos`) — 드래그 앤 드롭 존, 기기 카드, 원탭 전송, 설정 다이얼로그.
  - **Windows / Linux**: 단일 실행 파일 Rust/egui GUI(`velodrop-gui`) — 닷넷도, 설치형 런타임도 없이 시스템 라이브러리만 사용합니다.
  - 파일은 명령행 인자나 셸 우클릭 메뉴로 미리 선택해 열 수 있습니다.
- **Finder·탐색기 연동**
  - **macOS Finder Sync 확장**: Finder 우클릭 메뉴에 실시간 기기 목록이 담긴 "VeloDrop으로 전송" 서브메뉴를 추가합니다 (Xcode 빌드 필요, `apps/macos/README.md` 참고).
  - **Windows 탐색기**: 사용자 단위로 등록되는 클래식 우클릭 메뉴(`VeloDrop으로 전송`, `install-explorer-menu.ps1`) — 클릭하면 해당 파일이 미리 선택된 상태로 GUI가 열립니다 (Windows 11에서는 "더 많은 옵션 표시" 안에 나타납니다).
- **안전하고 암호화된 이어받기 전송**
  - **종단간 암호화 (X25519 + ChaCha20-Poly1305)**: 모든 전송마다 일회성 X25519 키 교환으로 전방향 비밀성(forward secrecy)을 보장하며, 파일·텍스트·PIN·메타데이터 전체를 AEAD로 암호화합니다 (구버전 v1.0 피어와도 하위 호환).
  - **대용량 파일 이어받기 (Resume)**: 전송 도중 네트워크가 끊겨도 `.velodrop.part` 임시 파일이 유지되며, 재전송 시 수신 측과 바이트 오프셋을 자동 협상해 이어받은 뒤 전체 **SHA-256**을 검증하고 최종 파일로 원자적 교체합니다.
  - 모든 전송에 수신자 승인 필요 (GUI 카드, CLI 프롬프트, `velodrop approve`) — 신뢰하는 네트워크에서는 자동 승인 설정 가능.
  - 파일별 **SHA-256** 검증과 파일별 완료 응답; 같은 이름의 파일은 덮어쓰지 않고 번호를 붙여 저장합니다.
  - 수신 파일 경로 조작(path traversal) 방어 (`..`, 절대 경로, 드라이브 지정 경로 거부).
- **텍스트·클립보드 공유, 페어링 PIN, 전송 기록, 폴더 열기**
  - **텍스트/클립보드 빠른 전송**: URL·메모·클립보드 내용을 양쪽 GUI나 `velodrop send-text`로 즉시 전송하며, 승인 카드 미리보기와 전송 기록의 원클릭 **복사**를 지원합니다.
  - 선택적 페어링 PIN: 수신 측에서 PIN을 설정하면 송신자가 `--pin`이나 GUI PIN 필드로 제시해야 하며, 일치하지 않으면 승인 전에 거부됩니다.
  - 전송 기록(송신/수신)이 로컬에 저장되며 항목마다 **폴더 열기** / **복사**를 제공하고, 현재 다운로드 폴더도 메인 화면(또는 `velodrop open`)에서 바로 열 수 있습니다.
  - 모든 화면에서 실시간 진행 표시: 퍼센트, 바이트 수, 전송 속도(CLI·데몬 진행 파일·두 GUI 공통).

- **CLI 및 백그라운드 데몬**
  - `velodrop daemon start|stop|status`, `send [--pin PIN]`, `send-text [--pin PIN]`, `receive`, `peers`, `pending`, `approve|reject`, `open`, `config`, `update`, `shell-install|shell-uninstall`.
  - 데몬이 mDNS 광고/탐색을 수행하며 `peers.json` / `pending` / `progress` / `history.json` 상태 파일을 발행해 두 GUI가 공유합니다.
- **내장 자동 업데이트 (GitHub Releases)**
  - 시작 시(및 헤더 버튼/`velodrop update --check`로) 최신 릴리스를 확인하고, 다운로드를 릴리스 `SHA256SUMS`로 검증한 뒤 설치합니다 — macOS는 앱 번들 원자적 교체, Windows/Linux는 실행 파일 교체 후 재시작.

- **단일 실행 파일 배포**
  - Windows/Linux/macOS 패키지 안에는 단독 실행 바이너리만 들어 있습니다 (Windows GUI 약 14MB, CLI 약 3MB) — 추가로 설치할 것이 없습니다.

---

## 설치

### 1. 릴리스 패키지 다운로드 (권장)

[Releases](../../releases) 페이지에서 플랫폼에 맞는 패키지를 다운로드하세요.

| 플랫폼 | 파일 | 내용 |
|---|---|---|
| Windows x64 | `velodrop-<version>-windows-x64.zip` | `velodrop.exe` + `velodrop-gui.exe` + 탐색기 메뉴 스크립트 |
| Linux x64 | `velodrop-<version>-linux-x64.tar.gz` | `velodrop` + `velodrop-gui` |
| macOS (Apple Silicon) | `velodrop-<version>-macos-arm64.dmg` | `VeloDrop.app`만 포함 (Apple Silicon, arm64; CLI는 앱 안에 동봉) |

- **macOS**: DMG를 열고 `VeloDrop.app`을 `Applications` 폴더로 드래그하세요 — 그게 설치의 전부입니다. CLI/데몬은 앱 안 `VeloDrop.app/Contents/Resources/velodrop`에 동봉되어 있으니, 터미널에서 쓰려면 심볼릭 링크를 만드세요:

  ```bash
  sudo ln -s /Applications/VeloDrop.app/Contents/Resources/velodrop /usr/local/bin/velodrop
  ``` 이 오픈소스 빌드는 ad-hoc 서명되어 있어(공증 없음) 처음 실행 시 Gatekeeper가 막을 수 있습니다. 앱을 우클릭 → **열기**로 실행하거나 터미널에서 한 번 실행하세요:

  ```bash
  xattr -cr /Applications/VeloDrop.app
  ```

- **Windows**: 아무 폴더에나 압축을 풀고 `velodrop-gui.exe`를 실행하세요. SmartScreen 경고가 나오면 **추가 정보 → 계속 실행**을 선택하세요. 탐색기 우클릭 메뉴 등록:

  ```powershell
  powershell -File install-explorer-menu.ps1
  ```

- **Linux**: 압축을 풀고 `./velodrop-gui`를 실행하세요 (GUI는 OpenGL을 지원하는 X11/Wayland 세션이 필요하고, CLI는 어디서나 동작합니다).

GUI를 열면 백그라운드 데몬이 자동으로 시작되고, 근처 VeloDrop 기기가 기기 목록에 나타납니다.

### 2. 빠른 시작 (CLI)

```bash
velodrop daemon start                      # 백그라운드 수신 + mDNS 탐색 시작
velodrop peers                             # 근처 기기 목록
velodrop send [--pin PIN] <기기이름|ip:port> <파일|폴더...>
velodrop send-text [--pin PIN] <기기이름|ip:port> "안녕하세요!"  # 표준입력은 `-`
velodrop pending                           # 승인 대기 중인 전송
velodrop approve <id>                      # 승인 (reject <id> 로 거절)
velodrop open                              # 받은 파일 폴더 열기
velodrop config --name "내 맥북"            # 설정 (적용하려면 데몬 재시작)
velodrop daemon stop
```

받은 파일은 기본적으로 `~/Downloads/VeloDrop/<보낸 기기 이름>/`에 저장됩니다. 모든 상태는 `~/.velodrop/`에 있으며 (`VELODROP_HOME` 환경 변수로 변경 가능).

---

## 소스에서 빌드

필요 조건: Rust (stable). Docker는 선택 사항이며 아래 크로스 패키징에 사용됩니다.

```bash
# 단위 테스트
cargo test

# CLI + GUI 빌드
cargo build --release                      # velodrop + velodrop-gui
```

### macOS GUI 앱 (앱 자체는 Xcode 불필요)

```bash
cd apps/macos
./build.sh                     # swiftc + cargo -> build/VeloDrop.app
./build.sh --install           # /Applications에 설치
```

Finder Sync 확장은 `.appex`라 전체 Xcode 빌드가 필요합니다 — [`apps/macos/README.md`](apps/macos/README.md) 참고.

### 배포 패키지 (Docker 크로스 빌드)

```bash
scripts/build-windows.sh                 # Windows x64 exe -> dist/windows-x64/
scripts/build-all-packages.sh            # windows + linux + macos 아카이브 -> dist/
scripts/build-all-packages.sh linux      # 개별 플랫폼: windows|linux|macos
```

Windows 바이너리는 mingw로 크로스 컴파일하고(`x86_64-pc-windows-gnu`), Linux amd64 바이너리는 `--platform linux/amd64` 컨테이너에서 빌드하며, macOS 앱은 Apple Silicon(arm64) 네이티브로 빌드합니다. 모든 패키지에는 `README.txt`가 포함되고 `dist/SHA256SUMS`가 전체 아카이브를 커버합니다. Windows/Linux GUI는 순수 Rust라 **닷넷은 어디에도 없습니다**.

---

## 릴리스 자동화 (GitHub Actions)

이 저장소에는 두 개의 GitHub Actions 워크플로가 포함됩니다.

- **CI** ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)): `main` 푸시와 Pull Request마다 macOS·Windows·Linux 러너에서 `cargo test`를 실행합니다.
- **Release** ([`.github/workflows/release.yml`](.github/workflows/release.yml)): Windows, Linux, macOS(arm64) 패키지를 빌드하고 `SHA256SUMS`를 생성해 GitHub Release로 발행합니다.

### 새 릴리스 발행하기

```bash
git tag v1.0.0
git push origin v1.0.0
```

`v*` 태그를 푸시하면 자동으로:
1. `velodrop-<version>-windows-x64.zip` 빌드 (Windows 러너)
2. `velodrop-<version>-linux-x64.tar.gz` 빌드 (Linux 러너)
3. `velodrop-<version>-macos-arm64.dmg` 빌드 (macOS 러너, Apple Silicon/arm64)
4. 모든 패키지와 `SHA256SUMS`가 첨부된 **GitHub Release** 발행

> 태그 없이 테스트 패키지를 빌드하려면 **Actions → Release → Run workflow**에서 수동 실행하면서 **버전(예: 1.2.0)**을 입력할 수 있습니다 — 패키지 이름이 `velodrop-<버전>-*.zip/.tar.gz`로 생성됩니다. **publish**를 체크하면 `v<버전>` 태그와 GitHub Release까지 자동으로 발행합니다. 버전을 비워 두면 Cargo.toml의 버전을 사용합니다.

---

## 프로젝트 구조

```text
.
├── .github/workflows/         # GitHub Actions CI 및 릴리스 워크플로
├── apps/
│   ├── macos/                 # SwiftUI GUI 앱, Finder Sync 확장, build.sh, XcodeGen 프로젝트
│   └── windows/               # 탐색기 우클릭 메뉴 설치/제거 스크립트
├── crates/
│   ├── velodrop-core/         # 플랫폼 공통 엔진 (프로토콜, mDNS 탐색, 전송, 설정, 상태 IPC)
│   ├── velodrop-cli/          # `velodrop` CLI 및 데몬
│   └── velodrop-gui/          # 네이티브 egui GUI (Windows/Linux 단독 exe)
├── scripts/                   # Docker Windows 빌드 및 전 플랫폼 패키징 스크립트
├── README.md                  # 영문 문서 (기본)
└── README.ko.md               # 국문 문서
```

데몬·CLI·GUI가 공유하는 상태는 `~/.velodrop/`(`config.json`, `peers.json`, `history.json`, `pending/`, `decisions/`, `progress/`)에 있습니다.

---

## 기여하기

버그 리포트, 기능 제안, Pull Request를 환영합니다.

1. 이 저장소를 포크하고 기능 브랜치를 만드세요 (`git checkout -b feat/my-feature`).
2. 변경 사항을 구현하고 모든 단위 테스트가 통과하는지 확인하세요 (`cargo test`).
3. 커밋하고 Pull Request를 열어주세요.

---

## 라이선스 및 상표

이 프로젝트는 **MIT 라이선스**로 배포되는 독립 오픈소스 프로젝트입니다. 자세한 내용은 [LICENSE](LICENSE)를 참고하세요.

VeloDrop은 Apple, Microsoft, Linux Foundation과 제휴 관계가 아닙니다. 문서에서 언급되는 제품명(macOS, Windows, Finder, Explorer, Bonjour)은 각 소유자의 상표이며 플랫폼 연동을 설명하기 위한 목적으로만 참조됩니다.
