//! 런처가 쓰는 폴더 위치 (XDG 규칙).

use std::env;
use std::path::PathBuf;

use crate::Result;

pub const APP: &str = "kakaotalk-ubuntu";

pub struct Paths {
    /// Wine 런타임, 프리픽스, 아이콘 등 지워지면 안 되는 데이터
    pub data: PathBuf,
    /// 로그와 잠금 파일
    pub state: PathBuf,
    /// 내려받는 중인 파일
    pub cache: PathBuf,
    pub home: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Paths> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("HOME 환경 변수가 없습니다.")?;
        let xdg = |var: &str, fallback: &str| {
            env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
                .join(APP)
        };
        Ok(Paths {
            data: xdg("XDG_DATA_HOME", ".local/share"),
            state: xdg("XDG_STATE_HOME", ".local/state"),
            cache: xdg("XDG_CACHE_HOME", ".cache"),
            home,
        })
    }

    pub fn prefix(&self) -> PathBuf {
        self.data.join("prefix")
    }

    pub fn wine_dir(&self) -> PathBuf {
        self.data.join("wine")
    }

    pub fn locale_dir(&self) -> PathBuf {
        self.data.join("locale")
    }

    pub fn icon(&self) -> PathBuf {
        self.data.join("kakaotalk.png")
    }

    pub fn tweaks_stamp(&self) -> PathBuf {
        self.data.join("tweaks-stamp")
    }

    pub fn log(&self) -> PathBuf {
        self.state.join("kakaotalk.log")
    }

    pub fn lock(&self) -> PathBuf {
        self.state.join("run.lock")
    }

    pub fn desktop_entry(&self) -> PathBuf {
        let base = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.home.join(".local/share"));
        base.join("applications").join(format!("{APP}.desktop"))
    }
}
