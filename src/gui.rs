//! 설치 파일을 고르는 창과 설치 진행 창.
//!
//! GUI 툴킷을 붙이지 않고 Ubuntu 데스크톱에 기본으로 들어 있는 zenity를 띄운다.
//! 런처는 작은 실행 파일 하나로 남고, 창은 데스크톱의 기본 모양(파일 선택 창 포함)을 따른다.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use crate::Result;

const TITLE: &str = "카카오톡 설치";

fn zenity() -> Command {
    let mut cmd = Command::new("zenity");
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// 창을 띄울 수 있는지. 그래픽 세션 안이어야 하고 zenity가 있어야 한다.
pub fn available() -> bool {
    (env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some())
        && zenity().arg("--version").status().is_ok_and(|status| status.success())
}

fn message(kind: &str, text: &str, extra: &[&str]) -> bool {
    zenity()
        .args([kind, "--no-markup", "--width=460", "--title", TITLE, "--text", text])
        .args(extra)
        .status()
        .is_ok_and(|status| status.success())
}

pub fn error(text: &str) {
    message("--error", text, &[]);
}

pub fn warning(text: &str) {
    message("--warning", text, &[]);
}

pub enum Answer {
    Ok,
    Extra,
    Cancel,
}

/// 버튼 중 하나를 고르게 한다. `extra`를 주면 가운데에 버튼이 하나 더 생긴다.
/// 창을 닫으면 `Cancel`.
pub fn ask(text: &str, ok: &str, extra: Option<&str>, cancel: &str) -> Answer {
    let mut cmd = zenity();
    cmd.args(["--question", "--no-markup", "--width=460", "--title", TITLE, "--text", text])
        .args(["--ok-label", ok, "--cancel-label", cancel]);
    if let Some(extra) = extra {
        cmd.args(["--extra-button", extra]);
    }
    match cmd.stdout(Stdio::piped()).output() {
        Ok(out) if out.status.success() => Answer::Ok,
        // 추가 버튼을 누르면 zenity는 그 버튼의 글자를 출력하고 실패 코드로 끝난다.
        Ok(out) if extra.is_some_and(|extra| out.stdout.trim_ascii() == extra.as_bytes()) => Answer::Extra,
        _ => Answer::Cancel,
    }
}

/// 설치 파일을 고르게 한다. `folder`가 있으면 그 폴더를 먼저 보여 준다. 취소하면 `None`.
pub fn pick_setup(folder: Option<&Path>) -> Result<Option<PathBuf>> {
    let mut cmd = zenity();
    cmd.args([
        "--file-selection",
        "--title",
        "카카오톡 설치 파일 선택",
        "--file-filter",
        "Windows 설치 파일 (*.exe) | *.exe *.EXE",
        "--file-filter",
        "모든 파일 | *",
    ]);
    if let Some(folder) = folder {
        // 끝에 '/'를 붙여야 zenity가 파일 이름이 아니라 폴더로 본다.
        cmd.arg("--filename").arg(folder.join(""));
    }
    let out = cmd
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| format!("파일 선택 창을 띄우지 못했습니다: {e}"))?;
    // 경로가 UTF-8이 아닐 수도 있으므로 바이트 그대로 쓴다.
    let picked = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
    if !out.status.success() || picked.is_empty() {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(OsStr::from_bytes(picked))))
}

/// 내려받기 폴더. 데스크톱 언어에 따라 이름이 다르므로(다운로드 등) 시스템 설정을 따른다.
pub fn downloads_dir(home: &Path) -> PathBuf {
    Command::new("xdg-user-dir")
        .arg("DOWNLOAD")
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| PathBuf::from(OsStr::from_bytes(out.stdout.trim_ascii_end())))
        // 설정이 없으면 xdg-user-dir 은 홈 폴더를 돌려준다.
        .filter(|dir| dir.is_absolute() && dir != home)
        .unwrap_or_else(|| home.join("Downloads"))
}

/// 폴더 안의 카카오톡 설치 파일 가운데 가장 최근 것.
pub fn newest_setup(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| is_setup_name(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            meta.is_file().then_some((meta.modified().ok()?, entry.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

/// `KakaoTalk_Setup.exe`, `KakaoTalk_Setup (2).exe` 같은 이름인지.
fn is_setup_name(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with("kakaotalk") && name.ends_with(".exe")
}

/// 설치 진행 창. 값을 버리면 창이 닫힌다.
pub struct ProgressDialog {
    child: Child,
    input: Option<ChildStdin>,
    pulsing: bool,
}

impl ProgressDialog {
    pub fn open(text: &str) -> Result<ProgressDialog> {
        let mut child = zenity()
            .args(["--progress", "--pulsate", "--auto-close", "--width=460"])
            .args(["--title", TITLE, "--text", text, "--cancel-label", "취소"])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("진행 창을 띄우지 못했습니다: {e}"))?;
        let input = child.stdin.take();
        Ok(ProgressDialog { child, input, pulsing: true })
    }

    /// zenity는 표준 입력으로 한 줄씩 명령을 받는다: `# 글자`, `숫자`(퍼센트), `pulsate:true|false`.
    fn send(&mut self, line: &str) {
        if let Some(input) = &mut self.input
            && writeln!(input, "{line}").and_then(|()| input.flush()).is_err()
        {
            self.input = None;
        }
    }

    fn set_pulsing(&mut self, pulsing: bool) {
        if self.pulsing != pulsing {
            self.pulsing = pulsing;
            self.send(&format!("pulsate:{pulsing}"));
        }
    }

    /// 얼마나 걸릴지 모르는 단계: 막대가 좌우로 움직인다.
    pub fn busy(&mut self, text: &str) {
        self.set_pulsing(true);
        self.send(&format!("# {text}"));
    }

    /// 진행률을 아는 단계.
    pub fn percent(&mut self, percent: u64, text: &str) {
        self.set_pulsing(false);
        // 100을 보내면 창이 스스로 닫히므로 끝나기 전에는 99까지만 보낸다.
        self.send(&percent.min(99).to_string());
        self.send(&format!("# {text}"));
    }

    /// 사용자가 취소를 눌렀거나 창을 닫았는지.
    pub fn closed(&mut self) -> bool {
        self.input.is_none() || !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for ProgressDialog {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    #[test]
    fn setup_names_are_recognized() {
        assert!(is_setup_name("KakaoTalk_Setup.exe"));
        assert!(is_setup_name("KakaoTalk_Setup (2).exe"));
        assert!(is_setup_name("kakaotalk_setup.EXE"));
        assert!(!is_setup_name("KakaoTalk_Setup.exe.part"));
        assert!(!is_setup_name("setup.exe"));
    }

    #[test]
    fn newest_setup_in_folder_is_suggested() {
        let dir = env::temp_dir().join(format!("kakaotalk-ubuntu-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("KakaoTalk_folder.exe")).unwrap();
        let now = SystemTime::now();
        for (name, age) in [("KakaoTalk_Setup.exe", 300), ("KakaoTalk_Setup (2).exe", 10), ("other.exe", 0)] {
            let file = File::create(dir.join(name)).unwrap();
            file.set_modified(now - Duration::from_secs(age)).unwrap();
        }
        let newest = newest_setup(&dir);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(newest, Some(dir.join("KakaoTalk_Setup (2).exe")));
    }
}
