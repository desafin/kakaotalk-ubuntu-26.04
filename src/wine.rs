//! Wine 런타임 준비: 고정된 빌드를 내려받아 SHA-256을 확인하고 풀어 둔다.

use std::env;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::Result;
use crate::paths::Paths;

/// 32비트 프로그램(카카오톡 설치 프로그램)을 32비트 리눅스 라이브러리 없이 돌릴 수 있는 wow64 빌드.
pub const WINE_NAME: &str = "wine-11.9-amd64-wow64";
const WINE_URL: &str =
    "https://github.com/Kron4ek/Wine-Builds/releases/download/11.9/wine-11.9-amd64-wow64.tar.xz";
const WINE_SHA256: &str = "92e1c1a829752ae20b0f4a2d00f8c234f9ad7b0dec3c533797d9f9f9e71cbed2";

/// 개발·시험용: 이미 풀려 있는 Wine 폴더(`bin/wine`이 든 폴더)를 대신 쓴다.
pub const WINE_OVERRIDE_ENV: &str = "KAKAOTALK_UBUNTU_WINE";

pub struct Wine {
    pub root: PathBuf,
}

impl Wine {
    pub fn bin(&self) -> PathBuf {
        self.root.join("bin/wine")
    }

    pub fn server(&self) -> PathBuf {
        self.root.join("bin/wineserver")
    }

    pub fn version(&self) -> Option<String> {
        let out = Command::new(self.bin()).arg("--version").output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    /// 이미 준비된 Wine을 찾는다. 내려받지는 않는다.
    pub fn locate(paths: &Paths) -> Option<Wine> {
        let candidates = [
            env::var_os(WINE_OVERRIDE_ENV).map(PathBuf::from),
            Some(paths.wine_dir().join(WINE_NAME)),
        ];
        candidates
            .into_iter()
            .flatten()
            .map(|root| Wine { root })
            .find(|wine| wine.bin().is_file() && wine.server().is_file())
    }

    /// 준비된 Wine이 없으면 내려받아 설치한다.
    pub fn ensure(paths: &Paths) -> Result<Wine> {
        if let Some(wine) = Wine::locate(paths) {
            return Ok(wine);
        }
        if let Some(dir) = env::var_os(WINE_OVERRIDE_ENV) {
            return Err(format!(
                "{WINE_OVERRIDE_ENV}={} 에 bin/wine 이 없습니다.",
                Path::new(&dir).display()
            ));
        }

        fs::create_dir_all(&paths.cache).map_err(|e| format!("캐시 폴더 생성 실패: {e}"))?;
        let archive = paths.cache.join(format!("{WINE_NAME}.tar.xz"));
        if !(archive.is_file() && sha256_file(&archive)? == WINE_SHA256) {
            download(WINE_URL, &archive, WINE_SHA256)?;
        }

        let root = paths.wine_dir();
        fs::create_dir_all(&root).map_err(|e| format!("Wine 폴더 생성 실패: {e}"))?;
        let partial = root.join(format!(".{WINE_NAME}.partial"));
        let _ = fs::remove_dir_all(&partial);
        eprintln!("Wine 압축을 푸는 중...");
        extract(&archive, &partial)?;

        // 압축 안의 최상위 폴더 이름과 상관없이 bin/wine 이 든 폴더를 찾는다.
        let unpacked = find_wine_root(&partial)
            .ok_or("내려받은 Wine 압축 안에서 bin/wine 을 찾지 못했습니다.")?;
        let target = root.join(WINE_NAME);
        let _ = fs::remove_dir_all(&target);
        fs::rename(&unpacked, &target).map_err(|e| format!("Wine 설치 실패: {e}"))?;
        let _ = fs::remove_dir_all(&partial);
        let _ = fs::remove_file(&archive);

        Wine::locate(paths).ok_or_else(|| "Wine 설치 후 bin/wine 을 찾지 못했습니다.".to_string())
    }
}

fn find_wine_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("bin/wine").is_file() {
        return Some(dir.to_path_buf());
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.join("bin/wine").is_file())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(|e| format!("{} 열기 실패: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher).map_err(|e| format!("{} 읽기 실패: {e}", path.display()))?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn download(url: &str, dest: &Path, expected_sha256: &str) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(60))
        .build();
    let response = agent.get(url).call().map_err(|e| format!("Wine 내려받기 실패: {e}"))?;
    let total: Option<u64> = response.header("Content-Length").and_then(|v| v.parse().ok());
    let mut reader = response.into_reader();

    let partial = dest.with_extension("part");
    let mut file = File::create(&partial).map_err(|e| format!("파일 생성 실패: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut shown = u64::MAX;
    loop {
        let n = reader.read(&mut buffer).map_err(|e| format!("Wine 내려받기 중단: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).map_err(|e| format!("파일 쓰기 실패: {e}"))?;
        hasher.update(&buffer[..n]);
        done += n as u64;
        let step = done / (4 * 1024 * 1024);
        if step != shown {
            shown = step;
            match total {
                Some(total) if total > 0 => eprint!(
                    "\rWine 내려받는 중... {}% ({}/{} MB)",
                    done * 100 / total,
                    done >> 20,
                    total >> 20
                ),
                _ => eprint!("\rWine 내려받는 중... {} MB", done >> 20),
            }
        }
    }
    eprintln!("\rWine 내려받기 완료 ({} MB)                    ", done >> 20);
    drop(file);

    let actual = format!("{:x}", hasher.finalize());
    if actual != expected_sha256 {
        let _ = fs::remove_file(&partial);
        return Err(format!(
            "내려받은 Wine의 SHA-256이 다릅니다.\n  기대: {expected_sha256}\n  실제: {actual}"
        ));
    }
    fs::rename(&partial, dest).map_err(|e| format!("파일 이동 실패: {e}"))
}

fn extract(archive: &Path, dest: &Path) -> Result<()> {
    let file = File::open(archive).map_err(|e| format!("압축 파일 열기 실패: {e}"))?;
    let decoder = xz2::read::XzDecoder::new(BufReader::new(file));
    tar::Archive::new(decoder)
        .unpack(dest)
        .map_err(|e| format!("Wine 압축 풀기 실패: {e}"))
}
