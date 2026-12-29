//! 리눅스용 카카오톡 전용 런처.
//!
//! Wine 런타임과 한글 환경(로케일, 글꼴, 입력기)을 알아서 준비하고,
//! 카카오톡을 설치·실행·감시한다.

mod clipboard;
mod crash;
mod desktop;
mod doctor;
mod installer;
mod korean;
mod paths;
mod prefix;
mod run;
mod screenshot;
mod session;
mod wine;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use paths::Paths;
use session::Session;
use wine::Wine;

pub type Result<T> = std::result::Result<T, String>;

const USAGE: &str = "\
Ubuntu 26.04용 카카오톡 런처 (비공식)

사용법:
  kakaotalk-ubuntu install <KakaoTalk_Setup.exe> [--silent]
        카카오톡을 설치합니다. Wine과 한글 환경은 자동으로 준비합니다.
        --silent  설치 화면 없이 설치합니다.
  kakaotalk-ubuntu run        카카오톡을 실행합니다. 비정상 종료되면 다시 실행합니다.
  kakaotalk-ubuntu stop       카카오톡을 종료합니다.
  kakaotalk-ubuntu doctor     한글·입력기·Wine 환경과 크래시 이력을 점검합니다.
  kakaotalk-ubuntu screenshot 카카오톡 창을 PNG로 저장합니다. (문제 상황 기록용)
  kakaotalk-ubuntu uninstall --yes
        카카오톡과 이 PC에 저장된 대화 데이터를 모두 삭제합니다.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("install") => install(&args[1..]),
        Some("run") => run::run(),
        Some("stop") => stop(),
        Some("doctor") => doctor::report(),
        Some("screenshot") => screenshot::command(),
        Some("uninstall") => uninstall(&args[1..]),
        Some("help" | "--help" | "-h") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("알 수 없는 명령: {other}\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("오류: {message}");
            ExitCode::FAILURE
        }
    }
}

/// `date` 명령의 출력. 현지 시각을 형식에 맞춰 얻는 데 쓴다. (예: `date(&["+%F %T"])`)
pub fn date(args: &[&str]) -> String {
    Command::new("date")
        .args(args)
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default()
}

fn install(args: &[String]) -> Result<()> {
    let mut silent = false;
    let mut setup: Option<PathBuf> = None;
    for arg in args {
        match arg.as_str() {
            "--silent" => silent = true,
            option if option.starts_with('-') => return Err(format!("알 수 없는 옵션: {option}")),
            path => setup = Some(PathBuf::from(path)),
        }
    }
    let setup = setup.ok_or("설치 파일 경로가 필요합니다: kakaotalk-ubuntu install <KakaoTalk_Setup.exe>")?;
    let setup = fs::canonicalize(&setup).map_err(|e| format!("{}: {e}", setup.display()))?;

    let (supported, os) = doctor::supported_os();
    if !supported {
        eprintln!("경고: {os} 은(는) 확인된 환경이 아닙니다. 이 런처는 Ubuntu 26.04에서만 확인했습니다.");
    }

    let info = installer::inspect(&setup)?;
    println!("설치 파일: {} ({} MB)", setup.display(), info.size >> 20);
    println!("  SHA-256: {}", info.sha256);

    let paths = Paths::new()?;
    let wine = Wine::ensure(&paths)?;
    println!("Wine: {}", wine.version().unwrap_or_else(|| wine.root.display().to_string()));

    let session = Session::open(paths, wine);
    if session.server_running() {
        return Err("카카오톡이 실행 중입니다. 먼저 종료하세요: kakaotalk-ubuntu stop".into());
    }

    let fonts = korean::detect_fonts();
    match &session.locale_error {
        None => println!("한국어 로케일: 준비됨"),
        Some(error) => eprintln!("경고: {error}\n  해결: sudo locale-gen ko_KR.UTF-8"),
    }
    match &fonts {
        Some(fonts) => println!("한글 글꼴: {}", fonts.sans),
        None => eprintln!("경고: 한글 글꼴이 없어 글자가 네모로 보일 수 있습니다.\n  해결: sudo apt install fonts-noto-cjk"),
    }
    match &session.xmodifiers {
        Some(value) => println!("입력기: {value}"),
        None => eprintln!("경고: 실행 중인 입력기를 찾지 못했습니다. 한글을 입력할 수 없습니다."),
    }

    prefix::ensure(&session)?;
    prefix::apply_tweaks(&session, fonts.as_ref())?;
    prefix::link_fonts(&session, fonts.as_ref());

    println!("카카오톡을 설치하는 중...");
    installer::run_setup(&session, &setup, silent)?;
    let exe = installer::find_app(&session.paths.prefix()).ok_or_else(|| {
        format!(
            "설치가 끝났지만 카카오톡 실행 파일을 찾지 못했습니다. 로그: {}",
            session.paths.log().display()
        )
    })?;
    desktop::integrate(&session.paths, &exe)?;

    println!("설치 완료: {}", exe.display());
    println!("실행: kakaotalk-ubuntu run  (또는 앱 메뉴의 카카오톡)");
    Ok(())
}

fn stop() -> Result<()> {
    let paths = Paths::new()?;
    let Some(wine) = Wine::locate(&paths) else {
        return Ok(());
    };
    run::stop_supervisor(&paths);
    let session = Session::open(paths, wine);
    if session.server_running() {
        session.kill();
        println!("카카오톡을 종료했습니다.");
    } else {
        println!("실행 중인 카카오톡이 없습니다.");
    }
    Ok(())
}

fn uninstall(args: &[String]) -> Result<()> {
    let paths = Paths::new()?;
    if !args.iter().any(|arg| arg == "--yes") {
        return Err(format!(
            "{} 을(를) 지웁니다. 이 PC에 저장된 카카오톡 로그인과 대화 데이터가 모두 삭제됩니다.\n\
             계속하려면: kakaotalk-ubuntu uninstall --yes",
            paths.data.display()
        ));
    }
    run::stop_supervisor(&paths);
    if let Some(wine) = Wine::locate(&paths) {
        let session = Session::open(Paths::new()?, wine);
        if session.server_running() {
            session.kill();
        }
    }
    desktop::remove(&paths);
    for dir in [&paths.data, &paths.state, &paths.cache] {
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(|e| format!("{} 삭제 실패: {e}", dir.display()))?;
        }
    }
    println!("삭제했습니다.");
    Ok(())
}
