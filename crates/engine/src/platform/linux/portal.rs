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
    global_shortcuts::{GlobalShortcuts, NewShortcut},
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use futures_core::Stream;
use pipewire::{self as pw, spa, stream::StreamState};
use spa::{
    buffer::meta::{MetaRegion, MetaVideoCrop},
    param::{
        ParamType,
        format::{FormatProperties, MediaSubtype, MediaType},
        video::{VideoFormat, VideoInfoRaw},
    },
    pod::{Object, Pod, Property, Value, serialize::PodSerializer},
    utils::{Direction, Fraction, Id, Rectangle, SpaTypes},
};
use std::{
    fs,
    io::{Cursor, Write},
    os::{fd::OwnedFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    pin::pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    task::{Context, Waker},
    thread::{self, JoinHandle},
    time::Duration,
};

/// The first display on Wayland: what was shared last, or the dialog when nothing was kept.
pub const DISPLAY: &str = "portal";
/// The second display, offered once a choice is kept: always ask again.
pub const CHOOSE: &str = "portal:choose";
/// The user may take their time with the dialog, but PipeWire answers at once after it.
const NEGOTIATION: Duration = Duration::from_secs(10);

/// The portal hands out a token that lets the next recording skip the dialog.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);
/// Where the token is kept between runs; unset keeps it for this run only.
static TOKEN_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Keeps the user's choice in `path` so the next run of OPR can skip the dialog too.
/// shortcut: the token is readable by any program of the same user, as OBS keeps its own; a
/// sandboxed build would keep it in the sandbox.
pub fn keep_portal_choice(path: PathBuf) {
    *TOKEN.lock().unwrap_or_else(PoisonError::into_inner) = recall(&path);
    let _ = TOKEN_FILE.set(path);
}

/// Asks the desktop's GlobalShortcuts portal for `shortcuts`: (id, description, preferred trigger in
/// the XDG notation, such as `CTRL+ALT+r`). The desktop may show a dialog and bind other keys or
/// none. `bound` gets the (id, keys as the desktop describes them) pairs; then `pressed` runs on a
/// thread of its own with the id of every press, for as long as the program runs. Fails only when
/// that thread cannot start.
/// shortcut: keys changed later in the desktop's settings are not reported back, so the hint shown
/// may go stale until the next start.
pub fn bind_shortcuts(
    shortcuts: Vec<(String, String, Option<String>)>,
    bound: impl FnOnce(Result<Vec<(String, String)>>) + Send + 'static,
    pressed: impl Fn(&str) + Send + 'static,
) -> Result<()> {
    let mut bound = Some(bound);
    thread::Builder::new().name("opr-shortcuts".into()).spawn(move || {
        let outcome = pollster::block_on(listen(&shortcuts, &mut bound, &pressed));
        if let (Err(e), Some(bound)) = (outcome, bound.take()) {
            bound(Err(shortcut_error(e)));
        }
    })?;
    Ok(())
}

async fn listen(
    shortcuts: &[(String, String, Option<String>)],
    bound: &mut Option<impl FnOnce(Result<Vec<(String, String)>>)>,
    pressed: &impl Fn(&str),
) -> ashpd::Result<()> {
    let portal = GlobalShortcuts::new().await?;
    // Subscribed before binding so that no press is lost in between.
    let mut presses = pin!(portal.receive_activated().await?);
    let session = portal.create_session(Default::default()).await?;
    let wanted: Vec<_> = shortcuts
        .iter()
        .map(|(id, what, keys)| NewShortcut::new(id.as_str(), what.as_str()).preferred_trigger(keys.as_deref()))
        .collect();
    let response = portal.bind_shortcuts(&session, &wanted, None, Default::default()).await?.response()?;
    let keys = response.shortcuts().iter().map(|s| (s.id().to_owned(), s.trigger_description().to_owned())).collect();
    if let Some(bound) = bound.take() {
        bound(Ok(keys));
    }
    while let Some(press) = std::future::poll_fn(|cx| presses.as_mut().poll_next(cx)).await {
        pressed(press.shortcut_id());
    }
    drop(session);
    Ok(())
}

fn shortcut_error(e: ashpd::Error) -> Error {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            Error::platform("Asking the desktop for global shortcuts", "the dialog was closed")
        }
        ashpd::Error::PortalNotFound(_) => {
            Error::Unsupported("this desktop offers no global shortcuts to applications".into())
        }
        e => Error::platform("Asking the desktop for global shortcuts", e),
    }
}

/// Whether a choice is kept, so the dialog would not show.
pub fn has_choice() -> bool {
    TOKEN.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

fn recall(path: &Path) -> Option<String> {
    let token = fs::read_to_string(path).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Best effort: a choice not kept only brings the dialog back.
fn keep(path: &Path, token: Option<&str>) {
    let Some(token) = token else {
        let _ = fs::remove_file(path);
        return;
    };
    let tmp = path.with_extension("tmp");
    let written = path.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| {
        let _ = fs::remove_file(&tmp);
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(token.as_bytes())
    });
    if written.and_then(|()| fs::rename(&tmp, path)).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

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
    /// Dropping the sender closes the session.
    session: Option<(mpsc::Sender<()>, JoinHandle<()>)>,
}

impl Capture {
    /// Shows the portal dialog and waits for it. The first picture tells the size: only it says
    /// which part of the buffer a shared window fills.
    pub fn open(request: &VideoRequest) -> Result<Self> {
        let (region, display) = match &request.source {
            Source::Display(d) => (None, d),
            Source::Region(d, rect) => (Some(*rect), d),
            Source::Window(_) => {
                return Err(Error::Unsupported("on Wayland windows are chosen in the system dialog".into()));
            }
        };
        let (session, node, remote) =
            pollster::block_on(start(request.cursor, display == CHOOSE)).map_err(portal_error)?;
        let latest = Arc::new(Mutex::new(Latest::default()));
        let (done, done_rx) = mpsc::channel();
        let hold = {
            let latest = latest.clone();
            thread::Builder::new().name("opr-portal".into()).spawn(move || hold(session, &latest, &done_rx))?
        };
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
            Err(_) => return Err(Error::platform("Starting screen sharing", "PipeWire sent no picture")),
        };
        Ok(Self {
            latest,
            size,
            front: Vec::new(),
            seen: 0,
            quit: Some(quit),
            thread: Some(thread),
            session: Some((done, hold)),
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
        if let Some((done, hold)) = self.session.take() {
            drop(done);
            let _ = hold.join();
        }
    }
}

/// Keeps the portal session until `done` is dropped. "Stop sharing" on the desktop only suspends the
/// PipeWire stream, which also happens for other reasons; the session's signal is what tells.
fn hold(session: Session<Screencast>, latest: &Mutex<Latest>, done: &mpsc::Receiver<()>) {
    if let Ok(closed) = pollster::block_on(session.receive_closed()) {
        let mut closed = pin!(closed);
        while let Err(RecvTimeoutError::Timeout) = done.recv_timeout(Duration::from_millis(100)) {
            if closed.as_mut().poll_next(&mut Context::from_waker(Waker::noop())).is_ready() {
                latest.lock().unwrap_or_else(PoisonError::into_inner).ended = true;
                return;
            }
        }
    }
    let _ = done.recv();
    // Ends the compositor's "screen is being shared" indicator.
    let _ = pollster::block_on(session.close());
}

async fn start(cursor: bool, ask: bool) -> ashpd::Result<(Session<Screencast>, u32, OwnedFd)> {
    let portal = Screencast::new().await?;
    let session = portal.create_session(Default::default()).await?;
    let modes = portal.available_cursor_modes().await.unwrap_or_default();
    let mode = if cursor && modes.contains(CursorMode::EMBEDDED) { CursorMode::EMBEDDED } else { CursorMode::HIDDEN };
    let token = if ask { None } else { TOKEN.lock().unwrap_or_else(PoisonError::into_inner).clone() };
    let options = SelectSourcesOptions::default()
        .set_cursor_mode(mode)
        .set_sources(SourceType::MONITOR | SourceType::WINDOW)
        .set_multiple(false)
        .set_persist_mode(PersistMode::Application)
        .set_restore_token(token.as_deref());
    portal.select_sources(&session, options).await?;
    let started = portal.start(&session, None, Default::default()).await?.response()?;
    let kept = started.restore_token().map(str::to_owned);
    if let Some(path) = TOKEN_FILE.get() {
        keep(path, kept.as_deref());
    }
    *TOKEN.lock().unwrap_or_else(PoisonError::into_inner) = kept;
    let node = started.streams().first().ok_or(ashpd::Error::NoResponse)?.pipe_wire_node_id();
    let remote = portal.open_pipe_wire_remote(&session, Default::default()).await?;
    Ok((session, node, remote))
}

fn portal_error(e: ashpd::Error) -> Error {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            Error::platform("Starting screen sharing", "nothing was chosen in the system dialog")
        }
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
    /// Told the size of the first picture, or why there is none.
    ready: Sender<Result<(u32, u32)>>,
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

    let (region, latest, mut ready) = (work.region, work.latest, Some(work.ready));
    let ending = main_loop.clone();
    // Without this the compositor keeps the part that a shared window fills to itself.
    let crop_meta = pod(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(spa::sys::SPA_PARAM_META_type, Value::Id(Id(spa::sys::SPA_META_VideoCrop))),
            Property::new(spa::sys::SPA_PARAM_META_size, Value::Int(size_of::<MetaRegion>() as i32)),
        ],
    })?;
    let _listener = stream
        // The user data is the picture size, once the compositor has settled the format.
        .add_local_listener_with_user_data((0, 0))
        .state_changed(move |_, _, _, state| {
            if matches!(state, StreamState::Error(_) | StreamState::Unconnected) {
                // The user stopped sharing, or the shared window closed.
                ending.quit();
            }
        })
        .param_changed(move |stream, negotiated, id, param| {
            let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) else { return };
            let mut info = VideoInfoRaw::new();
            if info.parse(param).is_err() {
                return;
            }
            let Rectangle { width, height } = info.size();
            *negotiated = (width, height);
            if let Some(meta) = Pod::from_bytes(&crop_meta) {
                let _ = stream.update_params(&mut [meta]); // refused: whole buffers are recorded
            }
        })
        .process(move |stream, negotiated| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let filled = buffer.find_meta::<MetaVideoCrop>().map(MetaVideoCrop::meta_region).filter(|m| m.is_valid());
            let filled = filled.map(|m| (m.position(), m.size()));
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (offset, size, stride) = (data.chunk().offset() as usize, data.chunk().size(), data.chunk().stride());
            let Some(bytes) = data.data().filter(|_| size > 0) else { return };
            let (w, h) = *negotiated;
            let stride = if stride > 0 { stride as usize } else { w as usize * 4 };
            let filled = filled.map(|(at, size)| Rect { x: at.x, y: at.y, w: size.width, h: size.height });
            let Some(area) = visible((w, h), filled, region) else {
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Err(Error::SourceClosed));
                }
                return;
            };
            let mut latest = latest.lock().unwrap_or_else(PoisonError::into_inner);
            if copy_rows(&bytes[offset.min(bytes.len())..], stride, area, &mut latest.bgra) {
                latest.size = (area.w, area.h);
                latest.number += 1;
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(latest.size));
                }
            }
        })
        .register()?;

    let formats = [VideoFormat::BGRx, VideoFormat::BGRA];
    let format = pod(spa::pod::object!(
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
    ))?;
    let mut params = [Pod::from_bytes(&format).ok_or(pw::Error::CreationFailed)?];
    let flags = pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS;
    stream.connect(Direction::Input, Some(work.node), flags, &mut params)?;
    main_loop.run();
    Ok(())
}

fn pod(object: Object) -> std::result::Result<Vec<u8>, pw::Error> {
    let written = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object));
    Ok(written.map_err(|_| pw::Error::CreationFailed)?.0.into_inner())
}

/// The part of a buffer of `size` to record: `filled` is where a shared window is, `region` what
/// the user asked for.
fn visible(size: (u32, u32), filled: Option<Rect>, region: Option<Rect>) -> Option<Rect> {
    let whole = Rect { x: 0, y: 0, w: size.0, h: size.1 };
    let filled = filled.map_or(Some(whole), |r| r.intersect(whole))?;
    region.map_or(Some(filled), |r| r.intersect(filled))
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
    fn only_the_shared_window_and_the_region_are_recorded() {
        let r = |x, y, w, h| Some(Rect { x, y, w, h });
        let visible = |filled, region| visible((1920, 1080), filled, region);
        assert_eq!(visible(None, None), r(0, 0, 1920, 1080));
        assert_eq!(visible(None, r(100, 50, 200, 100)), r(100, 50, 200, 100));
        assert_eq!(visible(None, r(1800, 1000, 200, 200)), r(1800, 1000, 120, 80));
        assert_eq!(visible(None, r(-10, -10, 30, 30)), r(0, 0, 20, 20));
        assert_eq!(visible(None, r(2000, 0, 10, 10)), None);
        // GNOME puts a shared window into the corner of a buffer as large as the screen.
        assert_eq!(visible(r(0, 0, 974, 589), None), r(0, 0, 974, 589));
        assert_eq!(visible(r(0, 0, 974, 589), r(900, 0, 200, 600)), r(900, 0, 74, 589));
    }

    #[test]
    fn a_kept_choice_survives_a_restart() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("opr-portal-{}", std::process::id())).join("portal-token");
        assert_eq!(recall(&path), None, "nothing kept yet");
        keep(&path, Some("abc"));
        assert_eq!(recall(&path).as_deref(), Some("abc"));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600, "only the user reads it");
        keep(&path, None);
        assert_eq!(recall(&path), None, "a choice the portal did not keep is forgotten");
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
