# VeloDrop for macOS

## GUI 앱 (Xcode 불필요)

```sh
./build.sh              # Rust 바이너리 + SwiftUI 앱을 build/VeloDrop.app으로 조립
open build/VeloDrop.app
./build.sh --install    # /Applications/VeloDrop.app으로 설치
```

앱을 열면 `~/.velodrop/peers.json`의 기기 목록이 보이고, 파일을 드래그해 넣은 뒤 기기를 골라 전송하면 됩니다.
수신 요청이 오면 앱 상단에 승인 카드가 나타납니다. 앱은 데몬이 없으면 번들 안의 `velodrop` 바이너리로 `velodrop daemon start`를 실행합니다.

## Finder 우클릭 메뉴 (Finder Sync 확장)

`FinderSync/VeloDropFinderSync.swift`가 Finder 우클릭 메뉴에 **"VeloDrop으로 전송"** 서브메뉴를 추가합니다
(설정 > 일반 > 로그인 항목 > 익스텐션 > Finder 익스텐션에서 활성화). 각 기기 항목을 클릭하면 선택한 파일들을
`velodrop send <기기> <파일...>`로 전송합니다.

appex(앱 익스텐션)는 코드 서명과 임베딩이 필요하므로 **Xcode(전체 버전)** 로 빌드해야 합니다:

```sh
# 1) Rust 바이너리 먼저 빌드 (확장에서 호출함)
cargo build --release

# 2) XcodeGen으로 프로젝트 생성 (brew install xcodegen)
cd apps/macos
xcodegen generate
open VeloDrop.xcodeproj

# 3) Xcode에서 Signing & Capabilities에 본인의 팀을 선택하고 VeloDropApp 스킴 실행
#    (확장이 앱에 임베드되어 함께 설치됨)

# 4) 확장 등록 (빌드된 .app이 /Applications 또는 ~/Applications에 있을 때)
../../target/release/velodrop shell-install
#    또는: pluginkit -a /Applications/VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex

# 5) 시스템 설정 > 일반 > 로그인 항목 > 익스텐션 > Finder 익스텐션 에서 VeloDrop 활성화
```

## 참고

- Command Line Tools만으로는 appex를 만들 수 없습니다(서명/임베딩 도구가 없음). 이 환경에서는 확장을
  `swiftc -typecheck`까지만 검증했습니다.
- 로컬 개발용 `.app`은 ad-hoc 서명(`codesign -s -`)돼 있습니다. 배포하려면 Developer ID 서명과 공증이 필요합니다.
