//! 환경 진단: 한글이 안 나오거나 입력이 안 될 때 원인을 한 번에 보여 준다.

use std::env;
use std::fs;
use std::process::Command;

use crate::Result;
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

    let running_im = korean::running_input_method();
    match (korean::xmodifiers(), running_im) {
        (Some(value), Some(im)) => {
            let matches = value == format!("@im={im}");
            let detail = if matches {
                format!("{im} (XMODIFIERS={value})")
            } else {
                format!("실행 중인 입력기는 {im} 인데 XMODIFIERS={value} 입니다. 한글 입력이 안 될 수 있습니다.")
            };
            check(matches, "입력기", detail);
        }
        (Some(value), None) => check(
            false,
            "입력기",
            format!("XMODIFIERS={value} 이지만 실행 중인 입력기를 찾지 못했습니다."),
        ),
        (None, _) => check(
            false,
            "입력기",
            "실행 중인 입력기(fcitx5, ibus, kime, nimf)가 없습니다. 한글을 입력할 수 없습니다.".into(),
        ),
    }
    if running_im == Some("ibus") && !korean::process_running("ibus-x11") {
        check(
            false,
            "ibus XIM 서버",
            "ibus-x11 이 꺼져 있습니다. 해결: setsid -f /usr/libexec/ibus-x11".into(),
        );
    }

    println!("\n== 화면 ==");
    check(
        env::var_os("DISPLAY").is_some(),
        "X11/XWayland",
        env::var("DISPLAY").unwrap_or_else(|_| "DISPLAY 가 없습니다. 카카오톡 창을 띄울 수 없습니다.".into()),
    );
    println!("       세션: {}", env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "알 수 없음".into()));
    println!("       DPI: {}", korean::detect_dpi());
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
        Some(exe) => check(true, "카카오톡", exe.display().to_string()),
        None => check(false, "카카오톡", "설치되어 있지 않습니다. kakaotalk-ubuntu install <KakaoTalk_Setup.exe>".into()),
    }
    if let Some(wine) = wine {
        let session = Session::open(paths, wine);
        println!("       실행 중: {}", if session.server_running() { "예" } else { "아니오" });
        println!("       로그: {}", session.paths.log().display());
    }

    println!();
    if problems == 0 {
        println!("문제가 발견되지 않았습니다.");
    } else {
        println!("확인이 필요한 항목이 {problems}개 있습니다.");
    }
    Ok(())
}
