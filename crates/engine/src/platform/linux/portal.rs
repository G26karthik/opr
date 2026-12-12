//! Wayland screen capture. The xdg-desktop-portal ScreenCast dialog lets the user pick the source;
//! PipeWire delivers its pictures in shared memory, which the PipeWire thread crops and copies.
//! DMA-BUF is not requested: the formats offered carry no modifier, so compositors fall back to
//! shared memory.

use crate::{
    Error, Result,
    frame::{FrameView, PixelFormat, Rect},
    platform::{Source, VideoRequest},
    video::CpuCapture,
};
use ashpd::desktop::{
    PersistMode, Session,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use pipewire::{self as pw, spa, stream::StreamState};
use spa::{
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{Pod, Value, serialize::PodSerializer},
    utils::{Direction, Fraction, Rectangle, SpaTypes},
};
use std::{
    io::Cursor,
    os::fd::OwnedFd,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// The only display on Wayland: the dialog does the choosing.
pub const DISPLAY: &str = "portal";
/// The user may take their time with the dialog, but PipeWire answers at once after it.
const NEGOTIATION: Duration = Duration::from_secs(10);

/// The portal hands out a token that lets the next recording of this run skip the dialog.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);

/// The newest picture, cropped to the requested region.
#[derive(Default)]
struct Latest {
    bgra: Vec<u8>,
    size: (u32, u32),
    number: u64,
    ended: bool,
}

pub struct Capture {
    latest: Arc<Mutex<Latest>>,
    size: (u32, u32),
    /// Swapped with `Latest::bgra` when a new picture is taken, so the PipeWire thread never waits
    /// for a conversion.
    front: Vec<u8>,
    seen: u64,
    quit: Option<pw::channel::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    session: Option<Session<Screencast>>,
}

impl Capture {
    /// Shows the portal dialog and waits for it; the screen size is known once PipeWire has settled
    /// the format.
    pub fn open(request: &VideoRequest) -> Result<Self> {
        let region = match &request.source {
            Source::Display(_) => None,
            Source::Region(_, rect) => Some(*rect),
            Source::Window(_) => {
                return Err(Error::Unsupported("on Wayland windows are chosen in the system dialog".into()));
            }
        };
        let (session, node, remote) = pollster::block_on(start(request.cursor)).map_err(portal_error)?;
        let latest = Arc::new(Mutex::new(Latest::default()));
        let (quit, quit_rx) = pw::channel::channel();
        let (ready, negotiated) = mpsc::channel();
        let thread = {
            let latest = latest.clone();
            let work = Work { remote, node, region, fps: request.fps, latest, ready };
            thread::Builder::new().name("opr-pipewire".into()).spawn(move || run(work, quit_rx))?
        };
        let size = match negotiated.recv_timeout(NEGOTIATION) {
            Ok(Ok(size)) => size,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(Error::platform("Starting screen sharing", "PipeWire sent no picture format")),
        };
        Ok(Self {
            latest,
            size,
            front: Vec::new(),
            seen: 0,
            quit: Some(quit),
            thread: Some(thread),
            session: Some(session),
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }
}

impl CpuCapture for Capture {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if latest.ended {
            return Err(Error::SourceClosed);
        }
        if latest.number == self.seen {
            return Ok(false);
        }
        self.seen = latest.number;
        std::mem::swap(&mut latest.bgra, &mut self.front);
        let (w, h) = latest.size;
        drop(latest);
        // PipeWire reports no damage here: every picture counts as changed.
        lend(FrameView { format: PixelFormat::Bgra, w, h, stride: w as usize * 4, data: &self.front, dirty: &[] });
        Ok(true)
    }

    fn name(&self) -> String {
        "Wayland portal, PipeWire".into()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(quit) = self.quit.take() {
            let _ = quit.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Closing the session ends the compositor's "screen is being shared" indicator.
        if let Some(session) = self.session.take() {
            let _ = pollster::block_on(session.close());
        }
    }
}

async fn start(cursor: bool) -> ashpd::Result<(Session<Screencast>, u32, OwnedFd)> {
    let portal = Screencast::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let modes = portal.available_cursor_modes().await.unwrap_or_default();
    let mode = if cursor && modes.contains(CursorMode::EMBEDDED) { CursorMode::EMBEDDED } else { CursorMode::HIDDEN };
    let token = TOKEN.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let options = SelectSourcesOptions::default()
        .set_cursor_mode(mode)
        .set_sources(SourceType::MONITOR | SourceType::WINDOW)
        .set_multiple(false)
        .set_persist_mode(PersistMode::Application)
        .set_restore_token(token.as_deref());
    portal.select_sources(&session, options).await?;
    let started = portal.start(&session, None, Default::default()).await?.response()?;
    *TOKEN.lock().unwrap_or_else(PoisonError::into_inner) = started.restore_token().map(str::to_owned);
    let node = started.streams().first().ok_or(ashpd::Error::NoResponse)?.pipe_wire_node_id();
    let remote = portal.open_pipe_wire_remote(&session, Default::default()).await?;
    Ok((session, node, remote))
}

fn portal_error(e: ashpd::Error) -> Error {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => Error::PermissionDenied("screen"),
        ashpd::Error::PortalNotFound(_) => {
            Error::Unsupported("no desktop portal with screen sharing is running".into())
        }
        e => Error::platform("Starting screen sharing", e),
    }
}

/// What the PipeWire thread needs.
struct Work {
    remote: OwnedFd,
    node: u32,
    region: Option<Rect>,
    fps: u32,
    latest: Arc<Mutex<Latest>>,
    /// Told the picture size once the format is settled, or why there will be none.
    ready: Sender<Result<(u32, u32)>>,
}

/// The format, once the compositor has settled it.
struct Negotiated {
    size: (u32, u32),
}

fn run(work: Work, quit: pw::channel::Receiver<()>) {
    let ready = work.ready.clone();
    let latest = work.latest.clone();
    if let Err(e) = stream(work, quit) {
        let _ = ready.send(Err(Error::platform("Starting screen sharing", e)));
    }
    latest.lock().unwrap_or_else(PoisonError::into_inner).ended = true;
}

fn stream(work: Work, quit: pw::channel::Receiver<()>) -> std::result::Result<(), pw::Error> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_fd_rc(work.remote, None)?;
    let properties = pw::properties::properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
    };
    let stream = pw::stream::StreamRc::new(core, "opr", properties)?;
    let _quit = quit.attach(main_loop.loop_(), {
        let main_loop = main_loop.clone();
        move |()| main_loop.quit()
    });

    let (region, latest, ready) = (work.region, work.latest, work.ready);
    let (changed, ending) = (ready.clone(), main_loop.clone());
    let _listener = stream
        .add_local_listener_with_user_data(Negotiated { size: (0, 0) })
        .state_changed(move |_, _, _, state| {
            if matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                // The user stopped sharing, or the shared window closed.
                ending.quit();
            }
        })
        .param_changed(move |_, negotiated, id, param| {
            let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) else { return };
            let mut info = VideoInfoRaw::new();
            if info.parse(param).is_err() {
                return;
            }
            let Rectangle { width, height } = info.size();
            negotiated.size = (width, height);
            let visible = region.map_or(Some(Rect { x: 0, y: 0, w: width, h: height }), |r| crop(r, (width, height)));
            let _ = changed.send(visible.map(|r| (r.w, r.h)).ok_or(Error::SourceClosed));
        })
        .process(move |stream, negotiated| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (offset, size, stride) = (data.chunk().offset() as usize, data.chunk().size(), data.chunk().stride());
            let Some(bytes) = data.data().filter(|_| size > 0) else { return };
            let (w, h) = negotiated.size;
            let stride = if stride > 0 { stride as usize } else { w as usize * 4 };
            let area = region.map_or(Some(Rect { x: 0, y: 0, w, h }), |r| crop(r, (w, h)));
            let mut latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(area) = area
                && copy_rows(&bytes[offset.min(bytes.len())..], stride, area, &mut latest.bgra)
            {
                latest.size = (area.w, area.h);
                latest.number += 1;
            }
        })
        .register()?;

    let formats = [VideoFormat::BGRx, VideoFormat::BGRA];
    let object = spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(FormatProperties::VideoFormat, Choice, Enum, Id, formats[0], formats[0], formats[1]),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle { width: 1920, height: 1080 },
            Rectangle { width: 1, height: 1 },
            Rectangle { width: 16384, height: 16384 }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: work.fps, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 1000, denom: 1 }
        ),
    );
    let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map_err(|_| pw::Error::CreationFailed)?
        .0
        .into_inner();
    let mut params = [Pod::from_bytes(&bytes).ok_or(pw::Error::CreationFailed)?];
    let flags = pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS;
    stream.connect(Direction::Input, Some(work.node), flags, &mut params)?;
    main_loop.run();
    Ok(())
}

/// The part of the requested region that lies inside a picture of `size`.
fn crop(region: Rect, size: (u32, u32)) -> Option<Rect> {
    let (x0, y0) = (region.x.max(0), region.y.max(0));
    let x1 = (region.x.saturating_add_unsigned(region.w)).min(size.0 as i32);
    let y1 = (region.y.saturating_add_unsigned(region.h)).min(size.1 as i32);
    (x1 > x0 && y1 > y0).then(|| Rect { x: x0, y: y0, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
}

/// Copies `area` out of a picture with `stride` bytes per row into `out`, tightly packed. False
/// if the buffer is too short for it.
fn copy_rows(picture: &[u8], stride: usize, area: Rect, out: &mut Vec<u8>) -> bool {
    let (x, y, w, h) = (area.x as usize * 4, area.y as usize, area.w as usize * 4, area.h as usize);
    let last = (y + h - 1) * stride + x + w;
    if picture.len() < last {
        return false;
    }
    out.clear();
    for row in y..y + h {
        out.extend_from_slice(&picture[row * stride + x..][..w]);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a live PipeWire video source without the portal. Needs one that sends BGRx pictures
    /// of at least 110x70 filled with 0x2060e0: set `OPR_TEST_PIPEWIRE_NODE` to its node id.
    #[test]
    fn pipewire_pictures_are_cropped_and_copied() {
        let Some(node) = std::env::var("OPR_TEST_PIPEWIRE_NODE").ok().and_then(|n| n.parse().ok()) else {
            return eprintln!("skipped: no PipeWire video source in OPR_TEST_PIPEWIRE_NODE");
        };
        let socket = std::path::Path::new(&std::env::var_os("XDG_RUNTIME_DIR").unwrap()).join("pipewire-0");
        let remote = OwnedFd::from(std::os::unix::net::UnixStream::connect(socket).unwrap());
        let latest = Arc::new(Mutex::new(Latest::default()));
        let (quit, quit_rx) = pw::channel::channel();
        let (ready, negotiated) = mpsc::channel();
        let region = Some(Rect { x: 10, y: 20, w: 100, h: 50 });
        let work = Work { remote, node, region, fps: 30, latest: latest.clone(), ready };
        let thread = thread::spawn(move || run(work, quit_rx));

        assert_eq!(negotiated.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(), (100, 50));
        for _ in 0..100 {
            if latest.lock().unwrap().number > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        {
            let picture = latest.lock().unwrap();
            assert_eq!((picture.size, picture.bgra.len()), ((100, 50), 100 * 50 * 4));
            assert!(picture.bgra.chunks(4).all(|p| p[..3] == [0xe0, 0x60, 0x20]), "{:?}", &picture.bgra[..4]);
            assert!(!picture.ended);
        }
        quit.send(()).unwrap();
        thread.join().unwrap();
        assert!(latest.lock().unwrap().ended, "the end of the thread is visible to the reader");
    }

    #[test]
    fn a_region_is_cropped_to_the_picture() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(crop(r(100, 50, 200, 100), (1920, 1080)), Some(r(100, 50, 200, 100)));
        assert_eq!(crop(r(1800, 1000, 200, 200), (1920, 1080)), Some(r(1800, 1000, 120, 80)));
        assert_eq!(crop(r(-10, -10, 30, 30), (1920, 1080)), Some(r(0, 0, 20, 20)));
        assert_eq!(crop(r(2000, 0, 10, 10), (1920, 1080)), None);
    }

    #[test]
    fn rows_are_copied_without_the_stride_padding() {
        // 4x3 pixels with 8 bytes of padding per row; pixel (x, y) holds the byte 10 * y + x.
        let stride = 4 * 4 + 8;
        let mut picture = vec![255; stride * 3];
        for y in 0..3 {
            for x in 0..4 {
                picture[y * stride + x * 4..][..4].fill((10 * y + x) as u8);
            }
        }
        let mut out = Vec::new();
        assert!(copy_rows(&picture, stride, Rect { x: 1, y: 1, w: 2, h: 2 }, &mut out));
        assert_eq!(out, [11, 11, 11, 11, 12, 12, 12, 12, 21, 21, 21, 21, 22, 22, 22, 22]);
        assert!(
            !copy_rows(&picture[..stride * 2], stride, Rect { x: 0, y: 0, w: 4, h: 3 }, &mut out),
            "a short buffer is refused"
        );
    }
}
