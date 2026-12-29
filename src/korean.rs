//! 한글 환경: 로케일, 입력기, 글꼴을 사용자가 손대지 않아도 맞춘다.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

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

/// Wine은 XIM으로만 입력기와 통신하므로 `XMODIFIERS`가 맞아야 한글이 입력된다.
/// 세션이 이미 정해 둔 값이 있으면 따르고, 없으면 실행 중인 입력기에 맞춘다.
pub fn xmodifiers() -> Option<String> {
    env::var("XMODIFIERS")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| running_input_method().map(|im| format!("@im={im}")))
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
