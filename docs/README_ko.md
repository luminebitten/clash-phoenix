<p align="center"><img src="../desktop/icons/phoenix.svg" width="96" height="96" alt=""></p>

<h1 align="center">Clash Phoenix</h1>

<p align="center">
  <a href="../README.md">English</a> · <a href="README_zh.md">简体中文</a> ·
  <a href="README_es.md">Español</a> · <a href="README_fa.md">فارسی</a> ·
  <a href="README_ja.md">日本語</a> · <a href="README_pt.md">Português</a> ·
  <a href="README_ru.md">Русский</a>
</p>

<picture>
  <source media="(prefers-color-scheme: light)" srcset="ko/preview_light.png">
  <img src="ko/preview_dark.png" alt="Clash Phoenix">
</picture>

Clash Phoenix는 Rust와 GPUI로 만든 Mihomo, Clash Rust, Meow용 네이티브 데스크톱 클라이언트예요. 별도의 독립 프로젝트지만 설정과 프로필 형식은 Clash Verge와 같은 걸 읽어서, 쓰던 프로필을 그대로 옮겨올 수 있어요.

v2.6.1을 Windows 11 PC 한 대(RTX 4070 SUPER)에서 Clash Verge Rev의 Tauri 빌드와 비교해 보니, 홈 화면을 쓸 수 있게 되기까지 220 ms vs 577 ms, 메모리 사용량은 대략 81 MiB vs 263 MiB였어요. 10만 개 규칙 목록이 화면에 뜨는 시간은 345 ms vs 1,015 ms예요. PC 한 대에서 잰 결과일 뿐이고, 측정 방법은 [scripts/perf/GUIDE.md](../scripts/perf/GUIDE.md)에 적어 뒀어요.

## 테마와 노드 링크

![서로 다른 테마의 Clash Phoenix 홈 화면 여섯 개를 나란히 놓은 이미지](ko/themes.webp)

테마 선택기에는 프리셋 22개가 있고 검색과 키보드 조작을 지원해요. 색상 열 가지로 직접 테마를 만들 수도 있어요. 로고, 트레이 아이콘, 차트, 코드 편집기도 테마를 따라 바뀌어요.

![노드 추가 대화상자에서 붙여넣은 링크로 새 프로필을 만들고 다른 프로필의 규칙을 복사하는 화면](ko/add_nodes.png)

공유 링크(`ss`, `ssr`, `vmess`, `vless`, `trojan`, `anytls`, `hysteria`, `hysteria2`, `tuic`, `wireguard`, `http`, `socks`)나 Base64 목록을 기존 프로필이나 새 프로필에 붙여넣을 수 있어요. 웹 구독 URL은 그대로 구독으로 가져와요. 새 프로필에서는 다른 프로필의 규칙, 규칙 공급자, 프록시 그룹을 복사할 수 있고, 복사된 그룹은 새 프로필의 노드를 써요. 추가한 노드는 구독을 갱신해도 그대로 남고, 프록시 편집에서 볼 수 있으며, 로컬 YAML 파일은 주석까지 포함해 건드리지 않아요.

## 코어 선택

![Mihomo가 실행 중이고 Clash Rust와 Meow를 내려받은 Clash 코어 대화상자](ko/cores.png)

Mihomo는 앱에 들어 있어요. 설정 > Clash 코어에서 [Clash Rust](https://github.com/oxi-proxy/clash-rs)나 [Meow](https://github.com/meow-rs/meow-rs), 그리고 세 코어 각각의 알파 버전을 내려받아 전환할 수 있어요. Phoenix는 먼저 새 코어로 프로필을 검사해요. 코어가 프로필을 거부하거나 시작하지 못하면 이전 코어가 계속 실행돼요.

잘 모르겠다면 Mihomo를 그대로 쓰세요. 프로필은 Mihomo 형식으로 작성되고, 지원하는 노드 유형도 가장 많아요. Clash Rust에서는 Tor와 사이트마다 가장 잘 되는 노드를 학습하는 Smart 그룹을 쓸 수 있어요. Clash Rust가 선택되어 있을 때는 그룹 편집기에서 Smart를 고를 수 있고, 다른 코어에서는 이런 그룹이 지연이 가장 낮은 노드를 써요. Meow는 규칙과 DNS 설정이 Clash Rust보다 Mihomo에 더 가까워요. Windows에서 Meow는 TUN을 켠 채로 시작하는 데 약 6초가 걸리고, TUN을 켜거나 끌 때마다 다시 시작돼요.

| | Mihomo 1.19.36 | Clash Rust 0.14.1 | Meow 0.33.3 |
| --- | --- | --- | --- |
| `ss`, `vmess`, `vless`, `trojan`, `anytls`, `hysteria2`, `wireguard`, `socks5` | ✓ | ✓ | ✓ |
| `http` | ✓ | – | ✓ |
| `tuic` | ✓ | ✓ (버전 5) | – |
| `ssh` | ✓ | ✓ | – |
| `snell` | ✓ | – | ✓ (버전 3 이상) |
| `ssr`, `hysteria`, `mieru` | ✓ | – | – |
| `tor` | – | ✓ (Windows ARM64 제외) | – |
| `smux`, ECH, VLESS `encryption` | ✓ | – | ✓ |
| DNS over QUIC, 도메인 감지(sniffer) | ✓ | – | ✓ |
| Mihomo의 규칙 유형 | ✓ | 대부분 | ✓ |
| Smart 그룹 | – | ✓ | – |

어느 코어도 모르는 노드 유형이 든 프로필은 받아들이지 않아요. 노드의 전송 방식만 지원하지 않는 경우에도 Meow는 프로필을 거부하고, Clash Rust는 프로필을 불러오지만 그 노드는 연결되지 않아요. `network: http`와 TLS를 쓰는 VLESS 노드는 Phoenix가 이 두 코어에 HTTP/2로 넘겨주고, sing-box 서버는 이를 받아들여요.

## 광고 차단

![구독에 AdGuard DNS filter와 EasyList를 추가한 광고 차단 대화상자](ko/ad_blocking.png)

프로필 카드의 ⋮ 메뉴에서 광고 차단을 열면 구독마다 차단 목록을 고를 수 있어요. EasyList, EasyPrivacy, OISD, HaGeZi, AdGuard 등 12개가 준비되어 있고, 다른 Adblock 필터나 hosts 파일, 도메인 목록의 URL도 붙여넣을 수 있어요. Phoenix가 목록을 Mihomo 규칙 세트로 바꿔 매일 갱신하고, 일치하는 도메인을 구독 자체 규칙보다 먼저 거부해요. 허용된 사이트에는 항상 접속할 수 있고, 스위치 하나로 차단을 잠시 멈출 수 있어요.

규칙 모드에서 작동하고 도메인만 볼 수 있어요. YouTube처럼 콘텐츠와 같은 주소에서 오는 광고는 남고, 추적 업체의 자체 웹사이트가 추적기와 함께 차단될 수도 있어요. 프록시 제외 앱은 필터링하지 않아요.

## 설치

[Releases](https://github.com/luminebitten/clash-phoenix/releases)에서 빌드를 내려받으세요:

- Windows: `setup.exe` (x64, arm64). 코드 서명이 안 되어 있어서 SmartScreen 경고가 뜰 수 있어요.
- macOS: `.dmg` (Intel, Apple Silicon). 공증이 안 되어 있어서 처음 실행할 때 Gatekeeper가 막을 거예요.
- Linux: `.deb`와 `.rpm` (x64, arm64, armv7). armv7 빌드는 Wayland에서만 동작해요.

앱은 하루에 한 번 업데이트를 확인해 백그라운드에서 내려받고, 설치할 준비가 되면 사이드바에 버튼을 띄워요. 원치 않으면 설정에서 끌 수 있어요. Linux는 VM의 네이티브 Wayland 위 Sway 환경에서 테스트했어요. Hyprland와 macOS는 아직 직접 테스트하지 않았어요.

Phoenix는 자체 서비스와 코어를 사용해요. Linux와 macOS에서는 v2.8.0 이하에서 업데이트한 뒤 설정 > Clash 코어 > 서비스 설치에서 서비스를 한 번 설치하세요. Clash Verge와 함께 실행할 때는 서로 다른 포트를 쓰고 시스템 프록시, DNS, TUN은 한 앱에서만 관리하세요. Phoenix는 자체 설정 디렉터리(`io.github.georg1ewifey.clash-phoenix`)를 쓰고 기존 Verge 설정은 건드리지 않아요. 처음 실행할 때 Clash Verge의 구독과 설정을 복사할지 물어봐요. 나중에 설정 > Phoenix 고급 설정에서도 할 수 있어요.

## 단축키

| Windows / Linux | macOS | 동작 |
| --- | --- | --- |
| `Ctrl+K` | `⌘K` | 페이지나 설정으로 이동 |
| `Ctrl+F` | `⌘F` | 현재 페이지 검색창에 포커스 |
| `Ctrl+1` ~ `Ctrl+8` | `⌘1` ~ `⌘8` | 사이드바 순서대로 페이지 전환 |
| `Ctrl+,` | `⌘,` | 설정 열기 |
| `Ctrl+B` | `⌘B` | 사이드바 접기/펼치기 |
| `Ctrl+W` | `⌘W` | 창을 트레이로 숨기기 |

마우스 측면 버튼으로 페이지를 뒤로 가거나 앞으로 갈 수 있어요. 가운데 버튼을 누른 채 움직이면 스크롤되고, 한 번 클릭하면 다음 클릭까지 계속 스크롤돼요. Linux에서는 가운데 버튼이 붙여넣기로 쓰여서 가운데 버튼 스크롤이 꺼져 있어요.

로고를 클릭하면 기본으로 검색이 열려요. 설정 > 로고 클릭에서 테마 선택기, 홈, 설정, 창 이동(Windows), 또는 다른 시스템에서는 아무 동작 안 함으로 바꿀 수 있어요.

## 빌드

rustup으로 Rust를 설치하고(버전은 [rust-toolchain.toml](../rust-toolchain.toml)에 고정돼 있어요), [CONTRIBUTING.md](../CONTRIBUTING.md#development-setup)에 적힌 네이티브 사전 요구 사항도 함께 설치하세요.

```sh
cargo xtask prepare --release
cargo build --locked --release -p clash-phoenix
cargo xtask package
```

`prepare`는 Mihomo와 번들 런타임 파일(서비스 도우미, geo 데이터베이스)을 내려받으니 바이너리 옆에 같이 두세요. `package`는 `target/release/dist`에 포터블 아카이브(macOS에서는 `.app` 번들)를 만들어요. 플랫폼별 설치 프로그램도 필요하면 `--installer`를 붙이세요.

버전 태그를 푸시하면 GitHub Actions가 모든 타깃을 빌드해서 배포해요. 자세한 내용은 [릴리스](../CONTRIBUTING.md#releasing)를 참고하세요.

## 크레딧

[Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev)의 [65ebc190](https://github.com/clash-verge-rev/clash-verge-rev/commit/65ebc19020012b793ff3d48ad273aa648b57635c)에서 출발했어요. [Mihomo](https://github.com/MetaCubeX/mihomo), [Clash Rust](https://github.com/oxi-proxy/clash-rs), [Meow](https://github.com/meow-rs/meow-rs), [clash-verge-service-ipc](https://github.com/clash-verge-rev/clash-verge-service-ipc), [GPUI](https://github.com/zed-industries/gpui), [GPUI Component](https://github.com/longbridge/gpui-component), [Maple Mono](https://github.com/subframe7536/maple-font)를 사용해요. 기본 테마는 [Rosé Pine](https://rosepinetheme.com/en/palette/) 등의 팔레트를 써요. 모든 출처와 전체 라이선스 및 저작권 표시는 [docs/NOTICE.md](NOTICE.md)에 있어요.

[개인정보 처리방침](../PRIVACY.md) · [기여하기](../CONTRIBUTING.md) · [변경 이력](../Changelog.md) · [GPL-3.0](../LICENSE)
