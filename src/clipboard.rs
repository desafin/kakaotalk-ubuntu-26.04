//! 클립보드 이미지 변환: 다른 프로그램에서 복사한 이미지를 카카오톡에 붙여넣을 수 있게 한다.
//!
//! GNOME 스크린샷처럼 클립보드에 PNG(`image/png`)만 올리는 프로그램이 많다. Wine은 PNG를
//! Windows 비트맵으로 바꿔 주지 않고, 비트맵으로 받아들이는 형식은 `image/bmp`뿐이라서
//! 카카오톡에서는 붙여넣을 이미지가 없는 것으로 보인다. 그래서 카카오톡이 떠 있는 동안
//! 클립보드를 지켜보다가, PNG는 있는데 BMP가 없는 이미지가 올라오면 내용을 가져와 BMP를
//! 덧붙인 뒤 클립보드 주인 자리를 넘겨받아 두 형식을 함께 내놓는다.
//! (원래 주인이 함께 내놓던 이미지 아닌 형식은 넘겨받지 않는다.)

use std::collections::VecDeque;
use std::error::Error;
use std::io::Cursor;
use std::rc::Rc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask,
    GetPropertyReply, PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
    SelectionRequestEvent, Timestamp, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

use crate::Result;

type Fallible<T> = std::result::Result<T, Box<dyn Error>>;

/// 이보다 큰 데이터는 X 요청 하나에 담지 않고 이 크기로 나눠 보낸다(INCR 규약).
const CHUNK: usize = 1 << 20;
/// 클립보드 주인의 응답을 기다리는 시간.
const TIMEOUT: Duration = Duration::from_secs(3);
/// 다 받아 가지 않고 멈춘 전송은 이 시간이 지나면 버린다.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(60);
/// 주인 자리를 내준 직후 같은 이미지가 다시 올라오면, 클립보드 관리자 같은 다른 프로그램이
/// 되가져간 것이다. 서로 끝없이 빼앗지 않도록 이 시간 안에는 다시 넘겨받지 않는다.
const CONTEST: Duration = Duration::from_secs(2);
/// 받아들이는 이미지의 최대 픽셀 수. (8K 화면 전체보다 넉넉한 크기)
const MAX_PIXELS: usize = 80_000_000;

/// 클립보드를 지켜보며 변환한다. X 서버와의 연결이 끊길 때까지 돌아오지 않는다.
/// 이미지 하나를 바꾸지 못한 것처럼 계속할 수 있는 문제는 `report`로 알린다.
pub fn run(report: &dyn Fn(&str)) -> Result<()> {
    let mut bridge = Bridge::connect("CLIPBOARD").map_err(|e| e.to_string())?;
    bridge.serve(report).map_err(|e| e.to_string())
}

struct Atoms {
    targets: Atom,
    incr: Atom,
    png: Atom,
    bmp: Atom,
    /// 데이터를 받아 올 때 쓰는 우리 창의 속성
    inbox: Atom,
}

/// 우리가 클립보드 주인으로서 내놓는 내용.
struct Held {
    /// PNG의 SHA-256. 같은 이미지를 두고 다투는지 알아보는 데 쓴다.
    hash: [u8; 32],
    /// (형식, 데이터)
    entries: Vec<(Atom, Rc<[u8]>)>,
}

/// 나눠 보내는 중인 데이터.
struct Transfer {
    requestor: Window,
    property: Atom,
    kind: Atom,
    data: Rc<[u8]>,
    sent: usize,
    touched: Instant,
}

struct Bridge {
    conn: RustConnection,
    window: Window,
    selection: Atom,
    atoms: Atoms,
    held: Option<Held>,
    transfers: Vec<Transfer>,
    /// 다른 응답을 기다리는 동안 들어와서 나중에 처리할 이벤트
    backlog: VecDeque<Event>,
    /// 마지막으로 내놓았던 PNG의 해시와 주인 자리를 내준 시각
    lost: Option<([u8; 32], Instant)>,
}

impl Bridge {
    fn connect(selection: &str) -> Fallible<Bridge> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        // 화면에 보이지 않는 창. 클립보드 주인이 되고 데이터를 주고받는 데 쓴다.
        let window = conn.generate_id()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let atom = |name: &str| -> Fallible<Atom> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let selection = atom(selection)?;
        let atoms = Atoms {
            targets: atom("TARGETS")?,
            incr: atom("INCR")?,
            png: atom("image/png")?,
            bmp: atom("image/bmp")?,
            inbox: atom("KAKAOTALK_UBUNTU_CLIPBOARD")?,
        };
        // 클립보드 주인이 바뀔 때마다 알려 달라고 한다.
        conn.xfixes_query_version(5, 0)?.reply()?;
        conn.xfixes_select_selection_input(window, selection, SelectionEventMask::SET_SELECTION_OWNER)?;
        conn.flush()?;
        Ok(Bridge {
            conn,
            window,
            selection,
            atoms,
            held: None,
            transfers: Vec::new(),
            backlog: VecDeque::new(),
            lost: None,
        })
    }

    fn serve(&mut self, report: &dyn Fn(&str)) -> Fallible<()> {
        // 시작할 때 이미 올라와 있는 이미지도 바꿔 둔다.
        let owner = self.conn.get_selection_owner(self.selection)?.reply()?.owner;
        if owner != NONE && owner != self.window {
            self.adopt_or_report(CURRENT_TIME, report);
        }
        loop {
            let event = match self.backlog.pop_front() {
                Some(event) => event,
                None => self.conn.wait_for_event()?,
            };
            match event {
                Event::XfixesSelectionNotify(e)
                    if e.selection == self.selection && e.owner != NONE && e.owner != self.window =>
                {
                    self.adopt_or_report(e.selection_timestamp, report);
                }
                Event::SelectionClear(e) if e.selection == self.selection => {
                    if let Some(held) = self.held.take() {
                        self.lost = Some((held.hash, Instant::now()));
                    }
                }
                Event::SelectionRequest(e) => self.answer(e)?,
                Event::PropertyNotify(e) if e.state == Property::DELETE => self.send_next(e.window, e.atom)?,
                // 받아 가던 프로그램의 창이 사라졌으면 그 전송은 버린다.
                Event::Error(e) => self.transfers.retain(|transfer| transfer.requestor != e.bad_value),
                _ => {}
            }
        }
    }

    fn adopt_or_report(&mut self, time: Timestamp, report: &dyn Fn(&str)) {
        if let Err(error) = self.adopt(time) {
            report(&format!("클립보드 이미지를 변환하지 못했습니다: {error}"));
        }
    }

    /// 지금 클립보드에 PNG는 있고 BMP는 없으면, PNG를 가져와 BMP를 덧붙여 주인 자리를 넘겨받는다.
    ///
    /// `time`은 지금 주인이 자리를 잡은 시각이다. 그 시각으로 자리를 요청하면, 그 사이 다른
    /// 프로그램이 새로 복사했을 때 X 서버가 우리 요청을 무시하므로 새 내용을 덮어쓰지 않는다.
    fn adopt(&mut self, time: Timestamp) -> Fallible<()> {
        let Some(targets) = self.fetch(self.atoms.targets)? else {
            return Ok(());
        };
        let targets: Vec<Atom> =
            targets.as_chunks::<4>().0.iter().map(|bytes| Atom::from_ne_bytes(*bytes)).collect();
        if !targets.contains(&self.atoms.png) || targets.contains(&self.atoms.bmp) {
            return Ok(());
        }
        let Some(png) = self.fetch(self.atoms.png)? else {
            return Ok(());
        };
        let hash: [u8; 32] = Sha256::digest(&png).into();
        if self.lost.is_some_and(|(lost, at)| lost == hash && at.elapsed() < CONTEST) {
            return Ok(());
        }
        let bmp = png_to_bmp(&png)?;
        let entries = vec![(self.atoms.png, png.into()), (self.atoms.bmp, bmp.into())];
        self.own(Held { hash, entries }, time)?;
        Ok(())
    }

    /// 클립보드 주인이 된다. 다른 프로그램이 더 나중에 주인이 되어 있으면 실패한다.
    fn own(&mut self, held: Held, time: Timestamp) -> Fallible<bool> {
        self.conn.set_selection_owner(self.window, self.selection, time)?;
        let owned = self.conn.get_selection_owner(self.selection)?.reply()?.owner == self.window;
        if owned {
            self.held = Some(held);
        }
        Ok(owned)
    }

    /// 클립보드 주인에게서 한 형식의 데이터를 받아 온다. 주인이 그 형식을 주지 못하면 None.
    fn fetch(&mut self, target: Atom) -> Fallible<Option<Vec<u8>>> {
        let (window, inbox) = (self.window, self.atoms.inbox);
        self.conn.convert_selection(window, self.selection, target, inbox, CURRENT_TIME)?;
        self.conn.flush()?;
        let stored = self.wait(|event| match event {
            Event::SelectionNotify(e) if e.requestor == window && e.target == target => Some(e.property),
            _ => None,
        })?;
        if stored == NONE {
            return Ok(None);
        }
        let first = self.take_inbox()?;
        if first.type_ != self.atoms.incr {
            return Ok(Some(first.value));
        }
        // 큰 데이터는 나눠서 온다(INCR). 우리가 속성을 읽고 지울 때마다 주인이 다음 조각을
        // 같은 속성에 쓰고, 길이 0인 조각으로 끝을 알린다.
        let mut data = Vec::new();
        loop {
            self.wait(|event| match event {
                Event::PropertyNotify(e)
                    if e.window == window && e.atom == inbox && e.state == Property::NEW_VALUE =>
                {
                    Some(())
                }
                _ => None,
            })?;
            let chunk = self.take_inbox()?.value;
            if chunk.is_empty() {
                return Ok(Some(data));
            }
            data.extend_from_slice(&chunk);
        }
    }

    /// 받은 데이터를 읽으면서 속성을 지운다.
    fn take_inbox(&self) -> Fallible<GetPropertyReply> {
        Ok(self.conn.get_property(true, self.window, self.atoms.inbox, AtomEnum::ANY, 0, u32::MAX)?.reply()?)
    }

    /// `pick`이 고르는 이벤트가 올 때까지 기다린다. 그동안 온 다른 이벤트는 나중에 처리하게 모아 둔다.
    fn wait<T>(&mut self, mut pick: impl FnMut(&Event) -> Option<T>) -> Fallible<T> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.conn.poll_for_event()? {
                Some(event) => {
                    if let Some(found) = pick(&event) {
                        return Ok(found);
                    }
                    // 우리 창의 속성 변화는 받아 오는 중에만 뜻이 있으므로 모아 두지 않는다.
                    if !matches!(&event, Event::PropertyNotify(e) if e.window == self.window) {
                        self.backlog.push_back(event);
                    }
                }
                None if Instant::now() >= deadline => return Err("클립보드 주인이 응답하지 않습니다".into()),
                None => sleep(Duration::from_millis(2)),
            }
        }
    }

    /// 다른 프로그램의 붙여넣기 요청에 답한다.
    fn answer(&mut self, request: SelectionRequestEvent) -> Fallible<()> {
        // 오래된 프로그램은 받을 속성을 비워 보낸다. 그때는 형식 이름을 속성으로 쓴다.
        let property = if request.property == NONE { request.target } else { request.property };
        let entries = match &self.held {
            Some(held) if request.selection == self.selection => held.entries.as_slice(),
            _ => &[],
        };
        let mut stored = NONE;
        if request.target == self.atoms.targets && !entries.is_empty() {
            let mut list = vec![self.atoms.targets];
            list.extend(entries.iter().map(|(target, _)| *target));
            self.conn.change_property32(PropMode::REPLACE, request.requestor, property, AtomEnum::ATOM, &list)?;
            stored = property;
        } else if let Some((kind, data)) = entries.iter().find(|(target, _)| *target == request.target) {
            if data.len() <= CHUNK {
                self.conn.change_property8(PropMode::REPLACE, request.requestor, property, *kind, data)?;
            } else {
                // 크기만 먼저 알리고, 받는 쪽이 속성을 지울 때마다 한 조각씩 쓴다.
                let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
                self.conn.change_window_attributes(request.requestor, &watch)?;
                let size = [data.len() as u32];
                self.conn.change_property32(PropMode::REPLACE, request.requestor, property, self.atoms.incr, &size)?;
                self.transfers.retain(|transfer| transfer.touched.elapsed() < TRANSFER_TIMEOUT);
                self.transfers.push(Transfer {
                    requestor: request.requestor,
                    property,
                    kind: *kind,
                    data: data.clone(),
                    sent: 0,
                    touched: Instant::now(),
                });
            }
            stored = property;
        }
        // 속성이 NONE 이면 그 형식은 줄 수 없다는 뜻이다.
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: stored,
        };
        self.conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    /// 받는 쪽이 앞 조각을 읽고 지웠으면 다음 조각을 쓴다. 다 보낸 뒤에는 길이 0인 조각으로 끝을 알린다.
    fn send_next(&mut self, requestor: Window, property: Atom) -> Fallible<()> {
        let Some(index) =
            self.transfers.iter().position(|t| t.requestor == requestor && t.property == property)
        else {
            return Ok(());
        };
        let transfer = &mut self.transfers[index];
        let end = (transfer.sent + CHUNK).min(transfer.data.len());
        let chunk = &transfer.data[transfer.sent..end];
        self.conn.change_property8(PropMode::REPLACE, requestor, property, transfer.kind, chunk)?;
        self.conn.flush()?;
        if chunk.is_empty() {
            self.transfers.remove(index);
        } else {
            transfer.sent = end;
            transfer.touched = Instant::now();
        }
        Ok(())
    }
}

/// PNG를 Wine이 읽는 24비트 BMP 파일로 바꾼다.
fn png_to_bmp(png: &[u8]) -> Fallible<Vec<u8>> {
    // 디코더가 쓸 메모리 한도. 받아들이는 가장 큰 이미지를 풀 수 있는 만큼만 준다.
    let limits = png::Limits { bytes: MAX_PIXELS * 4 };
    let mut decoder = png::Decoder::new_with_limits(Cursor::new(png), limits);
    // 색상표·16비트 같은 변형을 8비트 회색조나 RGB(알파가 있을 수 있음)로 통일한다.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    if info.width as usize * info.height as usize > MAX_PIXELS {
        return Err(format!("이미지가 너무 큽니다 ({}x{})", info.width, info.height).into());
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("이미지가 너무 큽니다")?];
    let frame = reader.next_frame(&mut pixels)?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let channels = frame.color_type.samples();
    let has_alpha = channels % 2 == 0;

    const HEADERS: usize = 14 + 40;
    let stride = (width * 3).next_multiple_of(4); // 한 줄은 4바이트 단위로 채운다
    let mut bmp = Vec::with_capacity(HEADERS + stride * height);
    // 파일 머리말
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&((HEADERS + stride * height) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&(HEADERS as u32).to_le_bytes());
    // 비트맵 정보 (BITMAPINFOHEADER)
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(width as i32).to_le_bytes());
    bmp.extend_from_slice(&(height as i32).to_le_bytes()); // 양수면 아래 줄부터 저장한다는 뜻
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]); // 압축 없음
    bmp.extend_from_slice(&((stride * height) as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 16]); // 해상도와 색상표는 쓰지 않는다

    for row in pixels[..frame.line_size * height].chunks_exact(frame.line_size).rev() {
        for pixel in row.chunks_exact(channels) {
            let [red, green, blue] = if channels <= 2 { [pixel[0]; 3] } else { [pixel[0], pixel[1], pixel[2]] };
            // BMP에는 투명도가 없으므로 투명한 부분은 흰 바탕에 겹친다.
            let alpha = if has_alpha { pixel[channels - 1] as u32 } else { 255 };
            let on_white = |color: u8| ((color as u32 * alpha + 255 * (255 - alpha)) / 255) as u8;
            bmp.extend_from_slice(&[on_white(blue), on_white(green), on_white(red)]);
        }
        bmp.resize(bmp.len() + stride - width * 3, 0);
    }
    Ok(bmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(width: u32, height: u32, color: png::ColorType, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
        writer.finish().unwrap();
        bytes
    }

    #[test]
    fn png_becomes_bottom_up_bgr_bmp() {
        // 위 줄: 빨강, 반투명 검정 / 아래 줄: 파랑, 완전히 투명
        let rgba = [255, 0, 0, 255, 0, 0, 0, 51, 0, 0, 255, 255, 9, 9, 9, 0];
        let bmp = png_to_bmp(&encode_png(2, 2, png::ColorType::Rgba, &rgba)).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp.len(), 54 + 8 * 2); // 한 줄은 6바이트 + 채움 2바이트
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, bmp.len());
        assert_eq!(bmp[18..26], [2, 0, 0, 0, 2, 0, 0, 0]); // 너비, 높이
        assert_eq!(bmp[28], 24);
        let expected = [
            255, 0, 0, 255, 255, 255, 0, 0, // 아래 줄: 파랑, 흰색(투명)
            0, 0, 255, 204, 204, 204, 0, 0, // 위 줄: 빨강, 밝은 회색(반투명 검정)
        ];
        assert_eq!(bmp[54..], expected);
    }

    #[test]
    fn grayscale_png_is_expanded() {
        let bmp = png_to_bmp(&encode_png(1, 1, png::ColorType::Grayscale, &[77])).unwrap();
        assert_eq!(bmp[54..], [77, 77, 77, 0]);
    }

    /// 실제 X 서버에서 세 프로그램 역할을 나눠 맡아 본다: PNG만 내놓는 프로그램, 변환기,
    /// 붙여넣는 프로그램. 사용자의 클립보드를 건드리지 않도록 시험 전용 선택 이름을 쓴다.
    #[test]
    fn png_only_selection_gains_bmp() {
        let name = format!("KAKAOTALK_UBUNTU_TEST_{}", std::process::id());
        let Ok(mut client) = Bridge::connect(&name) else {
            return; // X 서버가 없는 곳(CI)에서는 건너뛴다
        };
        // 압축되지 않는 무늬라서 PNG도 한 조각 크기를 넘는다. 받기와 보내기 모두 INCR을 탄다.
        let (width, height) = (800u32, 600u32);
        let mut seed = 1u32;
        let noise: Vec<u8> = (0..width * height * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let png = encode_png(width, height, png::ColorType::Rgb, &noise);
        assert!(png.len() > CHUNK);

        let (ready, started) = std::sync::mpsc::channel();
        let converter_name = name.clone();
        std::thread::spawn(move || {
            let mut bridge = Bridge::connect(&converter_name).unwrap();
            ready.send(()).unwrap();
            let _ = bridge.serve(&|_| {});
        });
        started.recv().unwrap();
        let source_png = png.clone();
        std::thread::spawn(move || {
            let mut source = Bridge::connect(&name).unwrap();
            let entries = vec![(source.atoms.png, source_png.into())];
            assert!(source.own(Held { hash: [0; 32], entries }, CURRENT_TIME).unwrap());
            let _ = source.serve(&|_| {});
        });

        let deadline = Instant::now() + Duration::from_secs(20);
        let bmp = loop {
            assert!(Instant::now() < deadline, "변환기가 BMP를 내놓지 않았다");
            let targets = client.fetch(client.atoms.targets).ok().flatten().unwrap_or_default();
            let offered = targets.as_chunks::<4>().0.iter().any(|b| Atom::from_ne_bytes(*b) == client.atoms.bmp);
            if offered && let Ok(Some(bmp)) = client.fetch(client.atoms.bmp) {
                break bmp;
            }
            sleep(Duration::from_millis(20));
        };
        assert_eq!(bmp.len(), 54 + (width * height * 3) as usize);
        // BMP의 맨 아래 줄 첫 픽셀(B, G, R)은 원본 마지막 줄의 첫 픽셀이다.
        let last_row = ((height - 1) * width * 3) as usize;
        assert_eq!(bmp[54..57], [noise[last_row + 2], noise[last_row + 1], noise[last_row]]);
        // 원래의 PNG도 그대로 받을 수 있어야 한다.
        assert_eq!(client.fetch(client.atoms.png).unwrap().unwrap(), png);
    }
}
