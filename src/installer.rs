//! 카카오톡 설치 파일 확인, 설치 실행, 설치된 실행 파일 찾기.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::Result;
use crate::session::Session;

pub struct SetupInfo {
    pub sha256: String,
    pub size: u64,
}

/// 설치 파일이 Windows 실행 파일이고 카카오톡 설치 프로그램으로 보이는지 확인한다.
/// 형식만 보는 검사이며, 카카오의 전자 서명을 검증하지는 않는다.
pub fn inspect(path: &Path) -> Result<SetupInfo> {
    let mut file = File::open(path).map_err(|e| format!("{} 열기 실패: {e}", path.display()))?;
    // 버전 정보에 UTF-16으로 들어 있는 제품 이름
    let marker: Vec<u8> = "KakaoTalk".encode_utf16().flat_map(u16::to_le_bytes).collect();

    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut window: Vec<u8> = Vec::new();
    let mut size = 0u64;
    let mut is_pe = false;
    let mut has_marker = false;
    loop {
        let n = file.read(&mut buffer).map_err(|e| format!("설치 파일 읽기 실패: {e}"))?;
        if n == 0 {
            break;
        }
        let chunk = &buffer[..n];
        if size == 0 {
            is_pe = is_pe_header(chunk);
        }
        hasher.update(chunk);
        size += n as u64;
        if !has_marker {
            // 조각 경계에 걸친 경우를 위해 앞 조각의 끝부분을 이어 붙여 찾는다.
            window.extend_from_slice(chunk);
            has_marker = window.windows(marker.len()).any(|w| w == marker.as_slice());
            let keep = window.len().min(marker.len() - 1);
            window.drain(..window.len() - keep);
        }
    }
    if !is_pe {
        return Err(format!("{} 은(는) Windows 실행 파일(.exe)이 아닙니다.", path.display()));
    }
    if !has_marker {
        return Err(format!("{} 은(는) 카카오톡 설치 파일로 보이지 않습니다.", path.display()));
    }
    Ok(SetupInfo { sha256: format!("{:x}", hasher.finalize()), size })
}

fn is_pe_header(head: &[u8]) -> bool {
    if !head.starts_with(b"MZ") {
        return false;
    }
    let Some(offset) = head.get(0x3c..0x40) else {
        return false;
    };
    let offset = u32::from_le_bytes([offset[0], offset[1], offset[2], offset[3]]) as usize;
    head.get(offset..offset + 4) == Some(b"PE\0\0".as_slice())
}

/// 설치 프로그램을 실행한다. `silent`면 설치 화면 없이 진행한다.
pub fn run_setup(session: &Session, setup: &Path, silent: bool) -> Result<()> {
    let mut cmd = session.wine();
    cmd.arg(setup);
    if silent {
        cmd.arg("/S");
    }
    if let Some(dir) = setup.parent() {
        cmd.current_dir(dir);
    }
    let status = cmd.status().map_err(|e| format!("설치 프로그램 실행 실패: {e}"))?;

    // 설치 프로그램이 끝난 뒤에도 뒷정리 프로세스가 잠깐 남는다.
    let idle = session.wait_idle(Duration::from_secs(30));
    if !idle && silent {
        // 화면 없는 설치에서 카카오톡이 자동으로 떴다면 끝낸다. 실행은 런처가 감시하며 따로 한다.
        session.kill();
    }
    if !status.success() && find_app(&session.paths.prefix()).is_none() {
        return Err(format!(
            "설치 프로그램이 실패했습니다 ({status}). 로그: {}",
            session.paths.log().display()
        ));
    }
    Ok(())
}

/// 설치된 카카오톡 실행 파일. Qt6 버전은 `bin/KakaoTalkUI.exe`, 이전 버전은 `KakaoTalk.exe`.
pub fn find_app(prefix: &Path) -> Option<PathBuf> {
    let drive_c = prefix.join("drive_c");
    let mut roots = vec![
        drive_c.join("Program Files/Kakao/KakaoTalk"),
        drive_c.join("Program Files (x86)/Kakao/KakaoTalk"),
    ];
    if let Ok(users) = fs::read_dir(drive_c.join("users")) {
        for user in users.flatten() {
            roots.push(user.path().join("AppData/Local/Programs/Kakao/KakaoTalk"));
            roots.push(user.path().join("AppData/Local/Kakao/KakaoTalk"));
        }
    }
    roots
        .iter()
        .flat_map(|root| [root.join("bin/KakaoTalkUI.exe"), root.join("KakaoTalk.exe")])
        .find(|exe| exe.is_file())
        .or_else(|| search(&drive_c, 0))
}

/// 설치된 카카오톡의 버전 (예: 26.11.0.5380). 자동 업데이트로 바뀌므로 크래시 기록에 함께 남긴다.
pub fn app_version(exe: &Path) -> Option<String> {
    file_version(&fs::read(exe).ok()?)
}

/// PE 버전 리소스의 고정 정보(VS_FIXEDFILEINFO)에서 파일 버전을 읽는다.
fn file_version(data: &[u8]) -> Option<String> {
    // 서명 0xFEEF04BD 와 구조체 버전 1.0
    const SIGNATURE: [u8; 8] = [0xBD, 0x04, 0xEF, 0xFE, 0x00, 0x00, 0x01, 0x00];
    let at = data.windows(SIGNATURE.len()).position(|window| window == SIGNATURE)?;
    let word = |offset: usize| {
        data.get(at + offset..at + offset + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    // 32비트 값 두 개(상위, 하위)에 16비트씩 네 자리가 들어 있다.
    Some(format!("{}.{}.{}.{}", word(10)?, word(8)?, word(14)?, word(12)?))
}

/// 알려진 위치에 없을 때를 위한 탐색. Windows 시스템 폴더는 건너뛴다.
fn search(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth > 8 {
        return None;
    }
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        if kind.is_file() && (name == "KakaoTalkUI.exe" || name == "KakaoTalk.exe") {
            return Some(entry.path());
        }
        if kind.is_dir() && !(depth == 0 && name == "windows") {
            subdirs.push(entry.path());
        }
    }
    subdirs.into_iter().find_map(|subdir| search(&subdir, depth + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_version_is_read_from_fixed_info() {
        let mut data = vec![0u8; 100];
        data.extend_from_slice(&0xFEEF_04BDu32.to_le_bytes());
        data.extend_from_slice(&0x0001_0000u32.to_le_bytes());
        data.extend_from_slice(&((26u32 << 16) | 11).to_le_bytes());
        data.extend_from_slice(&5380u32.to_le_bytes());
        assert_eq!(file_version(&data).as_deref(), Some("26.11.0.5380"));
        assert_eq!(file_version(&data[..106]), None);
    }
}
