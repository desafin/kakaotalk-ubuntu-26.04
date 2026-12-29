//! 크래시 이력: 비정상 종료마다 한 줄 요약과 그 실행 구간의 로그를 따로 남긴다.
//!
//! 실행 로그(`kakaotalk.log`)는 크기가 차면 지워지므로, 오래 두고 볼 기록은 여기에 모은다.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::installer;
use crate::paths::{self, Paths};
use crate::screenshot;
use crate::session::Session;

const HEADER: &str = "시각\t실행(초)\t종료\t카카오톡\tWine\t로그\t원인";
/// 크래시별 로그와 스크린샷은 최근 이만큼만 둔다. 한 줄 이력은 지우지 않는다.
const KEEP_DETAILS: usize = 30;

pub struct Crash {
    /// `2026-12-29 20:15:30` 형식
    pub time: String,
    pub ran_secs: u64,
    /// 종료 코드나 신호
    pub status: String,
    pub app_version: String,
    pub wine_version: String,
    /// 크래시 폴더 안의 로그 파일 이름
    pub log: String,
    pub reason: String,
}

impl Crash {
    fn to_line(&self) -> String {
        let ran = self.ran_secs.to_string();
        let fields = [
            &self.time,
            &ran,
            &self.status,
            &self.app_version,
            &self.wine_version,
            &self.log,
            &self.reason,
        ];
        // 값에 탭이나 줄바꿈이 있으면 칸이 밀리므로 공백으로 바꾼다.
        fields.map(|field| field.replace(['\t', '\n', '\r'], " ")).join("\t")
    }

    fn parse(line: &str) -> Option<Crash> {
        let fields: Vec<&str> = line.split('\t').collect();
        let [time, ran, status, app_version, wine_version, log, reason] = fields[..] else {
            return None;
        };
        Some(Crash {
            time: time.to_string(),
            ran_secs: ran.parse().ok()?, // 머리글 줄은 여기서 걸러진다
            status: status.to_string(),
            app_version: app_version.to_string(),
            wine_version: wine_version.to_string(),
            log: log.to_string(),
            reason: reason.to_string(),
        })
    }
}

/// 비정상 종료 직후의 상태. 남은 프로세스를 정리하기 전에 만들어야 창을 찍을 수 있다.
pub struct Scene {
    time: String,
    stamp: String,
    shots: Vec<PathBuf>,
}

/// 비정상 종료를 알아챈 직후에 부른다. 오류 창처럼 아직 남아 있는 창이 있으면 찍어 둔다.
pub fn scene(paths: &Paths) -> Scene {
    let time = crate::date(&["+%F %T"]);
    let stamp = stamp(&time);
    let shots = screenshot::capture(&paths.prefix(), &paths.crash_dir(), &stamp)
        .map(|shots| shots.into_iter().map(|shot| shot.path).collect())
        .unwrap_or_default();
    Scene { time, stamp, shots }
}

/// 크래시 하나를 이력에 남긴다. 기록에 실패해도 재실행을 막지 않도록 오류는 무시한다.
pub fn record(
    session: &Session,
    exe: &Path,
    scene: Scene,
    ran: Duration,
    status: String,
    reason: String,
    run_log: &[u8],
) {
    let paths = &session.paths;
    let dir = paths.crash_dir();
    if paths::create_private_dir(&dir).is_err() {
        return;
    }
    let unknown = || "?".to_string();
    let crash = Crash {
        time: scene.time,
        ran_secs: ran.as_secs(),
        status,
        app_version: installer::app_version(exe).unwrap_or_else(unknown),
        wine_version: session.wine.version().unwrap_or_else(unknown),
        log: format!("{}.log", scene.stamp),
        reason,
    };

    let mut detail = format!(
        "시각: {}\n실행 시간: {}초\n종료: {}\n카카오톡: {}\nWine: {}\n원인: {}\n",
        crash.time, crash.ran_secs, crash.status, crash.app_version, crash.wine_version, crash.reason
    );
    for shot in &scene.shots {
        detail.push_str(&format!("스크린샷: {}\n", shot.display()));
    }
    detail.push_str("\n--- 이 실행의 로그 ---\n");
    let mut detail = detail.into_bytes();
    detail.extend_from_slice(run_log);
    let _ = fs::write(dir.join(&crash.log), detail);

    let history = paths.crash_history();
    let is_new = !history.exists();
    if let Ok(mut file) = File::options().create(true).append(true).open(&history) {
        if is_new {
            let _ = writeln!(file, "{HEADER}");
        }
        let _ = writeln!(file, "{}", crash.to_line());
    }
    prune(&dir, KEEP_DETAILS);
}

/// 지금까지의 크래시 이력 (오래된 것부터).
pub fn history(paths: &Paths) -> Vec<Crash> {
    fs::read_to_string(paths.crash_history())
        .unwrap_or_default()
        .lines()
        .filter_map(Crash::parse)
        .collect()
}

/// `2026-12-29 20:15:30` 을 파일 이름에 쓸 `20261229-201530` 으로 바꾼다.
pub fn stamp(time: &str) -> String {
    time.replace(['-', ':'], "").replace(' ', "-")
}

/// 이름이 `stamp` 형식으로 시작하는 파일 중 최근 `keep`회 분만 남긴다.
pub fn prune(dir: &Path, keep: usize) {
    const STAMP_LEN: usize = "20261229-201530".len();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let stamp = entry.file_name().to_string_lossy().get(..STAMP_LEN)?.to_string();
            Some((stamp, entry.path()))
        })
        .collect();
    let mut stamps: Vec<&String> = files.iter().map(|(stamp, _)| stamp).collect();
    stamps.sort();
    stamps.dedup();
    if stamps.len() <= keep {
        return;
    }
    let oldest_kept = stamps[stamps.len() - keep];
    for (stamp, path) in &files {
        if stamp < oldest_kept {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_line_round_trips() {
        let crash = Crash {
            time: "2026-12-29 20:15:30".into(),
            ran_secs: 12,
            status: "종료 코드 5".into(),
            app_version: "26.11.0.5380".into(),
            wine_version: "wine-11.9".into(),
            log: "20261229-201530.log".into(),
            reason: "Unhandled page fault\ton read\naccess".into(),
        };
        let line = crash.to_line();
        assert_eq!(line.lines().count(), 1);
        let parsed = Crash::parse(&line).expect("기록한 줄은 다시 읽혀야 한다");
        assert_eq!(parsed.time, crash.time);
        assert_eq!(parsed.ran_secs, 12);
        assert_eq!(parsed.app_version, "26.11.0.5380");
        assert_eq!(parsed.reason, "Unhandled page fault on read access");
        assert!(Crash::parse(HEADER).is_none());
    }

    #[test]
    fn stamp_is_sortable_file_name() {
        assert_eq!(stamp("2026-12-29 20:15:30"), "20261229-201530");
    }

    #[test]
    fn prune_keeps_latest_crashes_with_their_files() {
        let dir = std::env::temp_dir().join(format!("kakaotalk-ubuntu-prune-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // 이름 순서로 적는다. 가장 오래된 첫 번째만 지워져야 한다.
        let names = [
            "20261201-000000.log",
            "20261202-000000-1.png",
            "20261202-000000.log",
            "20261203-000000.log",
        ];
        for name in names {
            fs::write(dir.join(name), "").unwrap();
        }
        prune(&dir, 2);
        let mut left: Vec<String> =
            fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, &names[1..]);
    }
}
