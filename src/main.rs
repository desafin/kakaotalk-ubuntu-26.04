//! 리눅스용 카카오톡 전용 런처.
//!
//! Wine 런타임과 한글 환경(로케일, 글꼴, 입력기)을 알아서 준비하고,
//! 카카오톡을 설치·실행·감시한다.

mod clipboard;
mod crash;
mod desktop;
mod doctor;
mod gui;
mod installer;
mod korean;
mod paths;
mod prefix;
mod report;
mod run;
mod screenshot;
mod session;
mod wine;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use gui::{Answer, ProgressDialog};
use paths::Paths;
use report::{CANCELLED, Reporter};
use session::Session;
use wine::Wine;

pub type Result<T> = std::result::Result<T, String>;

const USAGE: &str = "\
Ubuntu 26.04용 카카오톡 런처 (비공식)

사용법:
  kakaotalk-ubuntu            설치되어 있으면 카카오톡을 실행합니다. 아니면 설치 파일을
                              고르는 창을 열고, 설치가 끝나면 바로 실행합니다.
  kakaotalk-ubuntu install <KakaoTalk_Setup.exe> [--silent]
        터미널에서 설치합니다. Wine과 한글 환경은 자동으로 준비합니다.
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
        None => start(),
        Some("help" | "--help" | "-h") => {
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

    let exe = installer::install(&setup, silent, &mut Reporter::terminal())?;
    println!("설치 완료: {}", exe.display());
    println!("실행: kakaotalk-ubuntu  (또는 앱 메뉴의 카카오톡)");
    Ok(())
}

/// 인자 없이 실행했을 때. 설치되어 있으면 실행하고, 아니면 설치 파일을 고르는 창을 띄운다.
fn start() -> Result<()> {
    let paths = Paths::new()?;
    if Wine::locate(&paths).is_some() && installer::find_app(&paths.prefix()).is_some() {
        return run::run();
    }
    if !gui::available() {
        print!("{USAGE}");
        return Err("카카오톡이 설치되어 있지 않고, 설치 창을 띄울 수 없습니다 (그래픽 세션이 아니거나 \
                    zenity가 없습니다). 위의 install 명령으로 설치하세요."
            .into());
    }
    match install_with_dialogs(&paths) {
        Ok(true) => run::run(),
        Ok(false) => Ok(()),
        Err(error) => {
            gui::error(&error);
            Err(error)
        }
    }
}

/// 창으로 설치 파일을 고르게 하고 설치한다. 설치했으면 true, 사용자가 그만뒀으면 false.
fn install_with_dialogs(paths: &Paths) -> Result<bool> {
    // 내려받기 폴더에 설치 파일이 이미 있으면 고르는 수고 없이 바로 쓸 수 있게 한다.
    let downloads = gui::downloads_dir(&paths.home);
    let found = gui::newest_setup(&downloads)
        .and_then(|path| installer::inspect(&path).ok().map(|info| (path, info)));

    let mut intro = String::from("카카오톡이 아직 설치되어 있지 않습니다.\n\n");
    match &found {
        Some((path, info)) => {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
            let modified = date(&["-r", &path.to_string_lossy(), "+%F %R"]);
            intro.push_str(&format!(
                "내려받기 폴더에서 카카오톡 설치 파일을 찾았습니다.\n\n    {name}\n    {} MB, {modified}\n\n\
                 이 파일로 설치할까요?",
                info.size >> 20
            ));
        }
        None => intro.push_str(
            "카카오톡 공식 사이트에서 받은 Windows용 설치 파일(KakaoTalk_Setup.exe)을 골라 주세요.",
        ),
    }
    intro.push_str(
        "\n\nWine과 한글 환경은 자동으로 준비합니다. 처음 설치는 Wine을 내려받느라(약 83MB) \
         몇 분 걸릴 수 있습니다.",
    );
    let (supported, os) = doctor::supported_os();
    if !supported {
        intro.push_str(&format!(
            "\n\n주의: {os} 은(는) 확인된 환경이 아닙니다. 이 런처는 Ubuntu 26.04에서만 확인했습니다."
        ));
    }
    let answer = match &found {
        Some(_) => gui::ask(&intro, "이 파일로 설치", Some("다른 파일 고르기"), "닫기"),
        None => gui::ask(&intro, "설치 파일 고르기", None, "닫기"),
    };
    let setup = match (answer, found) {
        (Answer::Cancel, _) => return Ok(false),
        (Answer::Ok, Some((path, _))) => path,
        _ => {
            let mut folder = downloads.is_dir().then_some(downloads);
            loop {
                let Some(picked) = gui::pick_setup(folder.as_deref())? else {
                    return Ok(false);
                };
                match installer::inspect(&picked) {
                    Ok(_) => break picked,
                    // 잘못 골랐으면 이유를 알려 주고 같은 폴더에서 다시 고르게 한다.
                    Err(error) => {
                        gui::error(&error);
                        folder = picked.parent().map(Path::to_path_buf);
                    }
                }
            }
        }
    };

    let mut report = Reporter::with_dialog(ProgressDialog::open("설치를 준비하는 중...")?);
    let result = installer::install(&setup, true, &mut report);
    let warnings = report.finish();
    match result {
        Ok(_) => {
            if !warnings.is_empty() {
                gui::warning(&warnings.join("\n\n"));
            }
            Ok(true)
        }
        Err(error) if error == CANCELLED => Ok(false),
        Err(error) => Err(error),
    }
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
