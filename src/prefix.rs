//! Wine 프리픽스 생성과 카카오톡용 레지스트리 설정.

use std::fs;
use std::os::unix::fs::symlink;

use crate::Result;
use crate::korean::{self, Fonts};
use crate::report::Reporter;
use crate::session::Session;

/// 레지스트리 설정 내용을 바꾸면 올린다. 기존 프리픽스에도 다시 적용된다.
const TWEAKS_VERSION: u32 = 1;

/// 프리픽스가 없으면 만든다.
pub fn ensure(session: &Session, report: &mut Reporter) -> Result<()> {
    let prefix = session.paths.prefix();
    if prefix.join("system.reg").is_file() {
        return Ok(());
    }
    fs::create_dir_all(&session.paths.data).map_err(|e| format!("데이터 폴더 생성 실패: {e}"))?;
    // 새 프리픽스에는 글꼴·화면 설정을 처음부터 다시 적용해야 한다. 이전 프리픽스에 적용했다는
    // 기록이 남아 있으면 건너뛰게 되어 한글이 네모로 나온다.
    let _ = fs::remove_file(session.paths.tweaks_stamp());
    report.step("Wine 프리픽스를 만드는 중... (처음 한 번, 1분 정도 걸릴 수 있습니다)")?;
    let status = match session.wait(session.wine().args(["wineboot", "-u"]), report) {
        Ok(status) => status,
        Err(cancelled) => {
            // 여기까지 왔다면 완성된 프리픽스가 없었다. 만들다 만 것은 다음 설치를 위해 지운다.
            let _ = fs::remove_dir_all(&prefix);
            return Err(cancelled);
        }
    };
    session.wait_server();
    if !status.success() || !prefix.join("system.reg").is_file() {
        return Err(format!(
            "Wine 프리픽스를 만들지 못했습니다. 로그: {}",
            session.paths.log().display()
        ));
    }
    Ok(())
}

/// 한글 글꼴 치환, DPI, 화면 드라이버, 크래시 처리 설정을 적용한다.
/// 내용이 그대로면 아무것도 하지 않는다.
pub fn apply_tweaks(session: &Session, fonts: Option<&Fonts>) -> Result<()> {
    let dpi = korean::detect_dpi();
    let stamp = format!(
        "{TWEAKS_VERSION}:{dpi}:{}:{}",
        fonts.map_or("", |f| f.sans.as_str()),
        fonts.map_or("", |f| f.serif.as_str())
    );
    let stamp_path = session.paths.tweaks_stamp();
    if fs::read_to_string(&stamp_path).is_ok_and(|current| current == stamp) {
        return Ok(());
    }

    // 한글 값이 있으므로 UTF-16(.reg 버전 5)으로 쓴다. 프리픽스 안에 두면 드라이브 연결과
    // 상관없이 C:\ 경로로 읽을 수 있다.
    let reg_path = session.paths.prefix().join("drive_c/kakaotalk-ubuntu.reg");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in tweaks_reg(fonts, dpi).encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&reg_path, bytes).map_err(|e| format!("레지스트리 파일 쓰기 실패: {e}"))?;
    let status = session
        .wine()
        .args(["reg", "import", r"C:\kakaotalk-ubuntu.reg", "/reg:64"])
        .status()
        .map_err(|e| format!("레지스트리 적용 실패: {e}"))?;
    let _ = fs::remove_file(&reg_path);
    if !status.success() {
        return Err(format!(
            "레지스트리 설정을 적용하지 못했습니다. 로그: {}",
            session.paths.log().display()
        ));
    }
    fs::write(&stamp_path, stamp).map_err(|e| format!("설정 기록 실패: {e}"))
}

fn tweaks_reg(fonts: Option<&Fonts>, dpi: u32) -> String {
    const SANS_NAMES: &[&str] = &[
        "Malgun Gothic",
        "맑은 고딕",
        "Segoe UI",
        "Gulim",
        "GulimChe",
        "굴림",
        "굴림체",
        "Dotum",
        "DotumChe",
        "돋움",
        "돋움체",
    ];
    const SERIF_NAMES: &[&str] = &[
        "Batang",
        "BatangChe",
        "바탕",
        "바탕체",
        "Gungsuh",
        "GungsuhChe",
        "궁서",
        "궁서체",
    ];
    let escape = |text: &str| text.replace('\\', r"\\").replace('"', "\\\"");

    let mut reg = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
    // Windows 한글 글꼴 이름을 시스템에 있는 한글 글꼴로 바꿔 준다. (없으면 글자가 네모로 나온다)
    reg.push_str("[-HKEY_CURRENT_USER\\Software\\Wine\\Fonts\\Replacements]\r\n\r\n");
    reg.push_str("[HKEY_CURRENT_USER\\Software\\Wine\\Fonts\\Replacements]\r\n");
    if let Some(fonts) = fonts {
        let groups = [(SANS_NAMES, &fonts.sans), (SERIF_NAMES, &fonts.serif)];
        for (names, target) in groups {
            for name in names.iter().filter(|name| **name != target.as_str()) {
                reg.push_str(&format!("\"{}\"=\"{}\"\r\n", escape(name), escape(target)));
            }
        }
    }
    reg.push_str("\r\n[HKEY_CURRENT_USER\\Control Panel\\Desktop]\r\n");
    reg.push_str(&format!("\"LogPixels\"=dword:{dpi:08x}\r\n"));
    // 한글 입력(XIM)을 위해 X11 드라이버로 고정한다.
    reg.push_str("\r\n[HKEY_CURRENT_USER\\Software\\Wine\\Drivers]\r\n");
    reg.push_str("\"Graphics\"=\"x11\"\r\n");
    // 크래시 때 확인 창에서 멈추지 않고, 원인을 로그에 남긴 뒤 바로 끝나게 한다.
    reg.push_str("\r\n[HKEY_CURRENT_USER\\Software\\Wine\\WineDbg]\r\n");
    reg.push_str("\"ShowCrashDialog\"=dword:00000000\r\n\r\n");
    reg
}

/// 고른 한글 글꼴 파일을 프리픽스의 글꼴 폴더에 연결한다.
pub fn link_fonts(session: &Session, fonts: Option<&Fonts>) {
    let Some(fonts) = fonts else {
        return;
    };
    let font_dir = session.paths.prefix().join("drive_c/windows/Fonts");
    if fs::create_dir_all(&font_dir).is_err() {
        return;
    }
    let mut families = vec![fonts.sans.as_str()];
    if fonts.serif != fonts.sans {
        families.push(fonts.serif.as_str());
    }
    for family in families {
        for file in korean::font_files(family) {
            let Some(name) = file.file_name() else {
                continue;
            };
            let link = font_dir.join(name);
            // 깨진 링크도 "있음"으로 보도록 symlink_metadata 를 쓴다.
            if link.symlink_metadata().is_err() {
                let _ = symlink(&file, &link);
            }
        }
    }
}
