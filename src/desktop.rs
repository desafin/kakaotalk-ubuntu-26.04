//! 앱 메뉴 등록: .desktop 파일을 만들고 런처 아이콘을 둔다.

use std::env;
use std::fs;
use std::path::Path;

use crate::Result;
use crate::paths::Paths;

/// 앱 메뉴와 독에 나오는 아이콘. 실행 파일에 넣어 두었다가 등록할 때 꺼내 쓴다.
const ICON: &[u8] = include_bytes!("../assets/icon.svg");
/// 0.3.0 까지는 카카오톡 실행 파일에서 꺼낸 아이콘을 이 이름으로 두었다.
const OLD_ICON: &str = "kakaotalk.png";

pub fn integrate(paths: &Paths, exe: &Path) -> Result<()> {
    let launcher = env::current_exe().map_err(|e| format!("런처 경로 확인 실패: {e}"))?;
    write_entry(&paths.desktop_entry(), &paths.icon(), &launcher, exe)
}

/// 앱 메뉴 항목이나 아이콘이 지금 런처의 것과 다르면 다시 만든다.
/// (런처 파일을 옮겼거나, 아이콘이 바뀐 새 버전으로 바꾼 경우)
pub fn ensure(paths: &Paths, exe: &Path) {
    let Ok(launcher) = env::current_exe() else {
        return;
    };
    let (entry, icon) = (paths.desktop_entry(), paths.icon());
    if !up_to_date(&entry, &icon, &launcher) {
        let _ = write_entry(&entry, &icon, &launcher, exe);
    }
}

pub fn remove(paths: &Paths) {
    let _ = fs::remove_file(paths.desktop_entry());
}

fn write_entry(entry: &Path, icon: &Path, launcher: &Path, exe: &Path) -> Result<()> {
    // 아이콘을 못 써도 메뉴 등록은 한다. 그때는 아이콘 없는 항목이 된다.
    let has_icon = fs::write(icon, ICON).is_ok();
    let _ = fs::remove_file(icon.with_file_name(OLD_ICON));
    if let Some(dir) = entry.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("앱 메뉴 폴더 생성 실패: {e}"))?;
    }
    fs::write(entry, entry_text(launcher, exe, has_icon.then_some(icon)))
        .map_err(|e| format!("앱 메뉴 등록 실패: {e}"))
}

fn up_to_date(entry: &Path, icon: &Path, launcher: &Path) -> bool {
    let text = fs::read_to_string(entry).unwrap_or_default();
    text.contains(&exec_line(launcher))
        && text.contains(&icon_line(icon))
        && fs::read(icon).is_ok_and(|data| data == ICON)
}

fn entry_text(launcher: &Path, exe: &Path, icon: Option<&Path>) -> String {
    // Wine 창의 WM_CLASS 는 실행 파일 이름(소문자)이다. 창이 이 항목 아이콘으로 묶이게 한다.
    let wm_class = exe
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "kakaotalk.exe".to_string());

    let mut entry = String::from("[Desktop Entry]\nType=Application\n");
    entry.push_str("Name=KakaoTalk\nName[ko]=카카오톡\n");
    entry.push_str("Comment=KakaoTalk for Ubuntu (unofficial launcher)\n");
    entry.push_str(&exec_line(launcher));
    if let Some(icon) = icon {
        entry.push_str(&icon_line(icon));
    }
    entry.push_str("Terminal=false\nCategories=Network;InstantMessaging;\n");
    entry.push_str(&format!("StartupWMClass={wm_class}\nStartupNotify=true\n"));
    entry
}

fn exec_line(launcher: &Path) -> String {
    format!("Exec={} run\n", quote_exec(&launcher.to_string_lossy()))
}

fn icon_line(icon: &Path) -> String {
    format!("Icon={}\n", icon.display())
}

/// .desktop 의 Exec 값 규칙에 맞게 따옴표로 감싼다.
fn quote_exec(arg: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in arg.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_value_is_quoted() {
        assert_eq!(quote_exec("/opt/my app/$x"), "\"/opt/my app/\\$x\"");
    }

    #[test]
    fn entry_from_an_older_version_gets_the_new_icon() {
        let dir = env::temp_dir().join(format!("kakaotalk-ubuntu-desktop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("applications/kakaotalk-ubuntu.desktop");
        let icon = dir.join("icon.svg");
        let old_icon = dir.join(OLD_ICON);
        let launcher = Path::new("/opt/kakaotalk-ubuntu");
        let exe = Path::new("/prefix/KakaoTalkUI.exe");

        // 0.3.0 이 만든 상태: 같은 런처를 가리키지만 아이콘은 카카오톡에서 꺼낸 PNG.
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(&old_icon, b"png").unwrap();
        fs::write(&entry, entry_text(launcher, exe, Some(&old_icon))).unwrap();
        assert!(!up_to_date(&entry, &icon, launcher));

        write_entry(&entry, &icon, launcher, exe).unwrap();
        assert!(up_to_date(&entry, &icon, launcher));
        assert!(fs::read(&icon).unwrap().starts_with(b"<svg"));
        assert!(!old_icon.exists());
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.contains(&format!("Icon={}\n", icon.display())));
        assert!(text.contains("Exec=\"/opt/kakaotalk-ubuntu\" run\n"));
        assert!(text.contains("StartupWMClass=kakaotalkui.exe\n"));

        // 런처를 옮기면 다시 만들어야 한다.
        assert!(!up_to_date(&entry, &icon, Path::new("/usr/local/bin/kakaotalk-ubuntu")));
        fs::remove_dir_all(&dir).unwrap();
    }
}
