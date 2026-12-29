//! 한글 환경: 로케일, 입력기, 글꼴을 사용자가 손대지 않아도 맞춘다.

use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

use crate::Result;
use crate::paths::Paths;

pub const LOCALE: &str = "ko_KR.UTF-8";

pub struct Locale {
    /// 시스템에 ko_KR.UTF-8 이 없어서 런처가 따로 만들어 둔 로케일 폴더
    pub locpath: Option<PathBuf>,
}

/// 시스템에 `ko_KR.UTF-8` 로케일이 생성되어 있는지.
pub fn system_has_locale() -> bool {
    let Ok(out) = Command::new("locale").arg("-a").output() else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|line| line.trim().to_lowercase().replace('-', "") == "ko_kr.utf8")
}

/// Wine은 로케일이 실제로 있어야 한국어 환경으로 동작한다. 시스템에 없으면
/// 관리자 권한 없이 런처 폴더 안에 만들어서 `LOCPATH`로 알려 준다.
pub fn ensure_locale(paths: &Paths) -> Result<Locale> {
    if system_has_locale() {
        return Ok(Locale { locpath: None });
    }
    let dir = paths.locale_dir();
    let target = dir.join(LOCALE);
    if !target.join("LC_CTYPE").is_file() {
        fs::create_dir_all(&dir).map_err(|e| format!("로케일 폴더 생성 실패: {e}"))?;
        let out = Command::new("localedef")
            .args(["-i", "ko_KR", "-f", "UTF-8"])
            .arg(&target)
            .output()
            .map_err(|e| format!("localedef 실행 실패: {e}"))?;
        // localedef 는 경고만 있어도 0이 아닌 값을 돌려주므로 결과물로 판단한다.
        if !target.join("LC_CTYPE").is_file() {
            return Err(format!(
                "한국어 로케일을 만들지 못했습니다: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }
    Ok(Locale { locpath: Some(dir) })
}

/// 실행 중인 입력기 이름 (XIM 서버 이름).
pub fn running_input_method() -> Option<&'static str> {
    let names = running_process_names();
    let has = |name: &str| names.contains(name);
    if has("fcitx5") || has("fcitx") {
        Some("fcitx")
    } else if has("ibus-daemon") {
        Some("ibus")
    } else if has("kime") || has("kime-xim") {
        Some("kime")
    } else if has("nimf") {
        Some("nimf")
    } else {
        None
    }
}

/// Wine은 XIM으로만 입력기와 통신하므로 `XMODIFIERS`가 살아 있는 XIM 서버를 가리켜야 한글이 입력된다.
/// 세션이 정해 둔 값이 살아 있는 서버를 가리키면 따르고, 아니면 살아 있는 서버에 맞춘다.
pub fn xmodifiers() -> Option<String> {
    let session = env::var("XMODIFIERS").ok().filter(|value| !value.is_empty());
    choose_xmodifiers(session, &xim_servers().unwrap_or_default(), running_input_method())
}

fn choose_xmodifiers(session: Option<String>, servers: &[String], running: Option<&str>) -> Option<String> {
    let alive = |value: &String| {
        value.strip_prefix("@im=").is_some_and(|name| servers.iter().any(|server| server == name))
    };
    if session.as_ref().is_some_and(alive) {
        return session;
    }
    if let Some(server) = servers.first() {
        return Some(format!("@im={server}"));
    }
    // XIM 서버를 확인하지 못했으면 세션 값이나 실행 중인 입력기 이름으로 짐작한다.
    session.or_else(|| running.map(|im| format!("@im={im}")))
}

/// 지금 X 서버에 살아 있는 XIM 서버 이름들. X 서버에 연결하지 못하면 None.
///
/// 입력기 프로세스가 떠 있어도 XIM 서버는 없을 수 있고, 서버 이름도 입력기 이름과 다를 수 있다.
/// (fcitx5는 자기 환경의 `XMODIFIERS`에 적힌 이름으로 등록한다.) 그래서 프로세스가 아니라
/// 등록된 서버를 직접 본다. 루트 창의 `XIM_SERVERS`에는 이미 꺼진 서버도 남아 있으므로
/// 선택 소유자가 있는 것만 센다.
pub fn xim_servers() -> Option<Vec<String>> {
    let query = || -> std::result::Result<Vec<String>, Box<dyn Error>> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let property = conn.intern_atom(false, b"XIM_SERVERS")?.reply()?.atom;
        let reply = conn.get_property(false, root, property, AtomEnum::ATOM, 0, 1024)?.reply()?;
        let mut names = Vec::new();
        for atom in reply.value32().into_iter().flatten() {
            if conn.get_selection_owner(atom)?.reply()?.owner == x11rb::NONE {
                continue;
            }
            let name = conn.get_atom_name(atom)?.reply()?.name;
            if let Some(name) = String::from_utf8_lossy(&name).strip_prefix("@server=") {
                names.push(name.to_string());
            }
        }
        Ok(names)
    };
    query().ok()
}

/// XIM 서버가 하나도 없으면 되살려 본다. 한 일이나 알릴 문제가 있으면 그 내용을 돌려준다.
///
/// GNOME에서는 fcitx5가 뜰 때 `ibus-x11`이 같은 서버 이름을 잠깐 쥐고 있어서 fcitx5의 XIM 등록이
/// 실패하고, 곧 `ibus-x11`도 꺼져 XIM 서버가 아예 없는 상태가 되곤 한다. fcitx5를 다시 시작하면
/// 등록된다. Wine은 XIM 서버가 나중에 생겨도 알아서 연결하므로 실행 중인 카카오톡에도 적용된다.
pub fn revive_xim() -> Option<String> {
    let missing = || xim_servers().is_some_and(|servers| servers.is_empty());
    if !missing() {
        return None;
    }
    if !process_running("fcitx5") {
        return Some("XIM 서버가 없어 한글을 입력할 수 없습니다. 확인: kakaotalk-ubuntu doctor".into());
    }
    // `--print-reply`가 없으면 dbus-send 는 메서드 호출이 아니라 시그널을 보낸다.
    let restarted = Command::new("dbus-send")
        .args(["--session", "--print-reply", "--dest=org.fcitx.Fcitx5", "/controller"])
        .arg("org.fcitx.Fcitx.Controller1.Restart")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    // fcitx5는 뜬 뒤에도 XIM 등록을 3초까지 다시 시도한다.
    for _ in 0..50 {
        if !restarted {
            break;
        }
        sleep(Duration::from_millis(100));
        if !missing() {
            return Some("XIM 서버가 없어서 fcitx5를 다시 시작해 한글 입력을 연결했습니다.".into());
        }
    }
    Some("fcitx5의 XIM 서버를 되살리지 못했습니다. 한글을 입력할 수 없습니다. 직접 해 보세요: fcitx5 -rd".into())
}

pub fn process_running(name: &str) -> bool {
    running_process_names().contains(name)
}

fn running_process_names() -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return names;
    };
    for entry in entries.flatten() {
        let is_pid = entry.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit());
        if !is_pid {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
            names.insert(comm.trim().to_string());
        }
    }
    names
}

pub struct Fonts {
    pub sans: String,
    pub serif: String,
}

const SANS: &[&str] = &[
    "Noto Sans CJK KR",
    "Noto Sans KR",
    "Pretendard",
    "NanumGothic",
    "NanumBarunGothic",
    "Source Han Sans KR",
    "Source Han Sans K",
    "Malgun Gothic",
    "UnDotum",
    "Baekmuk Dotum",
];

const SERIF: &[&str] = &[
    "Noto Serif CJK KR",
    "Noto Serif KR",
    "NanumMyeongjo",
    "Source Han Serif KR",
    "Source Han Serif K",
    "UnBatang",
    "Baekmuk Batang",
];

/// 시스템에 설치된 한글 글꼴 중에서 카카오톡에 쓸 것을 고른다.
pub fn detect_fonts() -> Option<Fonts> {
    let out = Command::new("fc-list").args([":lang=ko", "family"]).output().ok()?;
    let families: BTreeSet<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .flat_map(|line| line.split(','))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let pick = |preferred: &[&str]| {
        preferred.iter().find(|name| families.contains(**name)).map(|name| name.to_string())
    };
    let sans = pick(SANS).or_else(|| families.iter().next().cloned())?;
    let serif = pick(SERIF).unwrap_or_else(|| sans.clone());
    Some(Fonts { sans, serif })
}

/// 글꼴 이름에 해당하는 파일 경로들.
pub fn font_files(family: &str) -> Vec<PathBuf> {
    // fontconfig 패턴에서 뜻이 있는 문자는 이스케이프한다.
    let mut pattern = String::new();
    for ch in family.chars() {
        if matches!(ch, '-' | ':' | ',' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    let Ok(out) = Command::new("fc-list").args([pattern.as_str(), "file"]).output() else {
        return Vec::new();
    };
    let files: BTreeSet<PathBuf> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().strip_suffix(':').map(str::trim))
        .filter(|path| path.starts_with('/'))
        .map(PathBuf::from)
        .collect();
    files.into_iter().collect()
}

/// 화면 DPI. 글자 크기 배율을 Wine에 그대로 전달하기 위한 값이다.
pub fn detect_dpi() -> u32 {
    let from_xrdb = Command::new("xrdb").arg("-query").output().ok().and_then(|out| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("Xft.dpi:"))
            .and_then(|value| value.trim().parse::<f64>().ok())
    });
    let from_gsettings = || {
        Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "text-scaling-factor"])
            .output()
            .ok()
            .and_then(|out| String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().ok())
            .map(|factor| 96.0 * factor)
    };
    let dpi = from_xrdb.or_else(from_gsettings).unwrap_or(96.0);
    (dpi.round() as u32).clamp(96, 288)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(session: Option<&str>, servers: &[&str], running: Option<&str>) -> Option<String> {
        let servers: Vec<String> = servers.iter().map(|name| name.to_string()).collect();
        choose_xmodifiers(session.map(String::from), &servers, running)
    }

    #[test]
    fn xmodifiers_follows_live_xim_server() {
        // fcitx5가 "ibus"라는 이름으로 등록한 경우: 세션 값이 맞으므로 그대로 둔다.
        assert_eq!(choose(Some("@im=ibus"), &["ibus"], Some("fcitx")).as_deref(), Some("@im=ibus"));
        // 세션 값이 가리키는 서버가 없으면 살아 있는 서버로 바꾼다.
        assert_eq!(choose(Some("@im=ibus"), &["fcitx"], Some("fcitx")).as_deref(), Some("@im=fcitx"));
        assert_eq!(choose(None, &["kime"], None).as_deref(), Some("@im=kime"));
        // 살아 있는 서버가 없으면 세션 값, 그것도 없으면 실행 중인 입력기 이름.
        assert_eq!(choose(Some("@im=ibus"), &[], Some("fcitx")).as_deref(), Some("@im=ibus"));
        assert_eq!(choose(None, &[], Some("fcitx")).as_deref(), Some("@im=fcitx"));
        assert_eq!(choose(None, &[], None), None);
    }
}
