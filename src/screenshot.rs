//! 카카오톡 창을 PNG로 저장한다. 화면이 깨지거나 멈췄을 때 그 상태를 남겨 두기 위한 것이다.

use std::error::Error;
use std::fs::{self, File};
use std::io::BufWriter;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use x11rb::connection::Connection;
use x11rb::protocol::composite::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, ImageFormat, ImageOrder, MapState, Window};
use x11rb::rust_connection::RustConnection;

use crate::Result;
use crate::crash;
use crate::paths::{self, Paths};

/// `screenshot` 명령으로 찍은 것은 최근 이만큼만 둔다.
const KEEP: usize = 50;

type Fallible<T> = std::result::Result<T, Box<dyn Error>>;

pub struct Shot {
    pub path: PathBuf,
    pub title: String,
    pub width: u16,
    pub height: u16,
}

/// `screenshot` 명령: 지금 떠 있는 카카오톡 창을 모두 찍는다.
pub fn command() -> Result<()> {
    let paths = Paths::new()?;
    let dir = paths.screenshot_dir();
    let stamp = crash::stamp(&crate::date(&["+%F %T"]));
    let shots = capture(&paths.prefix(), &dir, &stamp)?;
    if shots.is_empty() {
        return Err("찍을 카카오톡 창이 없습니다. 실행 중이 아니거나 창이 모두 닫혀(트레이) 있습니다.".into());
    }
    for shot in &shots {
        println!("{}  ({}, {}x{})", shot.path.display(), shot.title, shot.width, shot.height);
    }
    crash::prune(&dir, KEEP);
    Ok(())
}

/// 이 프리픽스의 Wine 프로그램이 띄운 보이는 창을 모두 `dir/<stamp>-<번호>.png`로 저장한다.
pub fn capture(prefix: &Path, dir: &Path, stamp: &str) -> Result<Vec<Shot>> {
    capture_windows(prefix, dir, stamp).map_err(|e| format!("창을 찍지 못했습니다: {e}"))
}

fn capture_windows(prefix: &Path, dir: &Path, stamp: &str) -> Fallible<Vec<Shot>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let atom = |name: &str| -> Fallible<u32> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let (client_list, wm_pid) = (atom("_NET_CLIENT_LIST")?, atom("_NET_WM_PID")?);
    let (wm_name, utf8_string) = (atom("_NET_WM_NAME")?, atom("UTF8_STRING")?);
    // 가려지거나 화면 밖으로 나간 부분까지 읽으려면 합성(Composite) 확장이 있어야 한다.
    let composite = conn.composite_query_version(0, 4).ok().and_then(|cookie| cookie.reply().ok()).is_some();

    let windows: Vec<Window> = conn
        .get_property(false, root, client_list, AtomEnum::WINDOW, 0, 4096)?
        .reply()?
        .value32()
        .map(Iterator::collect)
        .unwrap_or_default();

    let mut shots = Vec::new();
    for window in windows {
        let pid = conn
            .get_property(false, window, wm_pid, AtomEnum::CARDINAL, 0, 1)?
            .reply()
            .ok()
            .and_then(|reply| reply.value32()?.next());
        if !pid.is_some_and(|pid| runs_in_prefix(pid, prefix)) {
            continue;
        }
        // 찍는 사이에 창이 닫힐 수 있다. 그런 창은 건너뛰고 나머지를 계속 찍는다.
        let Ok(Some(image)) = grab(&conn, window, composite) else {
            continue;
        };
        let title = conn
            .get_property(false, window, wm_name, utf8_string, 0, 256)?
            .reply()
            .map(|reply| String::from_utf8_lossy(&reply.value).into_owned())
            .unwrap_or_default();
        paths::create_private_dir(dir)?;
        let path = dir.join(format!("{stamp}-{}.png", shots.len() + 1));
        save_png(&path, &image)?;
        shots.push(Shot { path, title, width: image.width, height: image.height });
    }
    Ok(shots)
}

/// 창을 띄운 프로세스가 이 프리픽스의 Wine 프로그램인지 환경 변수로 확인한다.
fn runs_in_prefix(pid: u32, prefix: &Path) -> bool {
    let Ok(environ) = fs::read(format!("/proc/{pid}/environ")) else {
        return false;
    };
    let wanted = [b"WINEPREFIX=", prefix.as_os_str().as_bytes()].concat();
    environ.split(|&byte| byte == 0).any(|variable| variable == wanted)
}

struct Image {
    width: u16,
    height: u16,
    rgb: Vec<u8>,
}

/// 창 하나의 내용을 읽는다. 화면에 보이지 않는 창이면 None.
fn grab(conn: &RustConnection, window: Window, composite: bool) -> Fallible<Option<Image>> {
    if conn.get_window_attributes(window)?.reply()?.map_state != MapState::VIEWABLE {
        return Ok(None);
    }
    let geometry = conn.get_geometry(window)?.reply()?;
    let (width, height) = (geometry.width, geometry.height);

    // 합성되는 창은 창 픽스맵에서 읽는다. 다른 창에 가려졌거나 화면 밖에 걸쳐 있어도 온전히 나온다.
    // 합성되지 않는 창이면 화면에서 직접 읽는다.
    let pixmap = conn.generate_id()?;
    let named = composite && conn.composite_name_window_pixmap(window, pixmap)?.check().is_ok();
    let source = if named { pixmap } else { window };
    let reply = conn.get_image(ImageFormat::Z_PIXMAP, source, 0, 0, width, height, !0)?.reply();
    if named {
        conn.free_pixmap(pixmap)?;
    }
    let reply = reply?;

    let setup = conn.setup();
    let bits = setup.pixmap_formats.iter().find(|f| f.depth == reply.depth).map(|f| f.bits_per_pixel);
    if setup.image_byte_order != ImageOrder::LSB_FIRST || bits != Some(32) {
        return Err("지원하지 않는 화면 색 형식입니다".into());
    }
    Ok(Some(Image { width, height, rgb: bgrx_to_rgb(&reply.data) }))
}

/// X 서버가 주는 픽셀은 파랑, 초록, 빨강, 안 쓰는 바이트 순서다.
fn bgrx_to_rgb(data: &[u8]) -> Vec<u8> {
    data.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect()
}

fn save_png(path: &Path, image: &Image) -> Fallible<()> {
    // 대화 내용이 찍힐 수 있으므로 본인만 읽을 수 있게 만든다.
    let file = File::options().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), image.width.into(), image.height.into());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.rgb)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_pixels_become_rgb() {
        assert_eq!(bgrx_to_rgb(&[1, 2, 3, 0, 10, 20, 30, 255]), [3, 2, 1, 30, 20, 10]);
    }

    #[test]
    fn process_is_matched_by_its_wine_prefix() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .env("WINEPREFIX", "/tmp/카카오톡 프리픽스")
            .spawn()
            .expect("sleep 실행");
        // 막 띄운 프로세스는 프로그램이 올라올 때까지 환경이 비어 보이므로 잠깐 기다린다.
        let ours = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            runs_in_prefix(child.id(), Path::new("/tmp/카카오톡 프리픽스"))
        });
        let other = runs_in_prefix(child.id(), Path::new("/tmp/카카오톡"));
        let _ = child.kill();
        let _ = child.wait();
        assert!(ours);
        assert!(!other);
    }
}
