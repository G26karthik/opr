//! Run against a real X server (Xvfb); skipped without `DISPLAY`.

use super::*;
use crate::{
    frame::PixelFormat,
    platform::{Quality, Source, VideoRequest, guard},
    video::CpuCapture,
};
use std::{
    sync::{Mutex, MutexGuard},
    thread::sleep,
    time::Duration,
};
use x11rb::{
    COPY_DEPTH_FROM_PARENT,
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        xproto::{
            AtomEnum, ChangeGCAux, ChangeWindowAttributesAux, ConfigureWindowAux, CreateGCAux, CreateWindowAux,
            PropMode, Rectangle, WindowClass,
        },
    },
    wrapper::ConnectionExt as _,
};

/// One client at a time: the tests share a server, and what one draws, moves or lists is damage, a
/// window or a client-list entry in the pictures and lists of the others.
static ALONE: Mutex<()> = Mutex::new(());

/// A minimal X client that draws solid colours; it holds the server until it is dropped.
pub struct Client {
    conn: RustConnection,
    root: u32,
    gc: u32,
    _alone: MutexGuard<'static, ()>,
}

impl Client {
    /// `None` without an X server, or when this build may not look at the screen of the one there is.
    pub fn connect() -> Option<Self> {
        if !guard::screen() {
            return None;
        }
        Self::open()
    }

    fn open() -> Option<Self> {
        std::env::var_os("DISPLAY")?;
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, root) = connect().expect("DISPLAY is set, so an X server answers");
        let gc = conn.generate_id().unwrap();
        conn.create_gc(gc, root, &CreateGCAux::new()).unwrap();
        Some(Self { conn, root, gc, _alone })
    }

    /// A mapped window filled with `rgb`. Without a window manager the client list is kept here.
    pub fn window(&self, title: &str, at: Rect, rgb: u32) -> u32 {
        self.window_of(b"opr\0OprTest\0", title, at, rgb)
    }

    /// The same with the given WM_CLASS.
    fn window_of(&self, class: &[u8], title: &str, at: Rect, rgb: u32) -> u32 {
        let (conn, id) = (&self.conn, self.conn.generate_id().unwrap());
        let (w, h) = (at.w as u16, at.h as u16);
        let args = CreateWindowAux::new().background_pixel(rgb);
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            id,
            self.root,
            at.x as i16,
            at.y as i16,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &args,
        )
        .unwrap();
        let atoms = Atoms::new(conn).unwrap().reply().unwrap();
        conn.change_property8(PropMode::REPLACE, id, atoms._NET_WM_NAME, atoms.UTF8_STRING, title.as_bytes()).unwrap();
        conn.change_property8(PropMode::REPLACE, id, AtomEnum::WM_CLASS, AtomEnum::STRING, class).unwrap();
        conn.map_window(id).unwrap();
        let list = conn
            .get_property(false, self.root, atoms._NET_CLIENT_LIST, AtomEnum::WINDOW, 0, 1 << 10)
            .unwrap()
            .reply()
            .unwrap();
        let mut ids: Vec<u32> = list.value32().into_iter().flatten().collect();
        ids.push(id);
        conn.change_property32(PropMode::REPLACE, self.root, atoms._NET_CLIENT_LIST, AtomEnum::WINDOW, &ids).unwrap();
        conn.sync().unwrap();
        id
    }

    pub fn fill(&self, window: u32, r: Rect, rgb: u32) {
        self.conn.change_gc(self.gc, &ChangeGCAux::new().foreground(rgb)).unwrap();
        let rect = Rectangle { x: r.x as i16, y: r.y as i16, width: r.w as u16, height: r.h as u16 };
        self.conn.poly_fill_rectangle(window, self.gc, &[rect]).unwrap();
        self.conn.sync().unwrap();
    }

    pub fn configure(&self, window: u32, at: Rect) {
        let args = ConfigureWindowAux::new().x(at.x).y(at.y).width(at.w).height(at.h);
        self.conn.configure_window(window, &args).unwrap();
        self.conn.sync().unwrap();
    }

    pub fn destroy(&self, window: u32) {
        self.conn.destroy_window(window).unwrap();
        self.conn.sync().unwrap();
    }

    /// What the clipboard offers for `target`, as a program that pastes would ask for it.
    pub fn paste(&self, target: &str) -> Option<String> {
        let conn = &self.conn;
        let atom = |name: &str| conn.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let (window, property) = (conn.generate_id().unwrap(), atom("OPR_PASTE"));
        let aux = CreateWindowAux::new();
        conn.create_window(0, window, self.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &aux).unwrap();
        conn.convert_selection(window, atom("CLIPBOARD"), atom(target), property, x11rb::CURRENT_TIME).unwrap();
        conn.flush().unwrap();
        for _ in 0..200 {
            if let Some(Event::SelectionNotify(n)) = conn.poll_for_event().unwrap() {
                let reply =
                    conn.get_property(true, window, n.property, AtomEnum::ANY, 0, 1 << 10).ok()?.reply().ok()?;
                return (n.property != x11rb::NONE).then(|| String::from_utf8_lossy(&reply.value).into_owned());
            }
            sleep(Duration::from_millis(10));
        }
        panic!("no answer to the paste request");
    }

    /// Gives `window` the glyph `glyph` of the standard cursor font, in white on black.
    fn cursor(&self, window: u32, glyph: u16) {
        let font = self.conn.generate_id().unwrap();
        self.conn.open_font(font, b"cursor").unwrap();
        let cursor = self.conn.generate_id().unwrap();
        self.conn.create_glyph_cursor(cursor, font, font, glyph, glyph + 1, !0, !0, !0, 0, 0, 0).unwrap();
        self.conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().cursor(cursor)).unwrap();
        self.conn.sync().unwrap();
    }

    pub fn pointer(&self, x: i16, y: i16) {
        self.conn.warp_pointer(x11rb::NONE, self.root, 0, 0, 0, 0, x, y).unwrap();
        self.conn.sync().unwrap();
    }
}

struct Picture {
    w: u32,
    h: u32,
    bgra: Vec<u8>,
    dirty: Vec<Rect>,
}

impl Picture {
    fn px(&self, x: u32, y: u32) -> [u8; 3] {
        let at = (y * self.w + x) as usize * 4;
        self.bgra[at..at + 3].try_into().unwrap()
    }
}

/// The next frame, waiting for the server's events to arrive; `None` when nothing changed.
fn frame(capture: &mut Capture) -> Result<Option<Picture>> {
    for _ in 0..20 {
        let mut picture = None;
        capture.latest(&mut |f| {
            assert_eq!(f.format, PixelFormat::Bgra);
            assert_eq!(f.stride, f.w as usize * 4);
            picture = Some(Picture { w: f.w, h: f.h, bgra: f.data.to_vec(), dirty: f.dirty.to_vec() });
        })?;
        if picture.is_some() {
            return Ok(picture);
        }
        sleep(Duration::from_millis(10));
    }
    Ok(None)
}

const RED: u32 = 0xff_00_00;
const GREEN: u32 = 0x00_ff_00;
const BLUE: u32 = 0x00_00_ff;
/// As the capture stores them: blue, green, red.
const BGR_RED: [u8; 3] = [0, 0, 255];
const BGR_GREEN: [u8; 3] = [0, 255, 0];
const BGR_BLUE: [u8; 3] = [255, 0, 0];

fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
    Rect { x, y, w, h }
}

fn request(source: Source, cursor: bool) -> VideoRequest {
    VideoRequest {
        source,
        quality: Quality::Automatic,
        resolution: Default::default(),
        fps: 30,
        cursor,
        software: true,
        codec: Default::default(),
    }
}

fn open(source: Source, cursor: bool) -> Capture {
    Capture::open(&request(source, cursor)).unwrap()
}

fn primary() -> Display {
    displays().unwrap().remove(0)
}

/// What the application that scripts drive can do with an X server full of other windows: nothing, but for the
/// harness's. Only on check.py's own server, where a broken guard would show nobody anything.
#[cfg(feature = "test-devices")]
#[test]
fn the_driven_application_sees_only_the_windows_the_harness_made() {
    let Some(x) = Client::open().filter(|_| guard::own_x_server()) else {
        return eprintln!("skipped: not in an X server of the tests' own");
    };
    let theirs = x.window("somebody's mail", rect(10, 10, 50, 50), RED);
    let ours = x.window_of(b"opr_test_marker\0opr_test_marker\0", "marker", rect(70, 10, 50, 50), GREEN);
    assert_eq!(windows().unwrap().iter().map(|w| w.id).collect::<Vec<_>>(), [u64::from(ours)]);
    let conn = connect().unwrap().0;
    assert!(!may_see(&conn, theirs) && may_see(&conn, ours));
    assert!(window_picture(theirs).is_err() && window_icon(theirs).is_none());
    assert!(screenshot(&primary().id).is_err() && pointer().is_none());
    let record = |source| {
        let request = VideoRequest {
            source,
            quality: Default::default(),
            resolution: Default::default(),
            fps: 30,
            cursor: false,
            software: true,
            codec: Default::default(),
        };
        Capture::open(&request).map(drop)
    };
    assert!(record(Source::Display(primary().id)).is_err() && record(Source::Window(theirs.into())).is_err());
    record(Source::Window(ours.into())).unwrap();
    x.destroy(theirs);
    x.destroy(ours);
}

#[test]
fn displays_and_windows_are_listed() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let list = displays().unwrap();
    assert!(list[0].primary && list[0].rect.w > 0 && list[0].scale > 0.0, "{list:?}");
    let shown = x.window("OPR test shown", rect(10, 10, 50, 50), RED);
    let hidden = x.window("", rect(10, 10, 50, 50), RED);
    let desktop = x.window("Desktop Icons 1", rect(10, 10, 50, 50), RED);
    let atoms = Atoms::new(&x.conn).unwrap().reply().unwrap();
    let (kind, value) = (atoms._NET_WM_WINDOW_TYPE, [atoms._NET_WM_WINDOW_TYPE_DESKTOP]);
    x.conn.change_property32(PropMode::REPLACE, desktop, kind, AtomEnum::ATOM, &value).unwrap().check().unwrap();
    let found = windows().unwrap();
    let ours = found.iter().find(|w| w.id == u64::from(shown)).expect("the titled window is listed");
    assert_eq!((ours.title.as_str(), ours.app.as_str()), ("OPR test shown", "OprTest"));
    assert!(found.iter().all(|w| w.id != u64::from(hidden)), "untitled windows are not listed");
    assert!(found.iter().all(|w| w.id != u64::from(desktop)), "the desktop is not a window to record");
    x.destroy(desktop);
    x.destroy(shown);
    x.destroy(hidden);
}

#[test]
fn screenshot_is_opaque_and_in_physical_pixels() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR shot", rect(0, 0, 40, 40), GREEN);
    let display = primary();
    let image = screenshot(&display.id).unwrap();
    assert_eq!((image.w, image.h), (display.rect.w, display.rect.h));
    assert_eq!(image.data.len(), (image.w * image.h * 4) as usize);
    assert_eq!(image.data[..4], [0, 255, 0, 255]);
    x.destroy(win);
}

#[test]
fn a_region_reports_exactly_what_changed() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR region", rect(100, 100, 200, 100), RED);
    let mut capture = open(Source::Region(primary().id, rect(100, 100, 200, 100)), false);

    let first = frame(&mut capture).unwrap().unwrap();
    assert_eq!((first.w, first.h), (200, 100));
    assert!(first.dirty.is_empty(), "the first frame is whole");
    assert!(first.bgra.chunks(4).all(|p| p[..3] == BGR_RED));
    assert!(frame(&mut capture).unwrap().is_none(), "nothing changed");

    x.fill(win, rect(10, 20, 30, 40), GREEN);
    x.fill(win, rect(150, 5, 20, 10), GREEN);
    let next = frame(&mut capture).unwrap().unwrap();
    assert!(
        next.dirty.contains(&rect(10, 20, 30, 40)) && next.dirty.contains(&rect(150, 5, 20, 10)),
        "{:?}",
        next.dirty
    );
    assert_eq!(
        (next.px(10, 20), next.px(39, 59), next.px(9, 20), next.px(40, 60)),
        (BGR_GREEN, BGR_GREEN, BGR_RED, BGR_RED)
    );
    x.destroy(win);
}

#[test]
fn damage_outside_the_region_is_ignored() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let inside = x.window("OPR inside", rect(100, 400, 50, 50), RED);
    let outside = x.window("OPR outside", rect(300, 400, 50, 50), RED);
    let mut capture = open(Source::Region(primary().id, rect(100, 400, 50, 50)), false);
    frame(&mut capture).unwrap().unwrap();
    x.fill(outside, rect(0, 0, 50, 50), BLUE);
    assert!(frame(&mut capture).unwrap().is_none());
    x.destroy(inside);
    x.destroy(outside);
}

#[test]
fn waiting_lasts_until_something_is_drawn() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR wait", rect(100, 100, 50, 50), RED);
    let mut capture = open(Source::Region(primary().id, rect(100, 100, 50, 50)), false);
    frame(&mut capture).unwrap().unwrap();
    assert!(frame(&mut capture).unwrap().is_none(), "nothing changed");
    let (still, forever) = (Duration::from_millis(200), Duration::from_secs(20));
    let mut waited = |still| {
        let begin = std::time::Instant::now();
        capture.wait(Duration::ZERO, still);
        begin.elapsed()
    };
    assert!(waited(still) >= still, "woken on a still screen");

    x.fill(win, rect(0, 0, 50, 50), GREEN);
    assert!(waited(forever) < forever / 2, "drawing did not end the wait");
    // Noticed but not taken yet: the event is in no socket any more.
    assert!(waited(forever) < forever / 2, "the change that is already known did not end the wait");
    assert_eq!(frame(&mut capture).unwrap().unwrap().px(0, 0), BGR_GREEN);

    // The reply to another request brings the event along, past the socket that is waited on.
    x.fill(win, rect(0, 0, 50, 50), BLUE);
    capture.conn.sync().unwrap();
    let begin = std::time::Instant::now();
    capture.wait(Duration::ZERO, forever);
    assert!(begin.elapsed() < forever / 2, "an event that was read with a reply did not end the wait");
    assert_eq!(frame(&mut capture).unwrap().unwrap().px(0, 0), BGR_BLUE);

    // A new cursor shape is nothing to a recording without the cursor: it may end one wait, not every one after it.
    x.pointer(120, 120);
    x.cursor(win, 30);
    x.cursor(win, 150);
    assert!(frame(&mut capture).unwrap().is_none());
    let begin = std::time::Instant::now();
    capture.wait(Duration::ZERO, still);
    assert!(begin.elapsed() >= still, "the cursor's shape keeps ending the wait");

    // As a recording holds it.
    let mut screen = crate::platform::linux::Screen::X11(Box::new(capture));
    let begin = std::time::Instant::now();
    screen.wait(Duration::ZERO, still);
    assert!(begin.elapsed() >= still, "the recording does not wait with the capture");
    x.destroy(win);
}

#[test]
fn a_part_larger_than_the_copy_buffer_arrives_whole() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR rows", rect(0, 0, 1000, 400), RED);
    let mut capture = open(Source::Region(primary().id, rect(0, 0, 1000, 400)), false);
    frame(&mut capture).unwrap().unwrap();
    // Every row in its own colour, so that a row in the wrong place shows. Not a whole number of buffers.
    for row in 0..390 {
        x.fill(win, rect(50, 5 + row, 900, 1), 0x10_00_00 + row as u32);
    }
    let next = frame(&mut capture).unwrap().unwrap();
    for row in 0..390 {
        let want = [row as u8, (row >> 8) as u8, 0x10];
        assert_eq!((next.px(50, 5 + row), next.px(949, 5 + row)), (want, want), "row {row}");
    }
    assert_eq!((next.px(49, 200), next.px(950, 200), next.px(500, 395)), (BGR_RED, BGR_RED, BGR_RED));
    x.destroy(win);
}

#[test]
fn the_cursor_is_drawn_moved_and_removed() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR cursor", rect(300, 300, 100, 100), BLUE);
    x.pointer(5, 5);
    let mut capture = open(Source::Region(primary().id, rect(300, 300, 100, 100)), true);
    let plain = |p: &Picture| p.bgra.chunks(4).all(|px| px[..3] == BGR_BLUE);
    assert!(plain(&frame(&mut capture).unwrap().unwrap()), "the pointer is outside");

    x.pointer(350, 350);
    let with = frame(&mut capture).unwrap().unwrap();
    assert!(!plain(&with), "the cursor is in the picture");
    assert!(
        !with.dirty.is_empty()
            && with.dirty.iter().all(|r| r.x >= 0 && r.x + r.w as i32 <= 100 && r.y + r.h as i32 <= 100)
    );

    x.pointer(5, 5);
    let without = frame(&mut capture).unwrap().unwrap();
    assert!(plain(&without), "the cursor left no trace");
    x.destroy(win);
}

#[test]
fn a_new_cursor_shape_is_drawn_without_the_pointer_moving() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR shape", rect(300, 300, 100, 100), BLUE);
    x.cursor(win, 30);
    x.pointer(350, 350);
    let mut capture = open(Source::Region(primary().id, rect(300, 300, 100, 100)), true);
    let cross = frame(&mut capture).unwrap().unwrap();

    x.cursor(win, 150);
    let watch = frame(&mut capture).unwrap().expect("the new shape is a new picture");
    assert_ne!(cross.bgra, watch.bgra);
    x.destroy(win);
}

#[test]
fn a_window_is_followed_through_moves_and_resizes_until_it_closes() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR followed", rect(500, 200, 160, 120), BLUE);
    let mut capture = open(Source::Window(win.into()), false);
    assert_eq!(capture.size(), (160, 120));
    frame(&mut capture).unwrap().unwrap();

    x.configure(win, rect(620, 300, 160, 120));
    x.fill(win, rect(0, 0, 160, 120), GREEN);
    let moved = frame(&mut capture).unwrap().unwrap();
    assert_eq!((moved.w, moved.h, moved.px(80, 60)), (160, 120, BGR_GREEN));
    assert!(moved.dirty.is_empty(), "a moved window is a whole new picture");

    x.configure(win, rect(620, 300, 200, 80));
    x.fill(win, rect(0, 0, 200, 80), RED);
    let resized = frame(&mut capture).unwrap().unwrap();
    assert_eq!((resized.w, resized.h, resized.px(199, 79)), (200, 80, BGR_RED));

    x.destroy(win);
    assert!(matches!(capture.latest(&mut |_| ()), Err(Error::SourceClosed)));
}

/// A message or a password manager over the recorded window is not in the recording.
#[test]
fn a_window_is_recorded_without_what_covers_it() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let win = x.window("OPR covered", rect(500, 200, 160, 120), BLUE);
    let mut before = open(Source::Window(win.into()), false);
    frame(&mut before).unwrap().unwrap();
    let above = x.window("OPR above", rect(540, 230, 160, 120), RED);
    let mut after = open(Source::Window(win.into()), false);
    x.fill(win, rect(100, 60, 20, 20), GREEN);
    for capture in [&mut before, &mut after] {
        let picture = frame(capture).unwrap().expect("what is drawn under the cover is a new picture");
        assert_eq!((picture.px(110, 70), picture.px(60, 40)), (BGR_GREEN, BGR_BLUE));
        assert!(picture.bgra.chunks(4).all(|p| p[..3] != BGR_RED), "the window above is in the picture");
    }
    x.destroy(above);
    x.destroy(win);
}

/// What the window picker shows: the window itself, and only while a compositing manager keeps its picture.
#[test]
fn a_window_picture_leaves_out_what_covers_the_window() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    // As under a window manager: the window sits in a frame with a title bar, and the frame is what is composited.
    let frame = x.window("OPR frame", rect(290, 180, 180, 150), BLUE);
    let win = x.window("OPR pictured", rect(0, 0, 160, 120), BLUE);
    x.conn.reparent_window(win, frame, 10, 20).unwrap();
    assert!(matches!(window_picture(win), Err(Error::Unsupported(_))), "no compositing manager runs");
    let manager = x.conn.intern_atom(false, b"_NET_WM_CM_S0").unwrap().reply().unwrap().atom;
    x.conn.set_selection_owner(frame, manager, x11rb::CURRENT_TIME).unwrap();
    x.conn.composite_redirect_window(frame, Redirect::AUTOMATIC).unwrap();
    x.fill(win, rect(0, 0, 160, 120), GREEN);
    let above = x.window("OPR above", rect(340, 230, 160, 120), RED);
    let picture = window_picture(win).unwrap();
    assert_eq!((picture.w, picture.h), (160, 120));
    assert!(picture.data.chunks(4).all(|p| p == [BGR_GREEN[0], BGR_GREEN[1], BGR_GREEN[2], 255]));
    x.destroy(above);
    x.destroy(frame);
    assert!(window_picture(win).is_err());
}

#[test]
fn the_icon_nearest_above_32_pixels_is_taken_and_nonsense_is_not() {
    let icon = |side: u32, argb: u32| [vec![side, side], vec![argb; (side * side) as usize]].concat();
    let sizes = [icon(16, 1), icon(128, 2), icon(48, 0x80ff_0000), icon(64, 3)].concat();
    let best = best_icon(&sizes).unwrap();
    assert_eq!((best.w, best.h, &best.data[..4]), (48, 48, &[0, 0, 128, 128][..]), "premultiplied BGRA");
    assert_eq!(best_icon(&[icon(16, 1), icon(24, 1)].concat()).unwrap().w, 24);
    assert_eq!(best_icon(&[icon(16, 1), vec![u32::MAX, u32::MAX, 7]].concat()).unwrap().w, 16);
    assert!(best_icon(&[]).is_none() && best_icon(&[0, 0]).is_none() && best_icon(&[9, 9, 1]).is_none());
}

#[test]
fn a_missing_window_or_display_is_a_closed_source() {
    let Some(_) = Client::connect() else { return eprintln!("skipped: no X server") };
    assert!(matches!(Capture::open(&request(Source::Window(0x7fff_fff0), false)), Err(Error::SourceClosed)));
    assert!(matches!(Capture::open(&request(Source::Display("nope".into()), false)), Err(Error::SourceClosed)));
}

#[test]
fn source_rect_follows_windows_and_places_regions() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let shown = x.window("OPR where", rect(1000, 600, 200, 100), RED);
    let window = Source::Window(shown.into());
    assert_eq!(source_rect(&window), Some(rect(1000, 600, 200, 100)));
    x.configure(shown, rect(1060, 600, 220, 100));
    assert_eq!(source_rect(&window), Some(rect(1060, 600, 220, 100)));
    let d = primary();
    assert_eq!(source_rect(&Source::Display(d.id.clone())), Some(d.rect));
    let part = Source::Region(d.id.clone(), rect(5, 6, 7, 8));
    assert_eq!(source_rect(&part), Some(rect(d.rect.x + 5, d.rect.y + 6, 7, 8)));
    x.destroy(shown);
    assert_eq!(source_rect(&window), None);
}

#[test]
fn a_copied_file_can_be_pasted_as_a_uri_by_other_programs() {
    let Some(x) = Client::connect() else { return eprintln!("skipped: no X server") };
    let file = std::env::temp_dir().join(format!("opr copy {}.mp4", std::process::id()));
    std::fs::write(&file, b"x").unwrap();
    copy_file(std::slice::from_ref(&file)).unwrap();
    let uri = format!("file://{}", file.display().to_string().replace(' ', "%20"));
    assert_eq!(x.paste("text/uri-list"), Some(format!("{uri}\r\n")));
    assert_eq!(x.paste("x-special/gnome-copied-files"), Some(format!("copy\n{uri}")));
    assert_eq!(x.paste("image/png"), None);
    // The clipboard keeps the answer for the next program, too.
    assert!(x.paste("text/uri-list").is_some());
    std::fs::remove_file(file).unwrap();
}

/// The tests share one X server, and each keeps the client list on the root window: read, add, write.
/// Clients that ran together overwrote each other's entries, and drew into each other's captures.
#[test]
fn clients_that_run_together_do_not_hide_each_others_windows() {
    let threads: Vec<_> = (0..6)
        .map(|n| {
            std::thread::spawn(move || {
                let Some(x) = Client::connect() else { return };
                for k in 0..20 {
                    let id = x.window(&format!("OPR together {n} {k}"), rect(1100, 100, 50, 50), RED);
                    assert!(windows().unwrap().iter().any(|w| w.id == u64::from(id)), "{n} {k}: window not listed");
                    x.destroy(id);
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}
