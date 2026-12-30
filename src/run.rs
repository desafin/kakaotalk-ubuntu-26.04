//! 카카오톡 실행과 감시: 비정상 종료를 감지해 원인을 로그에 남기고 다시 실행한다.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use crate::Result;
use crate::clipboard;
use crate::crash;
use crate::desktop;
use crate::installer;
use crate::korean;
use crate::paths::Paths;
use crate::prefix;
use crate::session::Session;
use crate::wine::Wine;

/// 이 시간 안에 죽으면 "기동 실패"로 본다.
const EARLY_EXIT: Duration = Duration::from_secs(20);
/// 기동 실패가 이만큼 이어지면 포기한다.
const MAX_EARLY_FAILURES: u32 = 3;
/// 이 시간 동안 `MAX_RESTARTS`번 넘게 죽으면 포기한다. (무한 재시작 방지)
const RESTART_WINDOW: Duration = Duration::from_secs(600);
const MAX_RESTARTS: usize = 5;
const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;

pub fn run() -> Result<()> {
    let paths = Paths::new()?;
    let not_installed = "카카오톡이 설치되어 있지 않습니다. 인자 없이 kakaotalk-ubuntu 를 실행해 설치 파일을 \
                         고르거나, kakaotalk-ubuntu install <KakaoTalk_Setup.exe> 로 설치하세요.";
    let wine = Wine::locate(&paths).ok_or(not_installed)?;
    // 한글 입력에 필요한 XIM 서버가 없으면 먼저 되살린다. 이미 떠 있는 카카오톡에도 적용된다.
    let xim_note = korean::revive_xim();
    let session = Session::open(paths, wine);
    let exe = installer::find_app(&session.paths.prefix()).ok_or(not_installed)?;

    fs::create_dir_all(&session.paths.state).map_err(|e| format!("상태 폴더 생성 실패: {e}"))?;
    if let Some(note) = &xim_note {
        eprintln!("{note}");
        log_line(&session.paths.log(), note);
    }
    let lock = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(session.paths.lock())
        .map_err(|e| format!("잠금 파일 열기 실패: {e}"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            // 이미 다른 런처가 감시 중이다. 카카오톡은 한 번 더 실행하면 기존 창을 다시 보여 준다.
            eprintln!("카카오톡이 이미 실행 중입니다. 창을 다시 엽니다.");
            return spawn_app(&session, &exe).map(|_| ());
        }
        Err(fs::TryLockError::Error(e)) => return Err(format!("잠금 실패: {e}")),
    }
    // `stop` 명령이 감시 중인 런처를 찾을 수 있게 PID를 적어 둔다.
    let _ = lock.set_len(0);
    let _ = write!(&lock, "{}", std::process::id());

    desktop::ensure(&session.paths, &exe);
    if !session.server_running() {
        // 글꼴이나 화면 배율이 바뀌었으면 실행 전에 반영한다.
        let fonts = korean::detect_fonts();
        prefix::apply_tweaks(&session, fonts.as_ref())?;
        prefix::link_fonts(&session, fonts.as_ref());
    }
    rotate_log(&session.paths.log());

    // 카카오톡이 떠 있는 동안 클립보드의 PNG 이미지를 붙여넣을 수 있는 형식으로 바꿔 준다.
    let log = session.paths.log();
    thread::spawn(move || {
        let report = |message: &str| log_line(&log, message);
        if let Err(error) = clipboard::run(&report) {
            report(&format!("클립보드 이미지 변환을 멈춥니다: {error}"));
        }
    });
    supervise(&session, &exe)
}

/// 감시 중인 런처가 있으면 끝낸다. 카카오톡을 일부러 종료할 때 런처가 크래시로 보고
/// 다시 실행하지 않게 하기 위해서다.
pub fn stop_supervisor(paths: &Paths) {
    let Ok(mut lock) = File::options().read(true).write(true).open(paths.lock()) else {
        return;
    };
    let held = |lock: &File| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock));
    if !held(&lock) {
        return;
    }
    let mut text = String::new();
    let _ = lock.read_to_string(&mut text);
    let Ok(pid) = text.trim().parse::<u32>() else {
        return;
    };
    // PID가 재사용되어 다른 프로그램을 가리키는 경우를 막는다.
    let name = |path: String| fs::read_to_string(path).ok();
    if name(format!("/proc/{pid}/comm")) != name("/proc/self/comm".to_string()) {
        return;
    }
    let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
    for _ in 0..50 {
        if !held(&lock) {
            break;
        }
        sleep(Duration::from_millis(100));
    }
}

fn spawn_app(session: &Session, exe: &Path) -> Result<std::process::Child> {
    let mut cmd = session.wine();
    cmd.arg(exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    cmd.spawn().map_err(|e| format!("카카오톡 실행 실패: {e}"))
}

fn supervise(session: &Session, exe: &Path) -> Result<()> {
    let log = session.paths.log();
    let mut early_failures = 0u32;
    let mut restarts: Vec<Instant> = Vec::new();
    loop {
        log_line(&log, &format!("카카오톡 시작: {}", exe.display()));
        let log_offset = fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
        let started = Instant::now();
        let status = spawn_app(session, exe)?
            .wait()
            .map_err(|e| format!("카카오톡 대기 실패: {e}"))?;
        let ran = started.elapsed();

        if status.success() {
            // 업데이트 등으로 카카오톡이 스스로 다시 떴다면 그것까지 끝나기를 기다린다.
            session.wait_server();
            log_line(&log, "정상 종료");
            return Ok(());
        }

        let scene = crash::scene(&session.paths);
        // 크래시 정보가 로그에 다 적힐 시간을 준 뒤 남은 프로세스를 정리한다.
        if !session.wait_idle(Duration::from_secs(15)) {
            session.kill();
        }
        let run_log = read_run_log(&log, log_offset);
        let reason = crash_reason(&String::from_utf8_lossy(&run_log)).unwrap_or_else(|| describe(status));
        log_line(&log, &format!("비정상 종료 ({}초 실행): {reason}", ran.as_secs()));
        crash::record(session, exe, scene, ran, describe(status), reason.clone(), &run_log);

        let give_up = if ran < EARLY_EXIT {
            early_failures += 1;
            early_failures >= MAX_EARLY_FAILURES
        } else {
            early_failures = 0;
            restarts.retain(|at| at.elapsed() < RESTART_WINDOW);
            restarts.push(Instant::now());
            restarts.len() > MAX_RESTARTS
        };
        if give_up {
            let message = format!(
                "카카오톡이 계속 비정상 종료되어 다시 실행하지 않습니다. 원인: {reason}\n로그: {}",
                log.display()
            );
            notify(&message);
            return Err(message);
        }
        notify("카카오톡이 비정상 종료되어 다시 실행합니다.");
        sleep(Duration::from_secs(2));
    }
}

fn describe(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("종료 코드 {code}"),
        (None, Some(signal)) => format!("신호 {signal}"),
        (None, None) => "알 수 없는 종료".to_string(),
    }
}

/// 이번 실행 구간의 로그. 아주 길면 끝부분만 읽는다.
fn read_run_log(log: &Path, offset: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Ok(mut file) = File::open(log) {
        let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        let start = offset.max(len.saturating_sub(512 * 1024));
        if file.seek(SeekFrom::Start(start)).is_ok() {
            let _ = file.read_to_end(&mut bytes);
        }
    }
    bytes
}

/// 로그에서 크래시 원인 줄을 찾는다.
fn crash_reason(run_log: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "Unhandled exception",
        "Unhandled page fault",
        "_wassert",
        "abnormal program termination",
    ];
    run_log
        .lines()
        .find(|line| MARKERS.iter().any(|marker| line.contains(marker)))
        .map(|line| line.trim().chars().take(240).collect())
}

fn log_line(log: &Path, message: &str) {
    let time = crate::date(&["+%F %T"]);
    if let Ok(mut file) = File::options().create(true).append(true).open(log) {
        let _ = writeln!(file, "=== [{time}] {message} ===");
    }
}

fn rotate_log(log: &Path) {
    if fs::metadata(log).is_ok_and(|meta| meta.len() > LOG_MAX_BYTES) {
        let _ = fs::rename(log, log.with_extension("log.1"));
    }
}

fn notify(message: &str) {
    eprintln!("{message}");
    let _ = Command::new("notify-send").args(["-a", "KakaoTalk", "카카오톡", message]).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_reason_is_the_first_marker_line() {
        let log = "0024:err:ole:something\n  0114:err:seh:NtRaiseException Unhandled exception code c0000005 flags 0\nlater";
        assert_eq!(
            crash_reason(log).as_deref(),
            Some("0114:err:seh:NtRaiseException Unhandled exception code c0000005 flags 0")
        );
        assert_eq!(crash_reason("pci id for fd 18: 10de:2216"), None);
    }
}
