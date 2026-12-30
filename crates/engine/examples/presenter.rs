//! The presenter workload benchmark: the real `Recorder` on a window of its own, with a synthetic camera and
//! fake audio inputs. No screen, camera, microphone or loopback is ever opened. The window is click-through, at
//! alpha 1/255, at the bottom of the z-order, with one pixel on the display. Driven by
//! crates/bench/scripts/workload.py.
//!
//! `presenter --scene code|slides|log|motion|video30|video60|long --seconds N --seed S --out FILE [--size WxH] [--speech WAV]
//! [--fps N] [--camera normal|lowlight] [--system] [--software] [--flip] [--no-record]`, `presenter --render --scene S --seed S
//! --size WxH` (the source pictures, see `pictures`), or `presenter --recover FILE`.
//! Windows only.
//!
//! The window is painted with GDI, or with `--flip` through a Direct3D flip-model swap chain. Full-picture motion
//! needs the latter: of 60 GDI pictures a second, Windows Graphics Capture only ever saw about 80 % on a 144 Hz
//! display (docs/dev/research/frame-delivery.md).
//!
//! Every painted picture carries a counter in the top left corner (the strip of crates/bench/src/marker.rs);
//! `FILE.log.csv` gets `p,counter,us,ms` per paint and `s,us,media_us,dropped,paused` every 20 ms of the recording,
//! times from the harness's start. `--no-record` draws, makes camera pictures and reads the fake audio without a
//! Recorder, to size the harness itself.
//!
//! Every 5 s a white square flashes top left while a 7 kHz beep sounds, both from one clock, so that the A/V
//! offset can be read from the file. The last line is `RESULT key=value ...`.

fn main() {
    #[cfg(windows)]
    if let Err(e) = bench::main() {
        eprintln!("presenter: {e}");
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    eprintln!("presenter: Windows only");
}

#[cfg(windows)]
mod bench {
    use opr_engine::{
        audio::{AudioInput, CHANNELS, RATE},
        camera::CameraLayout,
        frame::PixelFormat,
        mp4,
        platform::{self, Quality, Resolution, Source, VideoRequest},
        session::{Config, OpenAudio, Recorder},
        video::{Camera, CameraFrame, Latest, VideoCodec},
    };
    use std::{
        f64::consts::TAU,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::{COLORREF, FILETIME, HWND, LPARAM, LRESULT, WPARAM},
            Graphics::{
                Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                Direct3D11::*,
                Dxgi::{Common::*, *},
                Gdi::*,
            },
            System::{LibraryLoader::GetModuleHandleW, Threading::*},
            UI::{HiDpi::*, WindowsAndMessaging::*},
        },
        core::{Interface, w},
    };

    const MARK_EVERY: i64 = 5_000; // ms
    const MARK_FIRST: i64 = 2_000;
    const MARK_LONG: i64 = 200;

    /// Whether the flash and the beep are on at `ms` since the harness started.
    fn marked(ms: i64) -> bool {
        ms >= MARK_FIRST && (ms - MARK_FIRST) % MARK_EVERY < MARK_LONG
    }

    fn mix(mut x: u64) -> u64 {
        // splitmix64: every run with one seed draws the same content.
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    // ---- the screen ----

    struct Canvas {
        w: usize,
        h: usize,
        px: Vec<u32>,
    }

    impl Canvas {
        fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, color: u32) {
            for row in y.min(self.h)..(y + h).min(self.h) {
                self.px[row * self.w + x.min(self.w)..row * self.w + (x + w).min(self.w)].fill(color);
            }
        }

        /// One of 64 invented 5x7 glyphs, `ps` pixels to a dot.
        fn glyph(&mut self, x: usize, y: usize, ps: usize, code: u64, color: u32) {
            let bits = (mix(code % 64 + 1) & mix(code % 64 + 977)) | (mix(code % 64 + 31) & 0x0001_0842_1084);
            for dot in 0..35 {
                if bits >> dot & 1 == 1 {
                    self.fill(x + dot % 5 * ps, y + dot / 5 * ps, ps, ps, color);
                }
            }
        }

        /// A line of text-like words, `len` characters, of which the first `shown` are drawn.
        fn line(&mut self, (x, y): (usize, usize), ps: usize, seed: u64, len: u64, shown: u64, color: u32) {
            for i in 0..len.min(shown) {
                if !mix(seed ^ (i << 20)).is_multiple_of(6) {
                    self.glyph(x + i as usize * 6 * ps, y, ps, mix(seed ^ i), color);
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Scene {
        Code,
        Slides,
        Log,
        Motion,
        Video30,
        Video60,
        Long,
    }

    fn line_len(seed: u64, n: u64) -> u64 {
        8 + mix(seed ^ n ^ 0x55) % 60
    }

    /// What is on screen at `ms`: pictures with equal keys are equal.
    fn key(scene: Scene, ms: i64) -> u64 {
        let t = ms as u64;
        let content = match scene {
            Scene::Code => ((t * 14 / 1000) << 1) | ((t / 500) & 1),
            Scene::Slides => t / 8000,
            Scene::Log => t / 250,
            Scene::Motion if t % 30_000 < 15_000 => t * 60 / 1000,
            Scene::Motion => t * 30 / 1000,
            // Half a tick off the paint loop's 60 a second, so that rounding never merges or skips a picture.
            Scene::Video30 => (t + 8) * 30 / 1000,
            Scene::Video60 => (t + 8) * 60 / 1000,
            Scene::Long => return (key(part(ms), ms) << 2) | ((t / 30_000) % 4),
        };
        (content << 1) | u64::from(marked(ms))
    }

    fn part(ms: i64) -> Scene {
        [Scene::Code, Scene::Slides, Scene::Log, Scene::Motion][(ms / 30_000 % 4) as usize]
    }

    fn draw(c: &mut Canvas, scene: Scene, seed: u64, ms: i64) {
        let (w, h, t) = (c.w, c.h, ms as u64);
        let ps = ((2 * h + 540) / 1080).max(1);
        let (cw, ch) = (6 * ps, 11 * ps);
        let rows = h / ch - 2;
        const INK: [u32; 4] = [0xD4D4D4, 0x569CD6, 0xCE9178, 0x6A9955];
        match scene {
            Scene::Long => return draw(c, part(ms), seed, ms),
            Scene::Code => {
                c.fill(0, 0, w, h, 0x1E1E1E);
                // Typed text on top of a screenful that was already there, so that it scrolls soon.
                let mut left = t * 14 / 1000;
                let mut last = rows as u64 - 3;
                while left > line_len(seed, last) {
                    left -= line_len(seed, last);
                    last += 1;
                }
                let first = (last + 1).saturating_sub(rows as u64);
                for n in first..=last {
                    let (y, len) = ((n - first + 1) as usize * ch, line_len(seed, n));
                    let indent = (mix(seed ^ n ^ 7) % 4 * 4) as usize * cw;
                    let shown = if n == last { left } else { len };
                    c.line((8 * cw + indent, y), ps, mix(seed ^ n), len, shown, INK[(mix(n) % 4) as usize]);
                    c.line((2 * cw, y), ps, n + 1, 3, 3, 0x858585);
                    if n == last && t / 500 % 2 == 0 {
                        c.fill(8 * cw + indent + shown as usize * cw, y, ps * 2, ch - 2 * ps, 0xFFFFFF);
                    }
                }
            }
            Scene::Slides => {
                let n = mix(seed ^ (t / 8000 + 100));
                c.fill(0, 0, w, h, 0xF7F5F0);
                c.fill(0, 0, w, h / 7, [0x1F4E79, 0x7A2E2E, 0x2E5E3E][(t / 8000 % 3) as usize]);
                c.line((w / 16, h / 20), ps * 3, n, 24, 24, 0xFFFFFF);
                for i in 0..5 {
                    let y = h / 4 + i * h / 10;
                    c.fill(w / 16, y + 2 * ps, 4 * ps, 4 * ps, 0x333333);
                    c.line((w / 16 + 3 * cw, y), ps * 2, mix(n ^ i as u64), 20 + mix(n + i as u64) % 14, 64, 0x222222);
                }
                for i in 0..6 {
                    let bar = (mix(n ^ (i as u64 + 40)) % 100) as usize * h / 300 + h / 20;
                    c.fill(w * 10 / 16 + i * w / 20, h * 3 / 4 - bar, w / 28, bar, 0x4472C4 + (i as u32) * 0x0A1500);
                }
            }
            Scene::Log => {
                // Every 7 s the developer switches between the build log and a two-pane editor.
                let n = rows as u64 + t / 250 * 2;
                if t / 7000 % 2 == 0 {
                    c.fill(0, 0, w, h, 0x0C0C0C);
                    for (row, n) in (n - rows as u64..n).enumerate() {
                        let color = [0xCCCCCC, 0x16C60C, 0xF9F1A5, 0xCCCCCC][(mix(seed ^ n ^ 3) % 4) as usize];
                        let len = 20 + mix(seed ^ n) % 100;
                        c.line((cw, (row + 1) * ch), ps, mix(seed ^ n), len, len, color);
                    }
                } else {
                    c.fill(0, 0, w, h, 0xFFFFFF);
                    c.fill(0, 0, w / 5, h, 0xE8E8E8);
                    for row in 0..rows as u64 {
                        let y = (row as usize + 1) * ch;
                        c.line((cw, y), ps, mix(seed ^ row ^ 900), 6 + mix(row) % 20, 26, 0x444444);
                        let len = line_len(seed, row + 2000);
                        c.line((w / 4, y), ps, mix(seed ^ row ^ 2000), len, len, 0x1F1F1F);
                        c.line((w * 5 / 8, y), ps, mix(seed ^ row ^ 3000), len / 2 + 10, len, 0x0451A5);
                    }
                }
            }
            Scene::Motion if t % 30_000 < 15_000 => {
                // Smooth scrolling of a page, 300 pixels (at 1080p) a second.
                c.fill(0, 0, w, h, 0xFFFFFF);
                let scroll = (t % 30_000) as usize * 300 * h / 1080 / 1000;
                for n in scroll / ch..(scroll + h) / ch + 1 {
                    let y = (n * ch).saturating_sub(scroll);
                    if n % 14 < 9 {
                        let len = line_len(seed, n as u64) + 40;
                        c.line((w / 8, y), ps, mix(seed ^ n as u64), len, len, 0x202020);
                    } else {
                        c.fill(w / 8, y, w * 3 / 4, ch, 0x300000 + (mix(n as u64 / 14) as u32 & 0x7F7F));
                    }
                }
            }
            Scene::Motion | Scene::Video30 | Scene::Video60 => {
                // A video: moving gradients and two drifting objects.
                let s = match scene {
                    Scene::Video30 => (t + 8) * 30 / 1000,
                    Scene::Video60 => (t + 8) * 60 / 1000,
                    _ => t * 30 / 1000,
                } as usize;
                for y in 0..h {
                    let row = &mut c.px[y * w..(y + 1) * w];
                    for (x, p) in row.iter_mut().enumerate() {
                        let r = (x * 255 / w + s * 3) as u32 & 0xFF;
                        let g = (y * 255 / h + s * 2) as u32 & 0xFF;
                        let grain = (mix((x / 4 + y / 4 * 4096 + s / 2 * 7_000_003) as u64) & 15) as u32;
                        *p = r << 16 | g << 8 | (96 + grain);
                    }
                }
                for i in 0..2 {
                    let x = (w / 2) as f64 * (1.0 + 0.7 * (s as f64 * 0.04 + i as f64 * 2.0).sin());
                    let y = (h / 2) as f64 * (1.0 + 0.6 * (s as f64 * 0.057 + i as f64).cos());
                    c.fill(
                        (x as usize).saturating_sub(h / 10),
                        (y as usize).saturating_sub(h / 10),
                        h / 5,
                        h / 5,
                        0xF0E0A0,
                    );
                }
            }
        }
        let side = 96 * h / 1080;
        c.fill(0, 0, side, side, if marked(ms) { 0xFFFFFF } else { 0 });
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    const CELL: usize = 16;
    const CELLS: usize = 22;

    /// The counter strip of crates/bench/src/marker.rs: guard 1 and 0, 16 bits of `n`, 4 check bits.
    fn counter(c: &mut Canvas, n: u16) {
        let check = (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF;
        let word = 0b10 << 20 | u32::from(n) << 4 | u32::from(check);
        for i in 0..CELLS {
            let color = if word >> (CELLS - 1 - i) & 1 == 1 { 0xFFFFFF } else { 0 };
            c.fill(i * CELL, 0, CELL, CELL, color);
        }
    }

    /// A flip-model swap chain on the harness window; every picture is uploaded whole.
    struct Flip(ID3D11DeviceContext, IDXGISwapChain1);

    impl Flip {
        fn open(hwnd: HWND, (w, h): (usize, usize)) -> windows::core::Result<Self> {
            let (mut dev, mut ctx) = (None, None);
            unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    None,
                    Some(&mut ctx),
                )?;
            }
            let (dev, ctx) = (dev.expect("device"), ctx.expect("context"));
            let factory: IDXGIFactory2 = unsafe { dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()? };
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w as u32,
                Height: h as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            };
            let chain = unsafe { factory.CreateSwapChainForHwnd(&dev, hwnd, &desc, None, None)? };
            Ok(Self(ctx, chain))
        }

        fn present(&self, c: &Canvas) {
            let Flip(ctx, chain) = self;
            unsafe {
                let back: ID3D11Texture2D = chain.GetBuffer(0).expect("back buffer");
                ctx.UpdateSubresource(&back, 0, None, c.px.as_ptr().cast(), c.w as u32 * 4, 0);
                chain.Present(0, DXGI_PRESENT(0)).ok().expect("present");
            }
        }
    }

    /// Owns the window: repaints the rectangle that changed, 60 times a second at most.
    fn screen(
        scene: Scene,
        seed: u64,
        (w, h): (usize, usize),
        t0: Instant,
        flip: bool,
        done: &AtomicBool,
        sent: mpsc::Sender<isize>,
    ) -> Vec<(u16, u64, i64)> {
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None).expect("module");
            let class = w!("OprPresenterBench");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            // One pixel column and row on the display, at its bottom right corner.
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) - 1;
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN) - 1;
            let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let title = w!("opr presenter bench");
            let style = WS_POPUP;
            let hwnd = CreateWindowExW(
                ex,
                class,
                title,
                style,
                x,
                y,
                w as i32,
                h as i32,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .expect("window");
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA).expect("alpha");
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags).expect("bottom");
            hwnd
        };
        let flip = flip.then(|| Flip::open(hwnd, (w, h)).expect("swap chain"));
        sent.send(hwnd.0 as isize).expect("main waits");
        let mut shown = Canvas { w, h, px: vec![0; w * h] };
        let mut next = Canvas { w, h, px: vec![0; w * h] };
        let (mut last, mut first) = (u64::MAX, true);
        let mut tick = Instant::now();
        let (mut n, mut paints) = (0u16, Vec::new());
        while !done.load(Relaxed) {
            let mut m = MSG::default();
            unsafe {
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            let ms = t0.elapsed().as_millis() as i64;
            if key(scene, ms) != last {
                last = key(scene, ms);
                draw(&mut next, scene, seed, ms);
                counter(&mut next, n); // the previous number, so that only a change of content counts
                let differs = |y: usize| first || next.px[y * w..(y + 1) * w] != shown.px[y * w..(y + 1) * w];
                if let Some(top) = (0..h).find(|&y| differs(y)) {
                    let bottom = (0..h).rfind(|&y| differs(y)).expect("some row differs") + 1;
                    let (mut left, mut right) = (w, 0);
                    for y in top..bottom {
                        let (a, b) = (&next.px[y * w..(y + 1) * w], &shown.px[y * w..(y + 1) * w]);
                        left = (0..left).find(|&x| first || a[x] != b[x]).unwrap_or(left);
                        right = (right..w).rfind(|&x| first || a[x] != b[x]).map_or(right, |x| x + 1);
                    }
                    n = n.wrapping_add(1);
                    counter(&mut next, n);
                    let blit = |(left, top, width, height): (usize, usize, usize, usize)| {
                        // A top-down band starting at row `top`.
                        let info = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: w as i32,
                                biHeight: -(height as i32),
                                biPlanes: 1,
                                biBitCount: 32,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        unsafe {
                            let dc = GetDC(Some(hwnd));
                            SetDIBitsToDevice(
                                dc,
                                left as i32,
                                top as i32,
                                width as u32,
                                height as u32,
                                left as i32,
                                0,
                                0,
                                height as u32,
                                next.px[top * w..].as_ptr().cast(),
                                &info,
                                DIB_RGB_COLORS,
                            );
                            ReleaseDC(Some(hwnd), dc);
                        }
                    };
                    // The strip on its own, so that it does not stretch the changed rectangle to the corner.
                    if let Some(flip) = &flip {
                        flip.present(&next);
                    } else {
                        blit((left, top, right - left, bottom - top));
                        blit((0, 0, (CELLS * CELL).min(w), CELL.min(h)));
                        unsafe {
                            let _ = GdiFlush();
                        }
                    }
                    paints.push((n, t0.elapsed().as_micros() as u64, ms));
                    std::mem::swap(&mut shown, &mut next);
                    first = false;
                }
            }
            tick += Duration::from_micros(16_667);
            thread::sleep(tick.saturating_duration_since(Instant::now()));
            tick = tick.max(Instant::now() - Duration::from_millis(50));
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        paints
    }

    // ---- the camera ----

    struct Synthetic(Latest);
    impl Camera for Synthetic {
        fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
            self.0.get()
        }
    }

    const CAM: (usize, usize) = (1280, 720);
    const GRAIN: usize = 1 << 21; // room for one picture at any offset

    /// Smoothed noise, -128..128: neighbouring pixels agree, as after a camera's own processing.
    fn grain(seed: u64) -> Vec<i16> {
        let raw: Vec<i16> = (0..GRAIN + 2).map(|i| (mix(seed ^ i as u64) & 255) as i16 - 128).collect();
        (0..GRAIN).map(|i| (raw[i] + 2 * raw[i + 1] + raw[i + 2]) / 4).collect()
    }

    /// A wall, shoulders and a head that sways. Low light is darker (gamma) and three times as noisy.
    fn camera_picture(noise: &[i16], seed: u64, tick: u64, lowlight: bool, data: &mut Vec<u8>) {
        let (w, h) = CAM;
        let s = tick as f64 / 30.0;
        let (cx, cy) = (640.0 + 40.0 * (s * 0.7).sin() + 12.0 * (s * 2.3).sin(), 310.0 + 10.0 * (s * 1.1).sin());
        let dim: [u8; 256] =
            std::array::from_fn(
                |v| {
                    if lowlight { (255.0 * (v as f64 / 255.0).powf(1.8) * 0.45) as u8 } else { v as u8 }
                },
            );
        // The noise of one picture shares half its strength with the one before.
        let offset = |tick: u64| mix(seed ^ tick) as usize % (GRAIN - w * h);
        let (now, before) = (&noise[offset(tick)..], &noise[offset(tick.wrapping_sub(1))..]);
        let amplitude = if lowlight { 12 } else { 4 };
        data.clear();
        data.resize(w * h * 2, 0);
        for y in 0..h {
            let head_dy = (y as f64 - cy) / 170.0;
            let half = (1.0 - head_dy * head_dy).max(0.0).sqrt() * 130.0;
            let shoulders = if y as f64 > cy + 140.0 { 150.0 + (y as f64 - cy - 140.0) * 1.6 } else { 0.0 };
            for x in 0..w {
                let dx = (x as f64 - cx).abs();
                let (mut luma, u, v) = if dx < half {
                    let shade = 175 - (dx / 3.0) as i32 - (head_dy * 20.0) as i32;
                    let eyes = (y as f64 - cy + 30.0).abs() < 9.0 && (dx - 48.0).abs() < 16.0;
                    let mouth = (y as f64 - cy - 75.0).abs() < 4.0 + 6.0 * (s * 9.0).sin().abs() && dx < 40.0;
                    (if eyes || mouth { 60 } else { shade }, 110, 152)
                } else if dx < shoulders {
                    (70 + ((x / 16 + y / 16) % 2) as i32 * 6, 150, 120)
                } else {
                    (150 - (y / 9) as i32 + (x / 14) as i32, 126, 131)
                };
                let i = y * w + x;
                luma = (luma + (now[i] as i32 + before[i] as i32) * amplitude / 128).clamp(0, 255);
                data[i * 2] = dim[luma as usize];
                data[i * 2 + 1] = if x % 2 == 0 { u } else { v };
            }
        }
    }

    fn camera_thread(camera: Arc<Synthetic>, seed: u64, lowlight: bool, done: &AtomicBool) {
        let noise = grain(seed);
        let mut pool: Vec<Arc<CameraFrame>> = Vec::new();
        let (mut tick, mut due) = (0, Instant::now());
        while !done.load(Relaxed) {
            let i = pool.iter_mut().position(|f| Arc::get_mut(f).is_some()).unwrap_or_else(|| {
                let (w, h) = (CAM.0 as u32, CAM.1 as u32);
                let stride = CAM.0 * 2;
                pool.push(Arc::new(CameraFrame {
                    at: 0,
                    format: PixelFormat::Yuy2,
                    color: Default::default(),
                    w,
                    h,
                    stride,
                    data: Vec::new(),
                }));
                pool.len() - 1
            });
            camera_picture(&noise, seed, tick, lowlight, &mut Arc::get_mut(&mut pool[i]).expect("free").data);
            camera.0.publish(pool[i].clone());
            tick += 1;
            due += Duration::from_micros(33_333);
            thread::sleep(due.saturating_duration_since(Instant::now()));
        }
    }

    // ---- the sound ----

    #[derive(Clone)]
    enum Sound {
        /// Mono samples at 48 kHz, looped; the marker beeps replace them.
        Speech(Arc<Vec<f32>>),
        /// Soft chords, standing in for what other programs play.
        Music,
    }

    struct Fake {
        sound: Sound,
        t0: Instant,
        /// The harness start in the engine's host time.
        origin: i64,
        next: i64,
        block: Vec<f32>,
    }

    const BLOCK: i64 = RATE as i64 / 100;

    impl AudioInput for Fake {
        fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> opr_engine::Result<()> {
            let now = self.t0.elapsed().as_micros() as i64 * RATE as i64 / 1_000_000;
            while self.next + BLOCK <= now {
                for (i, pair) in self.block.chunks_mut(CHANNELS).enumerate() {
                    let n = self.next + i as i64;
                    let ms = n * 1000 / RATE as i64;
                    let value = match &self.sound {
                        Sound::Speech(_) if marked(ms) => 0.6 * (TAU * 7000.0 * n as f64 / RATE as f64).sin() as f32,
                        // Silent around a beep, so that its onset stands alone.
                        Sound::Speech(_) if marked(ms + 300) || marked(ms - 300) => 0.0,
                        Sound::Speech(s) => s[n as usize % s.len()],
                        Sound::Music => {
                            let root = [220.0, 174.6, 261.6, 196.0][(ms / 2000 % 4) as usize];
                            let t = n as f64 / RATE as f64;
                            let tone = |f: f64| (TAU * f * t).sin();
                            (0.05 * (tone(root) + tone(root * 1.26) + tone(root * 1.5) + 0.3 * tone(root * 4.0))) as f32
                        }
                    };
                    pair.fill(value);
                }
                lend(self.origin + self.next * 1_000_000_000 / RATE as i64, &self.block);
                self.next += BLOCK;
            }
            Ok(())
        }
    }

    fn fake(sound: Sound, t0: Instant, origin: i64) -> OpenAudio {
        Box::new(move || {
            // From now on, as a device that was just opened.
            let next = t0.elapsed().as_micros() as i64 * RATE as i64 / 1_000_000 / BLOCK * BLOCK;
            let block = vec![0.0; BLOCK as usize * CHANNELS];
            Ok(Box::new(Fake { sound: sound.clone(), t0, origin, next, block }) as Box<dyn AudioInput>)
        })
    }

    /// The samples of a 48 kHz 16-bit mono WAV file.
    fn wav(path: &str) -> Result<Vec<f32>, String> {
        let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let mut at = 12;
        while at + 8 <= b.len() {
            let size = u32::from_le_bytes(b[at + 4..at + 8].try_into().expect("4 bytes")) as usize;
            let body = &b[at + 8..(at + 8 + size).min(b.len())];
            let mono48 = |f: &[u8]| f.len() >= 16 && f[2] == 1 && f[4..8] == RATE.to_le_bytes() && f[14] == 16;
            if &b[at..at + 4] == b"fmt " && !mono48(body) {
                return Err(format!("{path}: not 48 kHz 16-bit mono"));
            }
            if &b[at..at + 4] == b"data" {
                let samples: Vec<f32> =
                    body.as_chunks::<2>().0.iter().map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0).collect();
                if samples.is_empty() {
                    break;
                }
                return Ok(samples);
            }
            at += 8 + size + size % 2;
        }
        Err(format!("{path}: no sound"))
    }

    // ---- measurements ----

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        pools: [usize; 4],
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Memory, cb: u32) -> i32;
    }

    fn memory() -> Memory {
        let mut m = Memory { cb: size_of::<Memory>() as u32, ..Default::default() };
        unsafe { K32GetProcessMemoryInfo(-1, &mut m, m.cb) };
        m
    }

    /// Kernel plus user time, in seconds.
    fn cpu(get: impl FnOnce(&mut FILETIME, &mut FILETIME, &mut FILETIME, &mut FILETIME)) -> f64 {
        let mut t = [FILETIME::default(); 4];
        let [a, b, c, d] = &mut t;
        get(a, b, c, d);
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime)) as f64;
        (ticks(t[2]) + ticks(t[3])) / 1e7
    }
    fn process_cpu() -> f64 {
        cpu(|a, b, c, d| unsafe {
            let _ = GetProcessTimes(GetCurrentProcess(), a, b, c, d);
        })
    }
    /// The CPU time of the calling thread, added to `total` in microseconds.
    fn account(total: &AtomicU64) {
        let spent = cpu(|a, b, c, d| unsafe {
            let _ = GetThreadTimes(GetCurrentThread(), a, b, c, d);
        });
        total.fetch_add((spent * 1e6) as u64, Relaxed);
    }

    /// This process's video memory, local and shared, summed over the adapters.
    fn gpu_memory() -> impl Fn() -> u64 {
        let mut adapters: Vec<IDXGIAdapter3> = Vec::new();
        if let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
            for i in 0.. {
                let Ok(a) = (unsafe { factory.EnumAdapters1(i) }) else { break };
                adapters.extend(a.cast::<IDXGIAdapter3>().ok());
            }
        }
        move || {
            let mut sum = 0;
            for a in &adapters {
                for group in [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL] {
                    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                    if unsafe { a.QueryVideoMemoryInfo(0, group, &mut info) }.is_ok() {
                        sum += info.CurrentUsage;
                    }
                }
            }
            sum
        }
    }

    pub fn main() -> Result<(), String> {
        let mut args = std::env::args().skip(1);
        let (mut scene, mut seconds, mut seed, mut size) = (Scene::Code, 30.0, 1u64, (1920, 1080));
        let (mut out, mut speech, mut camera, mut system, mut software) =
            (String::from("presenter.mp4"), None, None, false, false);
        let mut flip = false;
        let (mut fps, mut record, mut render) = (30u32, true, false);
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or(format!("{flag} needs a value"));
            let number = |e: std::num::ParseIntError| e.to_string();
            match flag.as_str() {
                "--recover" => {
                    let path = value()?;
                    let done = mp4::recover(path.as_ref()).map_err(|e| e.to_string())?;
                    println!("RESULT recovered={done}");
                    return Ok(());
                }
                "--scene" => {
                    scene = match value()?.as_str() {
                        "code" => Scene::Code,
                        "slides" => Scene::Slides,
                        "log" => Scene::Log,
                        "motion" => Scene::Motion,
                        "video30" => Scene::Video30,
                        "video60" => Scene::Video60,
                        "long" => Scene::Long,
                        other => return Err(format!("unknown scene {other}")),
                    }
                }
                "--seconds" => seconds = value()?.parse().map_err(|e| format!("{e}"))?,
                "--fps" => fps = value()?.parse().map_err(number)?,
                "--no-record" => record = false,
                "--render" => render = true,
                "--seed" => seed = value()?.parse().map_err(number)?,
                "--size" => {
                    let v = value()?;
                    let (w, h) = v.split_once('x').ok_or("--size needs WxH")?;
                    size = (w.parse().map_err(number)?, h.parse().map_err(number)?);
                }
                "--out" => out = value()?,
                "--speech" => speech = Some(Arc::new(wav(&value()?)?)),
                "--camera" => camera = Some(value()? == "lowlight"),
                "--system" => system = true,
                "--software" => software = true,
                "--flip" => flip = true,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if render {
            return pictures(scene, seed, size);
        }
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        // CPU the harness itself spends drawing and making camera pictures, to take off the process's.
        let harness = Arc::new(AtomicU64::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (t0, origin) = (Instant::now(), platform::now());
        let (sent, received) = mpsc::channel();
        let painter = {
            let done = done.clone();
            let harness = harness.clone();
            thread::spawn(move || {
                let paints = screen(scene, seed, size, t0, flip, &done, sent);
                account(&harness);
                paints
            })
        };
        let hwnd = received.recv_timeout(Duration::from_secs(10)).map_err(|_| "no window")?;
        thread::sleep(Duration::from_millis(500));

        let webcam = camera.map(|_| Arc::new(Synthetic(Latest::default())));
        let camera_maker = webcam.clone().zip(camera).map(|(webcam, lowlight)| {
            let (done, harness) = (done.clone(), harness.clone());
            thread::spawn(move || {
                camera_thread(webcam.clone(), seed, lowlight, &done);
                account(&harness);
            })
        });
        while webcam.as_ref().is_some_and(|c| c.latest().is_none()) {
            thread::sleep(Duration::from_millis(5));
        }

        let request = VideoRequest {
            source: Source::Window(hwnd as u64),
            quality: Quality::Automatic,
            resolution: Resolution::Automatic,
            fps,
            cursor: false,
            software,
            codec: VideoCodec::H264,
        };
        let layout = CameraLayout::default();
        let config = Config {
            output: out.clone().into(),
            fps,
            quality: Quality::Automatic,
            audio_bitrate: None,
            countdown: Duration::ZERO,
            video: Box::new(move || platform::open_video(&request)),
            camera: webcam.clone().map(|c| c as Arc<dyn Camera>),
            layout: layout.clone().into(),
            microphone: speech.map(|s| fake(Sound::Speech(s), t0, origin)),
            system_audio: system.then(|| fake(Sound::Music, t0, origin)),
            aac: Box::new(platform::aac_encoder),
            separate_audio: false,
            replay: Duration::ZERO,
            pointer: None,
            camera_file: false,
            cancel: Default::default(),
        };

        let sampler = {
            let done = done.clone();
            thread::spawn(move || {
                let gpu = gpu_memory();
                let mut samples: Vec<[u64; 3]> = Vec::new();
                while !done.load(Relaxed) {
                    let m = memory();
                    samples.push([m.private as u64, m.ws as u64, gpu()]);
                    thread::sleep(Duration::from_millis(100));
                }
                samples
            })
        };

        let base_private = memory().private as u64;
        let cpu0 = process_cpu();
        if !record {
            let mut inputs = Vec::new();
            for open in [config.microphone, config.system_audio].into_iter().flatten() {
                inputs.push(open().map_err(|e| e.to_string())?);
            }
            while t0.elapsed().as_secs_f64() < seconds {
                for input in &mut inputs {
                    let mut sink = |_, block: &[f32]| {
                        std::hint::black_box(block);
                    };
                    input.read(&mut sink).map_err(|e| e.to_string())?;
                }
                thread::sleep(Duration::from_millis(10));
            }
            done.store(true, Relaxed);
            painter.join().map_err(|_| "the painter failed")?;
            if let Some(t) = camera_maker {
                t.join().map_err(|_| "the camera failed")?;
            }
            let samples = sampler.join().map_err(|_| "the sampler failed")?;
            let mut fields = vec![("cpu_total_seconds", format!("{:.2}", process_cpu() - cpu0))];
            fields.extend(memory_fields(base_private, &samples));
            result(&fields);
            return Ok(());
        }
        let begin = Instant::now();
        let recorder = Recorder::start(config).map_err(|e| e.to_string())?;
        let first_frame = begin.elapsed();
        println!("STARTED");

        // The camera is moved, resized, hidden and shown again, then the recording pauses once. A long run
        // repeats the layout changes every minute.
        let cycle = f64::min(seconds, 60.0);
        let changed = |center, size, visible| CameraLayout { center, size, visible, ..layout.clone() };
        let changes = [
            (0.25, changed((0.12, 0.8), 0.28, true)),
            (0.40, changed((0.12, 0.8), 0.42, true)),
            (0.55, changed((0.12, 0.8), 0.42, false)),
            (0.65, changed((0.5, 0.2), 0.22, true)),
            (0.75, layout.clone()),
        ];
        let begin = Instant::now();
        let (mut step, mut paused) = (0, 0);
        let mut log = Vec::new();
        while begin.elapsed().as_secs_f64() < seconds {
            let (at_us, s) = (t0.elapsed().as_micros(), recorder.status());
            log.push(format!("s,{at_us},{},{},{}", s.duration.as_micros(), s.dropped, u8::from(s.paused)));
            let at = begin.elapsed().as_secs_f64();
            let (lap, part) = ((at / cycle) as usize, (at / cycle).fract());
            let next = lap * changes.len() + changes.iter().filter(|c| c.0 <= part).count();
            if next > step {
                step = next;
                recorder.set_layout(changes[(step - 1) % changes.len()].1.clone());
            }
            if paused == 0 && at > cycle * 0.8 {
                recorder.pause();
                paused = 1;
            }
            if paused == 1 && at > cycle * 0.8 + 2.0 {
                recorder.resume();
                paused = 2;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let status = recorder.status();
        let begin = Instant::now();
        let recording = recorder.stop().map_err(|e| e.to_string())?;
        let stop = begin.elapsed();
        done.store(true, Relaxed);
        let paints = painter.join().map_err(|_| "the painter failed")?;
        if let Some(t) = camera_maker {
            t.join().map_err(|_| "the camera failed")?;
        }
        let samples = sampler.join().map_err(|_| "the sampler failed")?;
        log.extend(paints.iter().map(|(n, us, ms)| format!("p,{n},{us},{ms}")));
        std::fs::write(format!("{out}.log.csv"), log.join("\n")).map_err(|e| e.to_string())?;
        let harness_cpu = harness.load(Relaxed) as f64 / 1e6;
        let cpu_total = process_cpu() - cpu0;
        let cpu_seconds = cpu_total - harness_cpu;

        let mut fields = vec![
            ("encoder", status.backend),
            ("files", recording.files.len().to_string()),
            ("warning", recording.warning.unwrap_or_default().replace(['\t', '\n'], " ")),
            ("media_seconds", format!("{:.2}", status.duration.as_secs_f64())),
            ("frames", status.frames.to_string()),
            ("dropped", status.dropped.to_string()),
            ("first_frame_ms", format!("{:.0}", first_frame.as_secs_f64() * 1e3)),
            ("stop_ms", format!("{:.0}", stop.as_secs_f64() * 1e3)),
            ("quality", format!("{:?}", Quality::Automatic)),
            ("requested_fps", fps.to_string()),
            ("cpu_seconds", format!("{cpu_seconds:.2}")),
            ("cpu_total_seconds", format!("{cpu_total:.2}")),
            ("harness_cpu_seconds", format!("{harness_cpu:.2}")),
        ];
        fields.extend(memory_fields(base_private, &samples));
        result(&fields);
        Ok(())
    }

    /// The pictures named by the lines `counter ms` on stdin, as raw BGRx on stdout: the references the file is
    /// compared with.
    fn pictures(scene: Scene, seed: u64, (w, h): (usize, usize)) -> Result<(), String> {
        use std::io::{BufRead, Write};
        let mut c = Canvas { w, h, px: vec![0; w * h] };
        let mut out = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| e.to_string())?;
            let (n, ms) = line.split_once(' ').ok_or("lines are `counter ms`")?;
            draw(&mut c, scene, seed, ms.parse().map_err(|_| "bad ms")?);
            counter(&mut c, n.parse().map_err(|_| "bad counter")?);
            let bytes: Vec<u8> = c.px.iter().flat_map(|p| p.to_le_bytes()).collect();
            out.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn result(fields: &[(&str, String)]) {
        let line: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!("RESULT\t{}", line.join("\t"));
    }

    /// Peak of all samples, and the median of the first and last quarter after the first 5 s: growth.
    fn memory_fields(base_private: u64, samples: &[[u64; 3]]) -> [(&'static str, String); 11] {
        let steady = &samples[samples.len().min(50)..];
        let quarter = (steady.len() / 4).max(1).min(steady.len());
        let mb = |b: u64| b as f64 / 1048576.0;
        let stats = |i: usize| {
            let median = |part: &[[u64; 3]]| {
                let mut v: Vec<u64> = part.iter().map(|s| s[i]).collect();
                v.sort_unstable();
                mb(v.get(v.len() / 2).copied().unwrap_or(0))
            };
            let peak = mb(samples.iter().map(|s| s[i]).max().unwrap_or(0));
            (peak, median(steady), median(&steady[..quarter]), median(&steady[steady.len() - quarter..]))
        };
        let (private, ws, gpu) = (stats(0), stats(1), stats(2));
        [
            ("private_before_mb", format!("{:.0}", mb(base_private))),
            ("private_peak_mb", format!("{:.0}", private.0)),
            ("private_median_mb", format!("{:.0}", private.1)),
            ("private_first_quarter_mb", format!("{:.1}", private.2)),
            ("private_last_quarter_mb", format!("{:.1}", private.3)),
            ("ws_peak_mb", format!("{:.0}", ws.0)),
            ("ws_median_mb", format!("{:.0}", ws.1)),
            ("dxgi_peak_mb", format!("{:.0}", gpu.0)),
            ("dxgi_median_mb", format!("{:.0}", gpu.1)),
            ("dxgi_first_quarter_mb", format!("{:.1}", gpu.2)),
            ("dxgi_last_quarter_mb", format!("{:.1}", gpu.3)),
        ]
    }
}
