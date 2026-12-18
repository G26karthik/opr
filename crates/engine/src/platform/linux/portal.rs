//! Wayland screen capture. The xdg-desktop-portal ScreenCast dialog lets the user pick the source;
//! PipeWire delivers its pictures in shared memory, which the PipeWire thread crops and copies.
//! DMA-BUF is not requested: the formats offered carry no modifier, so compositors fall back to
//! shared memory.

use crate::{
    Error, Result,
    frame::{FrameView, PixelFormat, Rect},
    platform::{Source, VideoRequest},
    timeline::SECOND,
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
    buffer::{
        ChunkFlags,
        meta::{MetaHeader, MetaRegion, MetaVideoCrop, MetaVideoDamage},
    },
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
    /// The part of the buffer recorded in the newest picture.
    area: Rect,
    /// What changed in the pictures since the reader took one, in picture coordinates. Counts
    /// only while `partial`; otherwise everything changed.
    damage: Vec<Rect>,
    partial: bool,
    /// What `bgra` lacks of the picture the reader holds: the damage of that picture, which went to
    /// the other buffer. Empty when `bgra` is exactly the newest picture, None when unknown.
    back: Option<Vec<Rect>>,
    /// When the next whole copy is due whatever the compositor reports.
    refresh_at: i64,
}

/// More rectangles than this are merged into the one around them.
const DAMAGE_RECTS: usize = 16;
/// The whole picture is copied this often, so that a damage list that lied is repaired.
const REFRESH: i64 = 5 * SECOND;

/// The parts of `found` (buffer coordinates) inside `area`, in picture coordinates.
fn inside(found: &[Rect], area: Rect) -> impl Iterator<Item = Rect> + '_ {
    found.iter().filter_map(move |r| r.intersect(area)).map(move |r| Rect { x: r.x - area.x, y: r.y - area.y, ..r })
}

impl Latest {
    /// Stores a new picture of `area`. Only the damaged parts are copied when the compositor's
    /// `found` list can be trusted: the picture directly follows the last one (`contiguous`), the
    /// area and buffer are as before and no whole copy is due at `now`. False if the picture is too short.
    fn store(
        &mut self,
        picture: &[u8],
        stride: usize,
        area: Rect,
        found: Option<&[Rect]>,
        contiguous: bool,
        now: i64,
    ) -> bool {
        let same = self.area == area && self.bgra.len() == area.w as usize * area.h as usize * 4;
        let known = found.filter(|f| !f.is_empty() && contiguous && same && now < self.refresh_at);
        let copied = match known.zip(self.back.as_deref()) {
            Some((found, back)) => {
                let rects: Vec<_> = back.iter().copied().chain(inside(found, area)).collect();
                copy_rects(picture, stride, area, &rects, &mut self.bgra)
            }
            None => {
                let copied = copy_rows(picture, stride, area, &mut self.bgra);
                if copied {
                    (self.back, self.refresh_at) = (Some(Vec::new()), now + REFRESH);
                }
                copied
            }
        };
        if copied {
            self.changed(found, area);
            self.size = (area.w, area.h);
            self.number += 1;
        }
        copied
    }

    /// Adds what a new picture of `area` changed: `found` is the compositor's damage in buffer
    /// coordinates. None, an empty list or a moved area count as everything.
    fn changed(&mut self, found: Option<&[Rect]>, area: Rect) {
        let found = found.filter(|f| !f.is_empty() && self.area == area);
        self.area = area;
        let Some(found) = found else {
            self.partial = false;
            return self.damage.clear();
        };
        if !self.partial {
            return;
        }
        self.damage.extend(inside(found, area));
        if self.damage.len() > DAMAGE_RECTS {
            let (x0, y0) = self.damage.iter().fold((i32::MAX, i32::MAX), |(x, y), r| (x.min(r.x), y.min(r.y)));
            let (x1, y1) = self.damage.iter().fold((i32::MIN, i32::MIN), |(x, y), r| {
                (x.max(r.x.saturating_add_unsigned(r.w)), y.max(r.y.saturating_add_unsigned(r.h)))
            });
            self.damage.clear();
            self.damage.push(Rect { x: x0, y: y0, w: x0.abs_diff(x1), h: y0.abs_diff(y1) });
        }
    }
}

pub struct Capture {
    latest: Arc<Mutex<Latest>>,
    size: (u32, u32),
    /// Swapped with `Latest::bgra` when a new picture is taken, so the PipeWire thread never waits
    /// for a conversion.
    front: Vec<u8>,
    /// What changed in `front`, lent with it; empty is everything.
    dirty: Vec<Rect>,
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
            dirty: Vec::new(),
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
        if latest.partial && latest.damage.is_empty() {
            return Ok(false); // the compositor drew nothing inside the recorded area
        }
        std::mem::swap(&mut latest.bgra, &mut self.front);
        self.dirty.clear();
        // The buffer now in `latest` is the picture taken before this one: it still lacks this damage.
        latest.back = latest.partial.then(|| std::mem::take(&mut latest.damage));
        self.dirty.extend(latest.back.iter().flatten());
        latest.partial = true;
        let (w, h) = latest.size;
        drop(latest);
        let dirty = &self.dirty;
        lend(FrameView { format: PixelFormat::Bgra, w, h, stride: w as usize * 4, data: &self.front, dirty });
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
    // The compositor says which parts of each picture changed, so only those are converted.
    let damage_meta = pod(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(spa::sys::SPA_PARAM_META_type, Value::Id(Id(spa::sys::SPA_META_VideoDamage))),
            Property::new(spa::sys::SPA_PARAM_META_size, Value::Int((size_of::<MetaRegion>() * DAMAGE_RECTS) as i32)),
        ],
    })?;
    let mut found = Vec::with_capacity(DAMAGE_RECTS);
    let mut last_seq: Option<u64> = None;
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
            if let (Some(crop), Some(damage)) = (Pod::from_bytes(&crop_meta), Pod::from_bytes(&damage_meta)) {
                // refused: whole buffers are recorded, and every picture counts as changed
                let _ = stream.update_params(&mut [crop, damage]);
            }
        })
        .process(move |stream, negotiated| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let filled = buffer.find_meta::<MetaVideoCrop>().map(MetaVideoCrop::meta_region).filter(|m| m.is_valid());
            let filled = filled.map(|m| (m.position(), m.size()));
            // The damage lists what changed since the previous buffer the compositor filled (Mutter keeps adding
            // until a frame is recorded, meta-stream-source.c; see spa/buffer/meta.h): a gap in `seq` breaks that chain.
            let seq = buffer.find_meta::<MetaHeader>().map(MetaHeader::seq);
            let contiguous = seq.zip(last_seq).is_some_and(|(s, l)| s == l.wrapping_add(1));
            last_seq = None; // a skipped buffer leaves it so, and the next picture is copied whole
            let damage = buffer.find_meta::<MetaVideoDamage>().map(|d| {
                found.clear();
                let rect = |r: &MetaRegion| Rect {
                    x: r.position().x,
                    y: r.position().y,
                    w: r.size().width,
                    h: r.size().height,
                };
                found.extend(d.iter().map(rect));
            });
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            if data.chunk().flags().contains(ChunkFlags::CORRUPTED) {
                return; // a cursor-only update: the picture is not to be read
            }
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
            let picture = &bytes[offset.min(bytes.len())..];
            if latest.store(
                picture,
                stride,
                area,
                damage.map(|()| found.as_slice()),
                contiguous,
                crate::platform::now(),
            ) {
                last_seq = seq;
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

/// Whether a picture with `stride` bytes per row holds all of `area`.
fn fits(picture: &[u8], stride: usize, area: Rect) -> bool {
    let (x, y, w, h) = (area.x as usize * 4, area.y as usize, area.w as usize * 4, area.h as usize);
    picture.len() >= (y + h - 1) * stride + x + w
}

/// Copies only `rects` (inside `area`, in its coordinates) into `out`, which holds the whole area
/// of an earlier picture. False, with `out` untouched, if the buffer is too short.
fn copy_rects(picture: &[u8], stride: usize, area: Rect, rects: &[Rect], out: &mut [u8]) -> bool {
    if !fits(picture, stride, area) {
        return false;
    }
    for r in rects {
        let (x, w) = (r.x as usize * 4, r.w as usize * 4);
        for y in r.y as usize..(r.y + r.h as i32) as usize {
            let from = (area.y as usize + y) * stride + area.x as usize * 4 + x;
            out[y * area.w as usize * 4 + x..][..w].copy_from_slice(&picture[from..][..w]);
        }
    }
    true
}

/// Copies `area` out of a picture with `stride` bytes per row into `out`, tightly packed. False
/// if the buffer is too short for it.
fn copy_rows(picture: &[u8], stride: usize, area: Rect, out: &mut Vec<u8>) -> bool {
    if !fits(picture, stride, area) {
        return false;
    }
    let (x, y, w, h) = (area.x as usize * 4, area.y as usize, area.w as usize * 4, area.h as usize);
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
    fn damage_counts_inside_the_recorded_area_until_the_reader_takes_it() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        let area = r(100, 50, 200, 100);
        let mut latest = Latest::default();
        latest.changed(Some(&[r(0, 0, 10, 10)]), area);
        assert!(!latest.partial, "the first picture is all new");
        latest.partial = true; // taken by the reader
        latest.changed(Some(&[r(90, 40, 20, 20), r(0, 0, 10, 10)]), area);
        latest.changed(Some(&[r(250, 100, 100, 100)]), area);
        assert_eq!(latest.damage, [r(0, 0, 10, 10), r(150, 50, 50, 50)], "clipped, moved, outside ones dropped");
        latest.damage.clear();
        latest.changed(Some(&[]), area);
        assert!(!latest.partial, "an empty list counts as everything");
        for (found, area2, why) in
            [(None, area, "no damage"), (Some(&[r(100, 50, 1, 1)][..]), r(101, 50, 200, 100), "moved area")]
        {
            latest.partial = true;
            latest.changed(found, area2);
            assert!(!latest.partial, "{why} counts as everything");
        }
        latest.changed(Some(&[r(100, 50, 1, 1)]), r(101, 50, 200, 100));
        assert!(!latest.partial, "stays whole until the reader takes it");
        latest.partial = true;
        let many: Vec<_> = (0..=DAMAGE_RECTS as i32).map(|i| r(101 + 10 * i, 60, 2, 3)).collect();
        latest.changed(Some(&many), r(101, 50, 200, 100));
        assert_eq!(latest.damage, [r(0, 10, 162, 3)], "too many become the one around them");
    }

    const STRIDE: usize = 64 * 4 + 16;
    const AREA: Rect = Rect { x: 8, y: 4, w: 40, h: 20 };
    const R: fn(i32, i32, u32, u32) -> Rect = |x, y, w, h| Rect { x, y, w, h };

    /// A 64x32 picture with padded rows; `paint` gives the rectangle one colour.
    fn paint(picture: &mut [u8], rect: Rect, colour: u8) {
        for y in rect.y..rect.y + rect.h as i32 {
            let from = y as usize * STRIDE + rect.x as usize * 4;
            picture[from..][..rect.w as usize * 4].fill(colour);
        }
    }

    fn crop(picture: &[u8], area: Rect) -> Vec<u8> {
        let mut out = Vec::new();
        assert!(copy_rows(picture, STRIDE, area, &mut out));
        out
    }

    fn reader(latest: &Arc<Mutex<Latest>>) -> Capture {
        let latest = latest.clone();
        Capture { latest, size: (0, 0), front: vec![], dirty: vec![], seen: 0, quit: None, thread: None, session: None }
    }

    #[test]
    fn damage_only_copies_match_the_whole_picture_across_takes() {
        let latest = Arc::new(Mutex::new(Latest::default()));
        let mut reader = reader(&latest);
        let mut picture = vec![0u8; STRIDE * 32];
        // (what changed, whether the reader takes the picture afterwards)
        let steps = [
            (R(0, 0, 64, 32), true),
            (R(10, 6, 5, 5), true),
            (R(30, 10, 4, 4), true),
            (R(10, 6, 2, 2), false),
            (R(40, 20, 3, 3), true),
            (R(0, 0, 64, 32), true),
            (R(12, 8, 1, 1), true),
            (R(60, 30, 2, 2), false), // outside the area
        ];
        let mut refresh = 0;
        for (i, (changed, take)) in steps.into_iter().enumerate() {
            paint(&mut picture, changed, i as u8 + 1);
            let mut latest = latest.lock().unwrap();
            assert!(latest.store(&picture, STRIDE, AREA, Some(&[changed]), true, 1));
            assert_eq!(latest.bgra, crop(&picture, AREA), "step {i}");
            if i == 1 {
                refresh = latest.refresh_at;
            }
            assert!(i < 2 || latest.refresh_at == refresh, "step {i} copied only the damage");
            drop(latest);
            if take {
                assert!(reader.latest(&mut |_| ()).unwrap());
                assert_eq!(reader.front, crop(&picture, AREA), "step {i} taken");
            }
        }
    }

    #[test]
    fn what_cannot_be_vouched_for_is_copied_whole() {
        let moved = Rect { x: 9, ..AREA };
        // (changed pixels, list the compositor sent, area, follows the last buffer, now, why)
        let cases = [
            (R(30, 10, 2, 2), Some(vec![R(8, 4, 1, 1)]), AREA, false, 2, "a gap in the sequence"),
            (R(30, 10, 2, 2), None, AREA, true, 2, "no damage list"),
            (R(30, 10, 2, 2), Some(vec![]), AREA, true, 2, "an empty damage list"),
            (R(30, 10, 2, 2), Some(vec![R(8, 4, 1, 1)]), moved, true, 2, "a moved area"),
            (R(30, 10, 2, 2), Some(vec![R(8, 4, 1, 1)]), AREA, true, 1 + REFRESH, "the refresh"),
        ];
        for (changed, found, area, contiguous, now, why) in cases {
            let mut latest = Latest::default();
            let mut picture = vec![0u8; STRIDE * 32];
            assert!(latest.store(&picture, STRIDE, AREA, None, true, 1));
            paint(&mut picture, changed, 9);
            assert!(latest.store(&picture, STRIDE, area, found.as_deref(), contiguous, now), "{why}");
            assert_eq!(latest.bgra, crop(&picture, area), "{why}");
        }
        // No picture of the other buffer is known after the reader swapped to a fresh one.
        let mut latest = Latest::default();
        let mut picture = vec![0u8; STRIDE * 32];
        assert!(latest.store(&picture, STRIDE, AREA, None, true, 1));
        latest.bgra.clear();
        paint(&mut picture, R(30, 10, 2, 2), 9);
        assert!(latest.store(&picture, STRIDE, AREA, Some(&[R(30, 10, 2, 2)]), true, 1));
        assert_eq!(latest.bgra, crop(&picture, AREA), "a buffer of the wrong size");
        assert!(!latest.store(&picture[..STRIDE * 10], STRIDE, AREA, Some(&[R(30, 10, 2, 2)]), true, 1), "short");
    }

    #[test]
    fn only_the_damage_is_copied() {
        let picture = vec![1u8; STRIDE * 32];
        let mut out = vec![0u8; 40 * 20 * 4];
        assert!(copy_rects(&picture, STRIDE, AREA, &[R(2, 3, 4, 5)], &mut out));
        let at = |x: usize, y: usize| out[(y * 40 + x) * 4];
        assert_eq!((at(2, 3), at(5, 7), at(1, 3), at(6, 3), at(2, 2), at(2, 8)), (1, 1, 0, 0, 0, 0));
        assert_eq!(out.iter().filter(|b| **b == 1).count(), 4 * 5 * 4);
    }

    /// Simulated: copies of a 1920x1080 picture in memory, no compositor. `cargo test --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_whole_against_damage_copy() {
        use std::time::Instant;
        let (w, h) = (1920u32, 1080u32);
        let area = R(0, 0, w, h);
        let picture = vec![7u8; w as usize * 4 * h as usize];
        let mut latest = Latest::default();
        let median = |mut t: Vec<f64>| {
            t.sort_by(f64::total_cmp);
            t[t.len() / 2]
        };
        let mut time = |found: Option<&[Rect]>, contiguous| {
            let mut times = Vec::new();
            for _ in 0..301 {
                latest.back = Some(vec![R(1000, 500, 200, 100)]);
                let start = Instant::now();
                assert!(latest.store(&picture, w as usize * 4, area, found, contiguous, 1));
                times.push(start.elapsed().as_secs_f64() * 1e3);
            }
            median(times)
        };
        time(None, false); // sets the area
        let damage = [R(100, 100, 300, 40), R(800, 600, 64, 64)];
        let (whole, part) = (time(None, false), time(Some(&damage), true));
        eprintln!("simulated 1920x1080 BGRA store: whole {whole:.3} ms, damage-only {part:.3} ms (median of 301)");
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
