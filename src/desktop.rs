//! 앱 메뉴 등록: .desktop 파일을 만들고 카카오톡 실행 파일에서 아이콘을 꺼낸다.

use std::env;
use std::fs;
use std::path::Path;

use crate::Result;
use crate::paths::Paths;

pub fn integrate(paths: &Paths, exe: &Path) -> Result<()> {
    let icon = paths.icon();
    let has_icon = match extract_icon(exe) {
        Some(png) => fs::write(&icon, png).is_ok(),
        None => icon.is_file(),
    };

    let launcher = env::current_exe().map_err(|e| format!("런처 경로 확인 실패: {e}"))?;
    // Wine 창의 WM_CLASS 는 실행 파일 이름(소문자)이다. 창이 이 항목 아이콘으로 묶이게 한다.
    let wm_class = exe
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "kakaotalk.exe".to_string());

    let mut entry = String::from("[Desktop Entry]\nType=Application\n");
    entry.push_str("Name=KakaoTalk\nName[ko]=카카오톡\n");
    entry.push_str("Comment=KakaoTalk for Ubuntu (unofficial launcher)\n");
    entry.push_str(&format!("Exec={} run\n", quote_exec(&launcher.to_string_lossy())));
    if has_icon {
        entry.push_str(&format!("Icon={}\n", icon.display()));
    }
    entry.push_str("Terminal=false\nCategories=Network;InstantMessaging;\n");
    entry.push_str(&format!("StartupWMClass={wm_class}\nStartupNotify=true\n"));

    let path = paths.desktop_entry();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("앱 메뉴 폴더 생성 실패: {e}"))?;
    }
    fs::write(&path, entry).map_err(|e| format!("앱 메뉴 등록 실패: {e}"))
}

/// 앱 메뉴 항목이 없거나 다른 위치의 런처를 가리키면 다시 만든다. (런처 파일을 옮긴 경우)
pub fn ensure(paths: &Paths, exe: &Path) {
    let Ok(launcher) = env::current_exe() else {
        return;
    };
    let exec = format!("Exec={} run\n", quote_exec(&launcher.to_string_lossy()));
    let current = fs::read_to_string(paths.desktop_entry()).unwrap_or_default();
    if !current.contains(&exec) {
        let _ = integrate(paths, exe);
    }
}

pub fn remove(paths: &Paths) {
    let _ = fs::remove_file(paths.desktop_entry());
}

/// .desktop 의 Exec 값 규칙에 맞게 따옴표로 감싼다.
fn quote_exec(arg: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in arg.chars() {
        if matches!(ch, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

/// PE 파일의 리소스에서 가장 큰 아이콘을 PNG로 꺼낸다.
fn extract_icon(exe: &Path) -> Option<Vec<u8>> {
    let data = fs::read(exe).ok()?;
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at =
        |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);

    let pe = u32_at(0x3c)?;
    if data.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let section_count = u16_at(pe + 6)?;
    let optional = pe + 24;
    let optional_size = u16_at(pe + 20)?;
    // 데이터 디렉터리 시작 위치는 64비트(PE32+)와 32비트가 다르다. 리소스는 세 번째 항목.
    let directories = optional + if u16_at(optional)? == 0x20b { 112 } else { 96 };
    let resource_rva = u32_at(directories + 8 * 2)?;
    let sections = optional + optional_size;
    let offset_of = |rva: usize| -> Option<usize> {
        (0..section_count).find_map(|index| {
            let section = sections + 40 * index;
            let span = u32_at(section + 8)?.max(u32_at(section + 16)?);
            let start = u32_at(section + 12)?;
            (rva >= start && rva < start + span).then(|| Some(rva - start + u32_at(section + 20)?))?
        })
    };
    let base = offset_of(resource_rva)?;
    // 리소스 폴더: 16바이트 머리말 뒤에 (이름/ID, 위치) 8바이트 항목들. 위치 최상위 비트는 하위 폴더 표시.
    let entries = |dir: usize| -> Option<Vec<(usize, usize)>> {
        let count = u16_at(base + dir + 12)? + u16_at(base + dir + 14)?;
        (0..count)
            .map(|index| {
                let entry = base + dir + 16 + 8 * index;
                Some((u32_at(entry)?, u32_at(entry + 4)?))
            })
            .collect()
    };
    const SUBDIR: usize = 0x8000_0000;
    const RT_ICON: usize = 3;

    let mut best: Option<(usize, &[u8])> = None;
    for (kind, kind_dir) in entries(0)? {
        if kind != RT_ICON || kind_dir & SUBDIR == 0 {
            continue;
        }
        for (_, icon_dir) in entries(kind_dir & !SUBDIR)? {
            if icon_dir & SUBDIR == 0 {
                continue;
            }
            for (_, leaf) in entries(icon_dir & !SUBDIR)? {
                if leaf & SUBDIR != 0 {
                    continue;
                }
                let start = offset_of(u32_at(base + leaf)?)?;
                let image = data.get(start..start + u32_at(base + leaf + 4)?)?;
                let width = icon_width(image).unwrap_or(0);
                if best.is_none_or(|(w, b)| (width, image.len()) > (w, b.len())) {
                    best = Some((width, image));
                }
            }
        }
    }
    let (_, image) = best?;
    if image.starts_with(b"\x89PNG") { Some(image.to_vec()) } else { dib_to_png(image) }
}

fn icon_width(image: &[u8]) -> Option<usize> {
    if image.starts_with(b"\x89PNG") {
        let b = image.get(16..20)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    } else {
        let b = image.get(4..8)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
}

/// 32비트 색상 아이콘(아래에서 위로 저장된 BGRA)을 PNG로 바꾼다.
fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let header = u32_at(0)?;
    let width = u32_at(4)?;
    let height = u32_at(8)? / 2; // 높이는 투명 마스크 몫까지 두 배로 적혀 있다
    let bits = dib.get(14..16).map(|b| u16::from_le_bytes([b[0], b[1]]))?;
    if bits != 32 || width == 0 || height == 0 || width > 1024 || height > 1024 {
        return None;
    }
    let pixels = dib.get(header..header + width * height * 4)?;
    let opaque = pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    let mut rgba = Vec::with_capacity(pixels.len());
    for row in pixels.chunks_exact(width * 4).rev() {
        for p in row.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[p[2], p[1], p[0], if opaque { 255 } else { p[3] }]);
        }
    }
    Some(encode_png(width as u32, height as u32, &rgba))
}

/// 압축하지 않는 최소 PNG 인코더.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + height as usize);
    for row in rgba.chunks_exact(width as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        zlib.push(blocks.peek().is_none() as u8);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut png, b"IHDR", &header);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    png.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(body);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_icon_becomes_png_with_rows_flipped() {
        // 2x2 크기의 32비트 아이콘. DIB는 아래 줄부터 BGRA 순서로 저장한다.
        let mut dib = Vec::new();
        dib.extend_from_slice(&40u32.to_le_bytes()); // 머리말 크기
        dib.extend_from_slice(&2u32.to_le_bytes()); // 너비
        dib.extend_from_slice(&4u32.to_le_bytes()); // 높이 (투명 마스크 몫까지 두 배)
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes()); // 색상 비트 수
        dib.extend_from_slice(&[0u8; 24]);
        dib.extend_from_slice(&[0, 0, 255, 255, 255, 0, 0, 255]); // 아래 줄: 빨강, 파랑
        dib.extend_from_slice(&[0, 255, 0, 255, 255, 255, 255, 128]); // 위 줄: 초록, 반투명 흰색

        let png = dib_to_png(&dib).expect("32비트 아이콘은 변환되어야 한다");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(icon_width(&png), Some(2));
        // 서명(8) + IHDR(25) + IDAT 머리말(8) + zlib 머리말(2) + 블록 머리말(5) 다음이 픽셀 데이터
        let pixels = &png[48..66];
        let expected = [
            0, 0, 255, 0, 255, 255, 255, 255, 128, // 위 줄: 초록, 반투명 흰색
            0, 255, 0, 0, 255, 0, 0, 255, 255, // 아래 줄: 빨강, 파랑
        ];
        assert_eq!(pixels, expected);
    }

    #[test]
    fn exec_value_is_quoted() {
        assert_eq!(quote_exec("/opt/my app/$x"), "\"/opt/my app/\\$x\"");
    }
}
