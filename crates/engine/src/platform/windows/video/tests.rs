//! The pipeline against a real desktop: a test window with known colours and moving content is
//! recorded, the bitstream is decoded with ffmpeg and the pictures are checked. Everything skips
//! where there is no desktop or no ffmpeg.

use super::*;
use crate::{frame::Image, platform::Quality, testing::tool, video::VideoPacket};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, Once,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

const SIZE: (i32, i32) = (640, 360);
const AT: (i32, i32) = (100, 100);
const TICK: Duration = Duration::from_millis(33);
/// Quadrants of the test window: top left, top right, bottom left, bottom right.
const COLOURS: [[u8; 3]; 4] = [[200, 30, 30], [30, 160, 60], [40, 60, 200], [230, 200, 40]];
const MAGENTA: [u8; 3] = [220, 50, 200];

static FRAME: AtomicU32 = AtomicU32::new(0);
static DESKTOP: Mutex<()> = Mutex::new(());
/// The window invalidates only the part the white square moves over, as an application that redraws a little.
static PARTIAL: AtomicBool = AtomicBool::new(false);
/// The square stands still. GDI paints a window in pieces that the compositor can take between two of them:
/// a picture of a moving square can show it half moved (the frame Windows.Graphics.Capture delivers is that
/// way itself), so a test that looks at one picture lets the square stop first.
static HOLD: AtomicBool = AtomicBool::new(false);

/// One test at a time may use the desktop: windows of two tests would cover each other.
fn desktop() -> Option<MutexGuard<'static, ()>> {
    static AWARE: Once = Once::new();
    // Without this the physical pixels of a scaled display are reported in logical units.
    AWARE.call_once(|| drop(unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }));
    if tool("ffmpeg").is_none() {
        eprintln!("skipped: no ffmpeg to decode with");
        return None;
    }
    let guard = DESKTOP.lock().unwrap_or_else(|e| e.into_inner());
    let display = device::display(r"\\.\DISPLAY1").or_else(|_| device::display_of(HWND::default()));
    // The session of a build server has a display, but Windows captures nothing there.
    if let Err(e) = display.and_then(|d| capture::Item::Monitor(d.monitor).create()) {
        eprintln!("skipped: {e}");
        return None;
    }
    Some(guard)
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_TIMER => {
            if HOLD.load(Relaxed) {
                return LRESULT(0);
            }
            let frame = FRAME.fetch_add(1, Relaxed) as i32;
            let mut r = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut r) };
            let (w, h) = (r.right, r.bottom);
            let (before, now) = (frame * 7 % (w - 40).max(1), (frame + 1) * 7 % (w - 40).max(1));
            // The square from where it was to where it is now; the whole line where it wraps around.
            let (left, right) = if now > before { (before, now + 40) } else { (0, w) };
            let part = RECT { left, top: h / 2 - 10, right, bottom: h / 2 + 10 };
            let area = if PARTIAL.load(Relaxed) { Some(&part) } else { None };
            let _ = unsafe { InvalidateRect(Some(hwnd), area.map(|r| r as *const RECT), false) };
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe { paint(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// Four colour quadrants and a white square that travels along the line between them.
unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(hwnd, &mut ps) };
    let mut r = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut r) };
    let (w, h) = (r.right, r.bottom);
    let memory = unsafe { CreateCompatibleDC(Some(dc)) };
    let bitmap = unsafe { CreateCompatibleBitmap(dc, w, h) };
    let old = unsafe { SelectObject(memory, bitmap.into()) };
    let fill = |x0, y0, x1, y1, [r, g, b]: [u8; 3]| unsafe {
        let brush = CreateSolidBrush(windows::Win32::Foundation::COLORREF(
            u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16,
        ));
        FillRect(memory, &RECT { left: x0, top: y0, right: x1, bottom: y1 }, brush);
        let _ = DeleteObject(brush.into());
    };
    fill(0, 0, w / 2, h / 2, COLOURS[0]);
    fill(w / 2, 0, w, h / 2, COLOURS[1]);
    fill(0, h / 2, w / 2, h, COLOURS[2]);
    fill(w / 2, h / 2, w, h, COLOURS[3]);
    let x = (FRAME.load(Relaxed) as i32 * 7) % (w - 40).max(1);
    fill(x, h / 2 - 10, x + 40, h / 2 + 10, [255, 255, 255]);
    let _ = unsafe { BitBlt(dc, 0, 0, w, h, Some(memory), 0, 0, SRCCOPY) };
    unsafe {
        SelectObject(memory, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        let _ = EndPaint(hwnd, &ps);
    }
}

struct TestWindow {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open() -> Self {
        Self::open_as(WS_EX_TOPMOST, AT, SIZE)
    }

    fn open_as(extra: WINDOW_EX_STYLE, at: (i32, i32), size: (i32, i32)) -> Self {
        let (sent, received) = mpsc::channel();
        let thread = thread::spawn(move || unsafe {
            let instance = GetModuleHandleW(None).expect("the module exists");
            let class = w!("OprVideoTest");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            // Windows Server 2025 refuses to capture a tool window; the application offers none either.
            let style = extra | WS_EX_NOACTIVATE | WS_EX_APPWINDOW;
            let hwnd = CreateWindowExW(
                style,
                class,
                w!("opr video test"),
                WS_POPUP | WS_VISIBLE,
                at.0,
                at.1,
                size.0,
                size.1,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .expect("a window can be created");
            SetTimer(Some(hwnd), 1, 16, None);
            sent.send(hwnd.0 as isize).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        });
        Self { hwnd: received.recv().unwrap(), thread: Some(thread) }
    }

    fn id(&self) -> u64 {
        self.hwnd as u64
    }

    fn handle(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn resize(&self, w: i32, h: i32) {
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe { SetWindowPos(self.handle(), None, 0, 0, w, h, flags) }.unwrap();
    }

    fn close(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = unsafe { PostMessageW(Some(self.handle()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            thread.join().unwrap();
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        self.close();
    }
}

fn request(source: Source, software: bool) -> VideoRequest {
    VideoRequest {
        source,
        quality: Quality::High,
        resolution: Default::default(),
        fps: 30,
        cursor: false,
        software,
        codec: Default::default(),
    }
}

struct Recording {
    name: String,
    size: (u32, u32),
    packets: Vec<VideoPacket>,
    pts: Vec<i64>,
}

/// Records `ticks` frames at 30 per second; `each` runs before every tick and chooses its hint.
fn record(
    request: &VideoRequest,
    layers: &[Layer],
    ticks: usize,
    mut each: impl FnMut(usize) -> FrameHint,
) -> Recording {
    let mut path = open_video(request).expect("the video path opens");
    let start = Instant::now();
    while path.update().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "no picture arrived");
        thread::sleep(Duration::from_millis(5));
    }
    let mut packets = Vec::new();
    let mut pts = Vec::new();
    let mut sink = |p: VideoPacket| {
        packets.push(p);
        Ok(())
    };
    for i in 0..ticks {
        thread::sleep(TICK);
        let hint = each(i);
        path.update().unwrap();
        // Not a multiple of 100 ns: the pts must survive the encoder's own time unit.
        let t = i as i64 * 33_333_333 + 7;
        path.encode(layers, t, hint, &mut sink).unwrap();
        pts.push(t);
    }
    path.finish(&mut sink).unwrap();
    Recording { name: path.name(), size: path.size(), packets, pts }
}

fn hint(key: bool) -> FrameHint {
    FrameHint { key, qp: 20, camera: 0 }
}

/// Decodes to RGB, reading BT.709 limited range explicitly because not every encoder tags it.
fn decode(recording: &Recording) -> Vec<Vec<u8>> {
    let (w, h) = recording.size;
    let mut child = Command::new(tool("ffmpeg").unwrap())
        .args(["-v", "error", "-f", "h264", "-i", "-"])
        .args([
            "-vf",
            "scale=in_color_matrix=bt709:in_range=tv:out_range=pc",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let data: Vec<u8> = recording.packets.iter().flat_map(|p| p.data.iter().copied()).collect();
    let feeder = thread::spawn(move || stdin.write_all(&data));
    let out = child.wait_with_output().unwrap();
    feeder.join().unwrap().unwrap();
    out.stdout.chunks_exact((w * h * 3) as usize).map(<[u8]>::to_vec).collect()
}

fn near(frame: &[u8], w: u32, (x, y): (u32, u32), expected: [u8; 3], what: &str) {
    let at = ((y * w + x) * 3) as usize;
    let got = &frame[at..at + 3];
    assert!(
        got.iter().zip(expected).all(|(&g, e)| g.abs_diff(e) <= 3),
        "{what} at ({x},{y}): {got:?}, expected {expected:?}"
    );
}

fn quadrants(frame: &[u8], size: (u32, u32), what: &str) {
    let (w, h) = size;
    for (i, colour) in COLOURS.iter().enumerate() {
        let (x, y) = (w / 4 + (i as u32 % 2) * w / 2, h / 4 + (i as u32 / 2) * h / 2);
        near(frame, w, (x, y), *colour, what);
    }
}

fn check_window_recording(software: bool, expect: &str) {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let recording = record(&request(Source::Window(window.id()), software), &[], 30, |i| hint(i == 0));
    assert!(recording.name.contains(expect), "{}", recording.name);
    assert_eq!(recording.size, (SIZE.0 as u32, SIZE.1 as u32));
    assert_eq!(recording.packets.iter().map(|p| p.pts).collect::<Vec<_>>(), recording.pts, "pts are exact");
    let first = &recording.packets[0];
    let nals = nal_types(&first.data);
    assert!(
        first.key && [7, 8, 5].iter().all(|n| nals.contains(n)),
        "the first packet has SPS, PPS and an IDR picture: {nals:?}"
    );
    let frames = decode(&recording);
    assert_eq!(frames.len(), 30);
    quadrants(&frames[0], recording.size, "first frame");
    quadrants(frames.last().unwrap(), recording.size, "last frame");
}

#[test]
fn window_is_recorded_with_exact_colours_geometry_and_pts() {
    check_window_recording(false, "WGC");
}

#[test]
fn software_request_records_on_the_cpu_path() {
    check_window_recording(true, "CPU");
}

#[test]
fn region_starts_at_the_requested_pixel() {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let display = device::display_of(window.handle()).unwrap().name;
    // The right half of the window, starting exactly where the colours change.
    let region = Rect { x: AT.0 + SIZE.0 / 2, y: AT.1, w: SIZE.0 as u32 / 2, h: SIZE.1 as u32 };
    let recording = record(&request(Source::Region(display, region), false), &[], 12, |i| hint(i == 0));
    assert_eq!(recording.size, (320, 360));
    let frame = &decode(&recording)[5];
    near(frame, 320, (0, 90), COLOURS[1], "left edge");
    near(frame, 320, (1, 270), COLOURS[3], "left edge");
    near(frame, 320, (319, 90), COLOURS[1], "right edge");
}

#[test]
fn layers_are_placed_blended_and_clipped() {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let solid = |w, h, [r, g, b]: [u8; 3], a: u8| {
        let pixel = [b, g, r, 255].map(|c| (u16::from(c) * u16::from(a) / 255) as u8);
        let pixel = [pixel[0], pixel[1], pixel[2], a];
        Arc::new(Image { w, h, data: pixel.repeat((w * h) as usize) })
    };
    let layers = [
        Layer { image: solid(40, 40, MAGENTA, 255), x: -10, y: 5 },
        Layer { image: solid(40, 40, MAGENTA, 255), x: SIZE.0 - 10, y: SIZE.1 - 10 },
        Layer { image: solid(40, 40, MAGENTA, 255), x: 10_000, y: -10_000 },
        Layer { image: solid(20, 20, [255, 0, 0], 128), x: 100, y: 40 },
    ];
    let recording = record(&request(Source::Window(window.id()), false), &layers, 8, |i| hint(i == 0));
    let (w, _) = recording.size;
    let frame = &decode(&recording)[7];
    near(frame, w, (15, 25), MAGENTA, "layer cut off on the left");
    near(frame, w, (50, 25), COLOURS[0], "background right of it");
    near(frame, w, (635, 355), MAGENTA, "layer cut off at the corner");
    near(frame, w, (620, 340), COLOURS[3], "background left of it");
    // Half-transparent red over the top left colour.
    let blend = |bg: u8, over: u8| (u16::from(over) + u16::from(bg) * 127 / 255) as u8;
    near(
        frame,
        w,
        (110, 50),
        [blend(COLOURS[0][0], 128), blend(COLOURS[0][1], 0), blend(COLOURS[0][2], 0)],
        "blended layer",
    );
}

#[test]
fn resized_window_keeps_the_output_size_and_a_closed_one_ends_the_recording() {
    check_resize(false);
}

#[test]
fn resized_and_closed_windows_are_handled_by_the_cpu_path_too() {
    check_resize(true);
}

fn check_resize(software: bool) {
    let Some(_desktop) = desktop() else { return };
    let mut window = TestWindow::open();
    let source = request(Source::Window(window.id()), software);
    let mut resized = false;
    let recording = record(&source, &[], 24, |i| {
        if i == 8 && !resized {
            window.resize(400, 500);
            resized = true;
        }
        hint(i == 0)
    });
    assert_eq!(recording.size, (640, 360));
    let frame = decode(&recording).pop().unwrap();
    // 400x500 shrinks to 288x360 and stands in the middle.
    near(&frame, 640, (40, 180), [0, 0, 0], "bar on the left");
    near(&frame, 640, (600, 180), [0, 0, 0], "bar on the right");
    near(&frame, 640, (176 + 72, 90), COLOURS[0], "content");
    near(&frame, 640, (176 + 216, 270), COLOURS[3], "content");

    let mut path = open_video(&source).unwrap();
    window.close();
    let start = Instant::now();
    let ended = loop {
        match path.update() {
            Err(e) => break e,
            Ok(_) => assert!(start.elapsed() < Duration::from_secs(5), "the closed window went unnoticed"),
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert!(matches!(ended, Error::SourceClosed), "{ended}");
}

/// Closing the capture of a destroyed window once waited forever inside Windows (StopCapture never answered),
/// and with it the recording thread and every test behind the desktop lock.
#[test]
fn the_capture_of_a_closed_window_is_let_go_in_time() {
    let Some(_desktop) = desktop() else { return };
    for round in 0..30 {
        let (done, ended) = mpsc::channel();
        // The path is not Send, so the whole round runs on a thread that may be left waiting.
        thread::spawn(move || {
            let mut window = TestWindow::open();
            let source = request(Source::Window(window.id()), false);
            // As in the recording test: an earlier capture of the window, a resize, then a new capture.
            let mut first = open_video(&source).unwrap();
            for i in 0..12 {
                thread::sleep(TICK);
                let _ = first.update();
                if i == 6 {
                    window.resize(400 + round, 500);
                }
            }
            drop(first);
            let mut path = open_video(&source).unwrap();
            window.close();
            let start = Instant::now();
            while path.update().is_ok() && start.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(20));
            }
            drop(path);
            let _ = done.send(());
        });
        assert!(ended.recv_timeout(Duration::from_secs(15)).is_ok(), "round {round}: letting the capture go hung");
    }
}

/// The other parts of the video path, the encoder above all, take seconds to open on a new computer, and the
/// pictures nobody took meanwhile were the ones kept: the recording began with them.
#[test]
fn the_first_picture_is_not_one_from_when_the_capture_opened() {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let item = capture::Item::Window(window.handle());
    let gpu = device::Gpu::warp().unwrap();
    let mut capture = capture::Capture::open(&gpu, item, item.create().unwrap(), None, false, 30, true).unwrap();
    thread::sleep(Duration::from_secs(1));
    let asked = crate::platform::now();
    while capture.update(&gpu).unwrap().is_none() {
        assert!(crate::platform::now() - asked < 5_000_000_000, "no picture arrived");
        thread::sleep(Duration::from_millis(5));
    }
    let old = (asked - capture.taken) / 1_000_000;
    assert!(old < 100, "the first picture is {old} ms older than the asking");
}

/// Every dropped capture's helper thread ends: repeated recordings do not pile helpers up.
#[test]
fn dropped_captures_leave_no_helper_threads_behind() {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(_desktop) = desktop() else { return };
    let before = capture::HELPERS.load(Relaxed);
    let window = TestWindow::open();
    for _ in 0..8 {
        let mut path = open_video(&request(Source::Window(window.id()), false)).unwrap();
        thread::sleep(TICK);
        let _ = path.update();
    }
    // Other tests drop captures too, so only a count that stays above the start fails.
    let start = Instant::now();
    while capture::HELPERS.load(Relaxed) > before {
        assert!(start.elapsed() < Duration::from_secs(5), "a capture's close helper is still running");
        thread::sleep(Duration::from_millis(20));
    }
}

/// The window is all but invisible on the screen (alpha 1 of 255, at the bottom), so a crop of the desktop
/// could not show its colours: the picture is the window's own, as it must be when something covers it.
#[test]
fn a_window_picture_shows_the_window_not_the_desktop_above_it() {
    let Some(_desktop) = desktop() else { return };
    let (w, h) = (320, 180);
    let window = TestWindow::open_as(WS_EX_LAYERED | WS_EX_TRANSPARENT, (0, 0), (w, h));
    unsafe {
        SetLayeredWindowAttributes(window.handle(), Default::default(), 1, LWA_ALPHA).unwrap();
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(window.handle(), Some(HWND_BOTTOM), 0, 0, 0, 0, flags).unwrap();
    }
    thread::sleep(Duration::from_millis(200)); // painted
    let picture = crate::platform::window_picture(window.id()).unwrap();
    assert_eq!((picture.w, picture.h), (w as u32, h as u32));
    // A point inside each quadrant, clear of the square on the middle line.
    for (i, (x, y)) in [(80, 40), (240, 40), (80, 140), (240, 140)].into_iter().enumerate() {
        let [b, g, r, _] = picture.data[(y * picture.w as usize + x) * 4..][..4].try_into().unwrap();
        let near = [r, g, b].iter().zip(COLOURS[i]).all(|(a, b)| a.abs_diff(b) <= 3);
        assert!(near, "quadrant {i}: {:?}", (r, g, b));
    }
}

#[test]
fn region_is_cut_to_the_display() {
    let rect = |x, y, w, h| Rect { x, y, w, h };
    assert_eq!(clamp(rect(10, 20, 300, 200), (1920, 1080)).unwrap(), rect(10, 20, 300, 200));
    assert_eq!(clamp(rect(-50, 1000, 300, 200), (1920, 1080)).unwrap(), rect(0, 1000, 250, 80));
    assert!(clamp(rect(1920, 0, 10, 10), (1920, 1080)).is_err());
    assert!(clamp(rect(-20, 0, 10, 10), (1920, 1080)).is_err());
}

fn check_change(software: bool) {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let mut path = open_video(&request(Source::Window(window.id()), software)).expect("the video path opens");
    let start = Instant::now();
    let first = loop {
        if let Some(change) = path.update().unwrap() {
            break change;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no picture arrived");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(first.area, 1.0, "the first picture is a whole one");
    if !capture::has("DirtyRegionMode") {
        return; // every picture counts as whole there
    }
    PARTIAL.store(true, Relaxed);
    let mut areas = Vec::new();
    for _ in 0..60 {
        thread::sleep(TICK);
        areas.extend(path.update().unwrap().map(|c| c.area));
    }
    PARTIAL.store(false, Relaxed);
    areas.sort_by(f32::total_cmp);
    assert!(areas.len() > 10, "{} pictures", areas.len());
    // The square and its trail are 47x20 of 640x360, and a line of 640x20 where it wraps around.
    let median = areas[areas.len() / 2];
    assert!(median > 0.0 && median < 0.05, "median change {median}, all {areas:?}");
}

#[test]
fn window_pictures_report_the_part_that_changed() {
    check_change(false);
}

#[test]
fn cpu_pictures_report_the_part_that_changed() {
    check_change(true);
}

#[test]
fn cpu_path_leaves_no_stale_pixels_when_only_a_part_changes() {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    PARTIAL.store(true, Relaxed);
    let recording = record(&request(Source::Window(window.id()), true), &[], 20, |i| {
        HOLD.store(i >= 16, Relaxed);
        hint(i == 0)
    });
    PARTIAL.store(false, Relaxed);
    HOLD.store(false, Relaxed);
    let frames = decode(&recording);
    let (w, h) = recording.size;
    let row = (h / 2) as usize * w as usize * 3;
    let white =
        frames.last().unwrap()[row..row + w as usize * 3].chunks(3).filter(|p| p.iter().all(|&c| c > 235)).count();
    // A square of 40 pixels: a stale trail adds to it, a changed part that was not copied takes from it.
    assert!((34..=48).contains(&white), "{white} white pixels on the middle row");
}

fn nal_types(data: &[u8]) -> Vec<u8> {
    data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 0x1f).collect()
}

#[test]
fn quantiser_and_key_requests_reach_the_bitstream() {
    check_quantiser(false);
}

#[test]
fn software_encoder_follows_the_quantiser_and_key_requests_too() {
    check_quantiser(true);
}

fn check_quantiser(software: bool) {
    let Some(_desktop) = desktop() else { return };
    let window = TestWindow::open();
    let source = request(Source::Window(window.id()), software);
    // The window is flat colours; noise gives the quantiser something to cost.
    let noise: Vec<u8> = (0..300 * 200 * 4u32)
        .map(|i| if i % 4 == 3 { 255 } else { (i.wrapping_mul(2_654_435_761) >> 24) as u8 })
        .collect();
    let layers = [Layer { image: Arc::new(Image { w: 300, h: 200, data: noise }), x: 20, y: 20 }];
    let size_at = |qp| {
        let r = record(&source, &layers, 12, |i| FrameHint { key: i == 0 || i == 6, qp, camera: 0 });
        let keys: Vec<usize> = (0..r.packets.len()).filter(|&i| r.packets[i].key).collect();
        assert_eq!(keys, [0, 6], "only the requested frames are key frames");
        for &k in &keys {
            let nals = nal_types(&r.packets[k].data);
            assert!(nals.contains(&7) && nals.contains(&8) && nals.contains(&5), "key frame {k} has {nals:?}");
        }
        r.packets.iter().map(|p| p.data.len()).sum::<usize>()
    };
    let (fine, coarse) = (size_at(20), size_at(40));
    assert!(fine > coarse * 3 / 2, "qp 20 gave {fine} bytes, qp 40 gave {coarse}");
}

/// An encoder that only has a name.
struct Named(&'static str);

impl Nv12Encoder for Named {
    fn encode(&mut self, _: &Nv12, _: i64, _: FrameHint, _: PacketSink) -> Result<()> {
        Ok(())
    }
    fn finish(&mut self, _: PacketSink) -> Result<()> {
        Ok(())
    }
    fn name(&self) -> String {
        self.0.into()
    }
}

#[test]
fn the_camera_file_uses_the_hardware_encoder_and_falls_back_to_software_with_the_reason() {
    let hardware = || Ok(Box::new(Named("hardware")) as Box<dyn Nv12Encoder>);
    let software = || Ok(Box::new(Named("software")) as Box<dyn Nv12Encoder>);
    let none = || Err(Error::Unsupported("no chip".into()));
    assert_eq!(choose(hardware, || panic!("software is not needed")).unwrap().name(), "hardware");
    let name = choose(none, software).unwrap().name();
    assert!(name.starts_with("software") && name.contains("no chip"), "{name}");
    let both = choose(none, || Err(Error::Unsupported("no cpu".into()))).err().unwrap().to_string();
    assert!(both.contains("no chip") && both.contains("no cpu"), "{both}");
}

#[test]
fn the_hardware_camera_encoder_keeps_the_picture_when_there_is_one() {
    let _alone = DESKTOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner); // these share one device
    let (Some(ffmpeg), (w, h)) = (tool("ffmpeg"), (320u32, 240u32)) else { return };
    let Ok(mut encoder) = HardwareMft::open((w, h), 30) else { return }; // no hardware encoder here
    // The left half dark, the right half bright: a wrong pitch or plane order shows in the decoded halves.
    let mut frame = Nv12::new(w, h);
    for row in frame.data[..(w * h) as usize].chunks_mut(w as usize) {
        row[..w as usize / 2].fill(40);
        row[w as usize / 2..].fill(200);
    }
    // And the colour planes, which follow the luma in the same rows: U high on the left, low on the right.
    for row in frame.data[(w * h) as usize..].chunks_mut(w as usize) {
        for (x, pair) in row.chunks_mut(2).enumerate() {
            pair.copy_from_slice(if x < w as usize / 4 { &[200, 128] } else { &[60, 128] });
        }
    }
    let mut packets = Vec::new();
    let mut sink = |p: VideoPacket| {
        packets.push(p);
        Ok(())
    };
    for i in 0..20 {
        encoder.encode(&frame, i * 33_333_333, FrameHint { key: i == 0, qp: 26, camera: 0 }, &mut sink).unwrap();
    }
    encoder.finish(&mut sink).unwrap();
    assert!(packets.len() == 20 && packets[0].key, "{} packets", packets.len());
    let file = std::env::temp_dir().join(format!("opr-hw-camera-{}.h264", std::process::id()));
    std::fs::write(&file, packets.iter().flat_map(|p| p.data.iter().copied()).collect::<Vec<_>>()).unwrap();
    let decoded = Command::new(ffmpeg)
        .args(["-v", "error", "-f", "h264", "-i"])
        .arg(&file)
        .args(["-f", "rawvideo", "-pix_fmt", "nv12", "-"])
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    assert!(decoded.stderr.is_empty(), "{}", String::from_utf8_lossy(&decoded.stderr));
    let (luma, chroma) = decoded.stdout[19 * frame.data.len()..].split_at((w * h) as usize);
    let u = |x: usize| chroma[(h / 4) as usize * w as usize + x];
    assert!(u(w as usize / 4) > u(3 * w as usize / 4) + 100, "{} {}", u(w as usize / 4), u(3 * w as usize / 4));
    let last = luma;
    let mean = |x0: usize, x1: usize| {
        let sum: usize = last.chunks(w as usize).map(|r| r[x0..x1].iter().map(|&v| v as usize).sum::<usize>()).sum();
        sum / (h as usize * (x1 - x0))
    };
    let (left, right) = (mean(0, w as usize / 2), mean(w as usize / 2, w as usize));
    assert!(right > left + 100, "left {left}, right {right}");
}

#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    cb: u32,
    faults: u32,
    others: [usize; 8],
    private: usize,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, size: u32) -> i32;
}

fn private_mb() -> usize {
    let mut c = MemoryCounters::default();
    unsafe { K32GetProcessMemoryInfo(-1, &mut c, size_of::<MemoryCounters>() as u32) };
    c.private >> 20
}

#[test]
#[ignore = "reads the memory of the whole process: run it alone"]
fn the_hardware_camera_encoder_memory_stays_flat() {
    let _alone = DESKTOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner); // these share one device
    let (w, h) = (1280, 720);
    let Ok(mut encoder) = HardwareMft::open((w, h), 30) else { return }; // no hardware encoder here
    let mut frame = Nv12::new(w, h);
    let mut sink = |_: VideoPacket| Ok(());
    let mut run = |frames: std::ops::Range<i64>| {
        for i in frames {
            frame.data.fill(i as u8);
            encoder.encode(&frame, i * 33_333_333, FrameHint { key: i == 0, qp: 26, camera: 0 }, &mut sink).unwrap();
            thread::sleep(Duration::from_millis(10));
        }
    };
    run(0..10);
    let before = private_mb();
    run(10..160);
    let after = private_mb();
    assert!(after < before + 30, "{before} MB after 10 pictures, {after} MB after 160");
}

/// An encoder that wants another picture before it returns the first gets one, instead of a ten second stall.
#[test]
fn an_encoder_that_holds_every_picture_gets_one_more() {
    let _alone = DESKTOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner); // these share one device
    let Ok(mut hardware) = HardwareMft::open((640, 360), 30) else { return }; // no hardware encoder here
    let encoder = &mut hardware.encoder;
    let begin = Instant::now();
    let mut given = 0;
    // Taken and never encoded, as if the encoder kept them.
    while given < 4 {
        encoder.acquire(&mut |_| Ok(())).unwrap();
        given += 1;
    }
    assert!(begin.elapsed() < Duration::from_secs(3), "{:?}", begin.elapsed());
}

#[test]
fn the_screen_and_the_camera_file_get_one_device_per_adapter() {
    let _alone = DESKTOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner); // these share one device
    let Some(output) = device::outputs().ok().and_then(|o| o.into_iter().next()) else { return }; // no display
    let Ok(first) = Gpu::shared(&output.adapter) else { return eprintln!("skipped: no graphics card with video") };
    let second = thread::scope(|s| s.spawn(|| Gpu::shared(&output.adapter).unwrap()).join().unwrap());
    assert!(Arc::ptr_eq(&first, &second));
    // One whose encoder stopped responding is not handed out again.
    first.stalled.store(true, Relaxed);
    let third = Gpu::shared(&output.adapter).unwrap();
    assert!(!Arc::ptr_eq(&first, &third));
    // Nothing else holds it: after a recording the device goes, and with it the driver's memory.
    // Tests that make smaller copies meanwhile may still be using it.
    let weak = Arc::downgrade(&first);
    drop((first, second));
    let begin = Instant::now();
    while weak.strong_count() > 0 && begin.elapsed() < Duration::from_secs(60) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(weak.upgrade().is_none());
}
