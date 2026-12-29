# kakaotalk-ubuntu-26.04

Ubuntu 26.04에서 Windows용 카카오톡을 설치하고 실행하는 **비공식** 런처입니다.
Wine과 한글 환경(로케일, 글꼴, 입력기)을 런처가 알아서 준비하므로 따로 설정할 것이 없습니다.

> 카카오(Kakao Corp.)와 관련이 없는 개인 프로젝트입니다. 카카오톡 프로그램은 포함하지 않으며,
> 설치 파일은 카카오톡 공식 사이트에서 직접 내려받아야 합니다.

## 하는 일

- **Wine 자동 준비** — 고정된 Wine 빌드(Wine 11.9, wow64)를 내려받아 SHA-256을 확인하고 런처 전용 폴더에 둡니다. 시스템에 Wine이나 32비트 라이브러리를 설치할 필요가 없습니다.
- **한글 자동 설정** — 한국어 로케일, 한글 글꼴 치환, 실행 중인 입력기(fcitx5, ibus, kime, nimf) 연결을 자동으로 맞춥니다. 시스템에 `ko_KR.UTF-8` 로케일이 없으면 관리자 권한 없이 런처 폴더 안에 만들어 씁니다. Wine은 XIM으로만 한글을 입력받으므로 살아 있는 XIM 서버에 맞추고, fcitx5가 떠 있는데 XIM 서버가 없으면 실행할 때 fcitx5를 다시 시작해 되살립니다.
- **설치와 앱 메뉴 등록** — 설치 파일을 넘기면 전용 Wine 프리픽스에 설치하고, 카카오톡 아이콘으로 앱 메뉴에 등록합니다.
- **감시 실행** — 카카오톡이 비정상 종료되면 원인을 로그에 남기고 다시 실행합니다. 정상 종료는 다시 실행하지 않습니다.
- **크래시 이력** — 비정상 종료마다 시각, 실행 시간, 원인, 카카오톡·Wine 버전을 한 줄씩 쌓고, 그 실행의 로그를 따로 보관합니다. 실행 로그가 지워진 뒤에도 남으므로 언제, 어느 버전부터 문제가 생겼는지 추적할 수 있습니다.
- **이미지 붙여넣기** — 스크린샷처럼 클립보드에 PNG로만 올라온 이미지를 카카오톡에 붙여넣을 수 있게 BMP 형식을 덧붙여 줍니다. (Wine은 PNG를 붙여넣을 이미지로 바꿔 주지 않습니다)
- **스크린샷** — 카카오톡 창을 PNG로 저장합니다. 화면이 깨지거나 멈췄을 때 상태를 남기는 용도입니다.
- **진단** — 한글이 안 나오거나 입력이 안 될 때 원인을 한 번에 점검하고, 최근 크래시를 요약해 보여 줍니다.

## 확인한 환경

Ubuntu 26.04.1 LTS, GNOME(Wayland 세션, 카카오톡은 XWayland), fcitx5, 카카오톡 Qt6 버전(2026년 12월 설치 파일).
다른 배포판이나 버전에서는 시험하지 않았습니다.

## 빌드

Rust(cargo)와 C 컴파일러가 필요합니다.

```bash
sudo apt install cargo gcc
cargo build --release
```

## 사용법

```bash
# 설치: 카카오톡 공식 사이트에서 받은 Windows용 설치 파일을 넘깁니다
./target/release/kakaotalk-ubuntu install ~/Downloads/KakaoTalk_Setup.exe

# 실행 (앱 메뉴의 "카카오톡"도 같습니다)
./target/release/kakaotalk-ubuntu run
```

| 명령 | 설명 |
|---|---|
| `install <설치파일> [--silent]` | 카카오톡 설치. `--silent`는 설치 화면 없이 진행 |
| `run` | 실행. 이미 실행 중이면 기존 창을 다시 띄움 |
| `stop` | 종료 |
| `doctor` | 한글·입력기·Wine 환경 점검, 최근 크래시 요약 |
| `screenshot` | 떠 있는 카카오톡 창을 모두 PNG로 저장하고 경로를 출력 |
| `uninstall --yes` | 카카오톡과 이 PC에 저장된 대화 데이터 삭제 |

## 데이터 위치

| 위치 | 내용 |
|---|---|
| `~/.local/share/kakaotalk-ubuntu/wine` | Wine 런타임 (약 770MB) |
| `~/.local/share/kakaotalk-ubuntu/prefix` | Wine 프리픽스. 카카오톡과 로그인·대화 데이터 |
| `~/.local/state/kakaotalk-ubuntu/kakaotalk.log` | 실행 로그. 5MB를 넘으면 이전 것 하나만 남기고 새로 씀 |
| `~/.local/state/kakaotalk-ubuntu/crashes.tsv` | 크래시 이력. 크래시마다 한 줄 (탭으로 구분, 지우지 않음) |
| `~/.local/state/kakaotalk-ubuntu/crashes/` | 크래시별 로그와 그때 남아 있던 창의 스크린샷 (최근 30회) |
| `~/.local/state/kakaotalk-ubuntu/screenshots/` | `screenshot` 명령으로 찍은 창 (최근 50회) |

## 알려진 제한

- **한글 입력은 확인 중입니다.** 입력기 연결 설정은 자동으로 하지만, 채팅창에서 한글 조합이 매끄럽게 되는지는 아직 확인하지 못했습니다.
- 그래픽 화면(GUI)이 없고 터미널 명령으로만 씁니다.
- 스크린샷에는 대화 내용이 그대로 찍힙니다. 파일은 본인만 읽을 수 있게 저장하지만, 남에게 보낼 때는 내용을 확인하세요.
- 창이 멈춘 채 살아 있는 경우(프리징)는 크래시로 기록되지 않습니다. 그때는 `screenshot`으로 상태를 남기세요.
- 이미지 붙여넣기를 위해 클립보드를 넘겨받을 때, 원래 프로그램이 이미지와 함께 내놓던 다른 형식(HTML 등)은 넘겨받지 않습니다. 넘겨받은 이미지는 카카오톡을 종료하면 클립보드에서 사라집니다.
- Wine과 프리픽스를 합쳐 약 1.5GB를 씁니다.
- 설치 파일이 카카오톡 설치 프로그램인지 형식만 확인하며, 카카오의 전자 서명은 검증하지 않습니다.
- Wine은 보안 샌드박스가 아닙니다. Wine에서 실행한 프로그램도 홈 폴더의 파일에 접근할 수 있습니다.

## 참고한 프로젝트

- [5sick/kakaotalk-debian-wrapper](https://github.com/5sick/kakaotalk-debian-wrapper) — Qt6 카카오톡을 OpenGL 경로로 그리는 설정과 한글 글꼴 치환 목록을 참고했습니다.
- [Kron4ek/Wine-Builds](https://github.com/Kron4ek/Wine-Builds) — 런처가 내려받는 Wine 빌드입니다.

## 라이선스

런처 코드는 [MIT](LICENSE) 라이선스입니다. 런처가 내려받는 Wine은 LGPL, 카카오톡은 카카오의 소프트웨어이며 각각의 약관을 따릅니다.
