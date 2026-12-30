//! 환경 진단: 한글이 안 나오거나 입력이 안 될 때 원인을 한 번에 보여 준다.

use std::env;
use std::fs;
use std::process::Command;

use crate::Result;
use crate::crash;
use crate::installer;
use crate::korean;
use crate::paths::Paths;
use crate::session::Session;
use crate::wine::{WINE_NAME, Wine};

/// 이 런처를 확인한 환경(Ubuntu 26.04)인지와 배포판 이름.
pub fn supported_os() -> (bool, String) {
    let text = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .map(|value| value.trim().trim_matches('"').to_string())
    };
    let supported = field("ID=").as_deref() == Some("ubuntu")
        && field("VERSION_ID=").as_deref() == Some("26.04");
    (supported, field("PRETTY_NAME=").unwrap_or_else(|| "알 수 없는 배포판".into()))
}

pub fn report() -> Result<()> {
    let paths = Paths::new()?;
    let mut problems = 0;
    let mut check = |ok: bool, label: &str, detail: String| {
        if !ok {
            problems += 1;
        }
        println!("[{}] {label}: {detail}", if ok { "정상" } else { "문제" });
    };

    println!("== 시스템 ==");
    let (supported, os) = supported_os();
    let os_detail =
        if supported { os } else { format!("{os} — 이 런처는 Ubuntu 26.04에서만 확인했습니다.") };
    check(supported, "배포판", os_detail);

    println!("\n== 한글 환경 ==");
    if korean::system_has_locale() {
        check(true, "한국어 로케일", "시스템에 ko_KR.UTF-8 있음".into());
    } else {
        match korean::ensure_locale(&paths) {
            Ok(_) => check(true, "한국어 로케일", "시스템에 없어서 런처가 따로 만들어 씀".into()),
            Err(error) => check(
                false,
                "한국어 로케일",
                format!("{error}\n       해결: sudo locale-gen ko_KR.UTF-8"),
            ),
        }
    }

    match korean::detect_fonts() {
        Some(fonts) => check(true, "한글 글꼴", format!("{} / {}", fonts.sans, fonts.serif)),
        None => check(
            false,
            "한글 글꼴",
            "설치된 한글 글꼴이 없습니다.\n       해결: sudo apt install fonts-noto-cjk".into(),
        ),
    }

    // Wine은 XIM으로만 입력기와 통신하므로, 입력기 프로세스가 아니라 XIM 서버가 살아 있는지를 본다.
    let running_im = korean::running_input_method();
    let im_name = running_im.unwrap_or("없음");
    match korean::xim_servers() {
        Some(servers) if !servers.is_empty() => check(
            true,
            "입력기",
            format!(
                "{im_name} (XIM 서버: {}, XMODIFIERS={})",
                servers.join(", "),
                korean::xmodifiers().unwrap_or_default()
            ),
        ),
        Some(_) => {
            let fix = match running_im {
                Some("fcitx") => "fcitx5 -rd  (런처로 카카오톡을 실행하면 알아서 다시 시작합니다)",
                Some("ibus") => "setsid -f /usr/libexec/ibus-x11",
                Some(_) => "입력기를 다시 시작하세요.",
                None => "입력기(fcitx5, ibus, kime, nimf)를 실행하세요.",
            };
            check(
                false,
                "입력기",
                format!(
                    "{im_name} — 살아 있는 XIM 서버가 없어 한글을 입력할 수 없습니다.\n       해결: {fix}"
                ),
            );
        }
        None => check(false, "입력기", "X 서버에 연결하지 못해 확인하지 못했습니다.".into()),
    }

    println!("\n== 화면 ==");
    check(
        env::var_os("DISPLAY").is_some(),
        "X11/XWayland",
        env::var("DISPLAY").unwrap_or_else(|_| "DISPLAY 가 없습니다. 카카오톡 창을 띄울 수 없습니다.".into()),
    );
    println!("       세션: {}", env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "알 수 없음".into()));
    println!("       DPI: {}", korean::detect_dpi());
    let dialogs = crate::gui::available();
    check(
        dialogs,
        "설치 창",
        if dialogs {
            "zenity 있음".into()
        } else {
            "설치 파일을 고르는 창을 띄울 수 없습니다. (터미널의 install 명령은 그대로 됩니다)\n       해결: sudo apt install zenity".into()
        },
    );
    let desktop = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop.contains("GNOME") {
        let enabled = Command::new("gnome-extensions")
            .args(["list", "--enabled"])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).to_lowercase().contains("appindicator"));
        check(
            enabled,
            "트레이 아이콘",
            if enabled {
                "AppIndicator 확장 켜짐".into()
            } else {
                "AppIndicator 확장이 없어서 창을 닫으면 카카오톡이 보이지 않습니다. (런처를 다시 실행하면 창이 돌아옵니다)".into()
            },
        );
    }

    println!("\n== Wine / 카카오톡 ==");
    let wine = Wine::locate(&paths);
    match &wine {
        Some(wine) => check(
            true,
            "Wine",
            format!("{} ({})", wine.version().unwrap_or_else(|| "버전 확인 실패".into()), wine.root.display()),
        ),
        None => check(false, "Wine", format!("{WINE_NAME} 이 아직 없습니다. 설치할 때 자동으로 내려받습니다.")),
    }
    let prefix = paths.prefix();
    println!("       프리픽스: {}", prefix.display());
    match installer::find_app(&prefix) {
        Some(exe) => {
            let version = installer::app_version(&exe).unwrap_or_else(|| "버전 확인 실패".into());
            check(true, "카카오톡", format!("{version} ({})", exe.display()));
        }
        None => check(false, "카카오톡", "설치되어 있지 않습니다. kakaotalk-ubuntu install <KakaoTalk_Setup.exe>".into()),
    }
    let crashes = crash::history(&paths);
    let (history_path, crash_dir) = (paths.crash_history(), paths.crash_dir());
    if let Some(wine) = wine {
        let session = Session::open(paths, wine);
        println!("       실행 중: {}", if session.server_running() { "예" } else { "아니오" });
        println!("       로그: {}", session.paths.log().display());
    }

    println!("\n== 크래시 이력 ==");
    // 시각은 `2026-12-29 20:15:30` 형식이라 글자 순서로 비교할 수 있다.
    let week_ago = crate::date(&["-d", "7 days ago", "+%F %T"]);
    let recent = crashes.iter().filter(|crash| crash.time >= week_ago).count();
    if crashes.is_empty() {
        check(true, "크래시", "기록 없음".into());
    } else {
        check(recent == 0, "크래시", format!("최근 7일 {recent}번, 전체 {}번", crashes.len()));
        for crash in crashes.iter().rev().take(5) {
            println!(
                "       {}  {}초 실행  카카오톡 {}  {}",
                crash.time, crash.ran_secs, crash.app_version, crash.reason
            );
        }
        println!("       이력: {}", history_path.display());
        println!("       크래시별 로그: {}", crash_dir.display());
    }

    println!();
    if problems == 0 {
        println!("문제가 발견되지 않았습니다.");
    } else {
        println!("확인이 필요한 항목이 {problems}개 있습니다.");
    }
    Ok(())
}
