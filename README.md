# kakaotalk-ubuntu-26.04

Ubuntu 26.04에서 Windows용 카카오톡을 설치하고 실행하는 **비공식** 런처입니다.
Wine과 한글 환경(로케일, 글꼴, 입력기)을 런처가 알아서 준비하므로 따로 설정할 것이 없습니다.

> 카카오(Kakao Corp.)와 관련이 없는 개인 프로젝트입니다. 카카오톡 프로그램은 포함하지 않으며,
> 설치 파일은 카카오톡 공식 사이트에서 직접 내려받아야 합니다.

## 하는 일

- **Wine 자동 준비** — 고정된 Wine 빌드(Wine 11.9, wow64)를 내려받아 SHA-256을 확인하고 런처 전용 폴더에 둡니다. 시스템에 Wine이나 32비트 라이브러리를 설치할 필요가 없습니다.
- **한글 자동 설정** — 한국어 로케일, 한글 글꼴 치환, 실행 중인 입력기(fcitx5, ibus, kime, nimf) 연결을 자동으로 맞춥니다. 시스템에 `ko_KR.UTF-8` 로케일이 없으면 관리자 권한 없이 런처 폴더 안에 만들어 씁니다.
- **설치와 앱 메뉴 등록** — 설치 파일을 넘기면 전용 Wine 프리픽스에 설치하고, 카카오톡 아이콘으로 앱 메뉴에 등록합니다.
- **감시 실행** — 카카오톡이 비정상 종료되면 원인을 로그에 남기고 다시 실행합니다. 정상 종료는 다시 실행하지 않습니다.
- **진단** — 한글이 안 나오거나 입력이 안 될 때 원인을 한 번에 점검합니다.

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
| `doctor` | 한글·입력기·Wine 환경 점검 |
| `uninstall --yes` | 카카오톡과 이 PC에 저장된 대화 데이터 삭제 |

## 데이터 위치

| 위치 | 내용 |
|---|---|
| `~/.local/share/kakaotalk-ubuntu/wine` | Wine 런타임 (약 770MB) |
| `~/.local/share/kakaotalk-ubuntu/prefix` | Wine 프리픽스. 카카오톡과 로그인·대화 데이터 |
| `~/.local/state/kakaotalk-ubuntu/kakaotalk.log` | 실행 로그 (크래시 원인 기록) |

## 알려진 제한

- **한글 입력은 확인 중입니다.** 입력기 연결 설정은 자동으로 하지만, 채팅창에서 한글 조합이 매끄럽게 되는지는 아직 확인하지 못했습니다.
- 그래픽 화면(GUI)이 없고 터미널 명령으로만 씁니다.
- Wine과 프리픽스를 합쳐 약 1.5GB를 씁니다.
- 설치 파일이 카카오톡 설치 프로그램인지 형식만 확인하며, 카카오의 전자 서명은 검증하지 않습니다.
- Wine은 보안 샌드박스가 아닙니다. Wine에서 실행한 프로그램도 홈 폴더의 파일에 접근할 수 있습니다.

## 참고한 프로젝트

- [5sick/kakaotalk-debian-wrapper](https://github.com/5sick/kakaotalk-debian-wrapper) — Qt6 카카오톡을 OpenGL 경로로 그리는 설정과 한글 글꼴 치환 목록을 참고했습니다.
- [Kron4ek/Wine-Builds](https://github.com/Kron4ek/Wine-Builds) — 런처가 내려받는 Wine 빌드입니다.

## 라이선스

런처 코드는 [MIT](LICENSE) 라이선스입니다. 런처가 내려받는 Wine은 LGPL, 카카오톡은 카카오의 소프트웨어이며 각각의 약관을 따릅니다.
