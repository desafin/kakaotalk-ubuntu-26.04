//! Wine을 실행할 때 쓰는 환경 묶음. 모든 Wine 명령이 같은 프리픽스와 한글 환경을 쓰게 한다.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::korean::{self, LOCALE, Locale};
use crate::Result;
use crate::paths::Paths;
use crate::report::Reporter;
use crate::wine::Wine;

pub struct Session {
    pub paths: Paths,
    pub wine: Wine,
    pub locale: Option<Locale>,
    pub locale_error: Option<String>,
    pub xmodifiers: Option<String>,
}

impl Session {
    pub fn open(paths: Paths, wine: Wine) -> Session {
        let (locale, locale_error) = match korean::ensure_locale(&paths) {
            Ok(locale) => (Some(locale), None),
            Err(error) => (None, Some(error)),
        };
        Session { paths, wine, locale, locale_error, xmodifiers: korean::xmodifiers() }
    }

    fn apply_env(&self, cmd: &mut Command) {
        let mut path = OsString::from(self.wine.root.join("bin"));
        if let Some(current) = env::var_os("PATH") {
            path.push(":");
            path.push(current);
        }
        cmd.env("PATH", path)
            .env("WINEPREFIX", self.paths.prefix())
            .env("WINESERVER", self.wine.server())
            // Wine이 앱 메뉴 항목을 따로 만들지 않게 하고, Mono/Gecko 설치 창을 띄우지 않게 한다.
            .env("WINEDLLOVERRIDES", "winemenubuilder.exe=d;mscoree=d;mshtml=d")
            .env(
                "WINEDEBUG",
                env::var("KAKAOTALK_UBUNTU_WINEDEBUG").unwrap_or_else(|_| "fixme-all".into()),
            )
            // Qt6 카카오톡은 기본으로 Direct3D로 그린다. Wine에서는 OpenGL 경로를 쓴다.
            .env("QSG_RHI_BACKEND", env::var("QSG_RHI_BACKEND").unwrap_or_else(|_| "opengl".into()))
            // 그래픽 드라이버 탐색 경고가 로그를 채우지 않게 한다. (Wine 자체의 오류 줄은 그대로 남는다)
            .env("EGL_LOG_LEVEL", "fatal")
            // 한글 입력(XIM)은 X11 드라이버에서만 되므로 Wayland 드라이버를 쓰지 않게 한다.
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WINEARCH")
            .env_remove("WINELOADER")
            .env_remove("WINEDLLPATH");
        if let Some(locale) = &self.locale {
            cmd.env("LANG", LOCALE).env("LC_ALL", LOCALE).env_remove("LANGUAGE");
            if let Some(locpath) = &locale.locpath {
                cmd.env("LOCPATH", locpath);
            }
        }
        if let Some(xmodifiers) = &self.xmodifiers {
            cmd.env("XMODIFIERS", xmodifiers);
        }
    }

    /// `wine` 명령. 출력은 로그 파일로 보낸다.
    pub fn wine(&self) -> Command {
        let mut cmd = Command::new(self.wine.bin());
        self.apply_env(&mut cmd);
        cmd.stdin(Stdio::null()).stdout(self.log_stdio()).stderr(self.log_stdio());
        cmd
    }

    /// 명령을 실행하고 끝나기를 기다린다. 그동안 진행 창에서 취소하면 프리픽스의 프로그램을
    /// 모두 끝내고 취소 오류를 돌려준다.
    pub fn wait(&self, cmd: &mut Command, report: &mut Reporter) -> Result<ExitStatus> {
        let mut child = cmd.spawn().map_err(|e| format!("Wine 실행 실패: {e}"))?;
        loop {
            if let Some(status) = child.try_wait().map_err(|e| format!("Wine 대기 실패: {e}"))? {
                return Ok(status);
            }
            if let Err(cancelled) = report.check() {
                let _ = child.kill();
                let _ = child.wait();
                self.kill();
                return Err(cancelled);
            }
            sleep(Duration::from_millis(200));
        }
    }

    fn wineserver(&self) -> Command {
        let mut cmd = Command::new(self.wine.server());
        self.apply_env(&mut cmd);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    fn log_stdio(&self) -> Stdio {
        let _ = fs::create_dir_all(&self.paths.state);
        File::options()
            .create(true)
            .append(true)
            .open(self.paths.log())
            .map(Stdio::from)
            .unwrap_or_else(|_| Stdio::null())
    }

    /// 이 프리픽스의 wineserver가 쓰는 폴더. wineserver는 이 폴더를 작업 폴더로 삼는다.
    fn server_dir(&self) -> Option<PathBuf> {
        let meta = fs::metadata(self.paths.prefix()).ok()?;
        Some(PathBuf::from(format!(
            "/tmp/.wine-{}/server-{:x}-{:x}",
            meta.uid(),
            meta.dev(),
            meta.ino()
        )))
    }

    /// 이 프리픽스에서 Wine 프로그램이 돌고 있는지.
    pub fn server_running(&self) -> bool {
        let Some(server_dir) = self.server_dir() else {
            return false;
        };
        let Ok(entries) = fs::read_dir("/proc") else {
            return false;
        };
        entries.flatten().any(|entry| {
            let proc_dir = entry.path();
            fs::read_to_string(proc_dir.join("comm")).is_ok_and(|comm| comm.trim() == "wineserver")
                && fs::read_link(proc_dir.join("cwd")).is_ok_and(|cwd| cwd == server_dir)
        })
    }

    /// 프리픽스의 모든 프로그램이 끝날 때까지 최대 `timeout` 동안 기다린다. 끝났으면 true.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.server_running() {
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(250));
        }
        true
    }

    /// 프리픽스의 모든 프로그램이 끝날 때까지 기한 없이 기다린다.
    pub fn wait_server(&self) {
        let _ = self.wineserver().arg("-w").status();
    }

    /// 프리픽스의 모든 프로그램을 끝낸다.
    pub fn kill(&self) {
        let _ = self.wineserver().arg("-k").status();
        self.wait_idle(Duration::from_secs(10));
    }
}
