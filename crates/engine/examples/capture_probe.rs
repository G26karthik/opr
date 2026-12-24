//! What Windows Graphics Capture delivers of a window that shows numbered pictures 60 times a second: the source
//! and the capture alone, without the engine. Windows only; the window has one pixel on the display.
//!
//! cargo run --release -p opr-engine --example capture_probe -- [--source gdi|d3d] [--seconds 10] [--fps 60]
//!     [--buffers 4] [--interval-us 1667|none] [--regions report|render|none] [--hold-ms 0] [--poll-us 0]
//!     [--cursor] [--consumers 1] [--alpha 0..255|none (default: 1 for gdi, none for d3d)] [--csv FILE]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    probe::main()
}

#[cfg(windows)]
mod probe {
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering::Relaxed},
            mpsc,
        },
        thread,
        time::{Duration, Instant},
    };
    use windows::{
        Foundation::{TimeSpan, TypedEventHandler},
        Graphics::{
            Capture::*,
            DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        },
        Win32::{
            Foundation::*,
            Graphics::{
                Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                Direct3D11::*,
                Dxgi::{Common::*, *},
                Gdi::*,
            },
            System::{
                LibraryLoader::GetModuleHandleW,
                Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
                WinRT::{
                    Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                    Graphics::Capture::IGraphicsCaptureItemInterop,
                },
            },
            UI::{HiDpi::*, WindowsAndMessaging::*},
        },
        core::{Interface, Result, factory, w},
    };

    const W: usize = 1920;
    const H: usize = 1080;
    const CELL: usize = 16;
    const CELLS: usize = 22;

    /// QueryPerformanceCounter in microseconds, the clock of `SystemRelativeTime`.
    fn now() -> i64 {
        let (mut t, mut f) = (0, 0);
        unsafe {
            let _ = QueryPerformanceCounter(&mut t);
            let _ = QueryPerformanceFrequency(&mut f);
        }
        (t as i128 * 1_000_000 / f as i128) as i64
    }

    /// The counter strip of the presenter harness: guard 1 and 0, 16 bits of `n`, 4 check bits.
    fn strip(n: u16) -> Vec<u32> {
        let check = (n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF;
        let word = 0b10 << 20 | u32::from(n) << 4 | u32::from(check);
        let row: Vec<u32> = (0..CELLS * CELL)
            .map(|x| if word >> (CELLS - 1 - x / CELL) & 1 == 1 { 0xFFFF_FFFF } else { 0xFF00_0000 })
            .collect();
        row.repeat(CELL)
    }

    fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
        }
        Ok((dev.expect("device"), ctx.expect("context")))
    }

    unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    /// Paints numbered pictures until `done`; returns (number, time the paint returned). The GDI window is the
    /// presenter harness's (layered, alpha 1/255); the Direct3D one is a flip-model swap chain. Both lie at the
    /// bottom of the z-order with one pixel on the display.
    fn source(
        d3d: bool,
        alpha: Option<u8>,
        fps: u32,
        done: &AtomicBool,
        sent: mpsc::Sender<isize>,
    ) -> Result<Vec<(u16, i64)>> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("OprCaptureProbe");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) - 1;
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN) + GetSystemMetrics(SM_CYVIRTUALSCREEN) - 1;
            let mut ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
            if alpha.is_some() {
                ex |= WS_EX_LAYERED;
            }
            let (w, h) = (W as i32, H as i32);
            let title = w!("opr capture probe");
            let hwnd =
                CreateWindowExW(ex, class, title, WS_POPUP, x, y, w, h, None, None, Some(instance.into()), None)?;
            if let Some(alpha) = alpha {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA)?;
            }
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags)?;

            let swap = if d3d {
                let (dev, ctx) = device()?;
                let adapter = dev.cast::<IDXGIDevice>()?.GetAdapter()?;
                let factory: IDXGIFactory2 = adapter.GetParent()?;
                let desc = DXGI_SWAP_CHAIN_DESC1 {
                    Width: W as u32,
                    Height: H as u32,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    ..Default::default()
                };
                let chain = factory.CreateSwapChainForHwnd(&dev, hwnd, &desc, None, None)?;
                Some((dev, ctx, chain))
            } else {
                None
            };
            sent.send(hwnd.0 as isize).expect("main waits");

            let mut px = vec![0u32; W * H];
            let (mut n, mut paints) = (0u16, Vec::new());
            let step = Duration::from_nanos(1_000_000_000 / u64::from(fps));
            let mut due = Instant::now();
            while !done.load(Relaxed) {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                n = n.wrapping_add(1);
                let marker = strip(n);
                // The whole picture changes, as a video does.
                let shade = u32::from(n % 200) + 20;
                if let Some((dev, ctx, chain)) = &swap {
                    let back: ID3D11Texture2D = chain.GetBuffer(0)?;
                    let mut target = None;
                    dev.CreateRenderTargetView(&back, None, Some(&mut target))?;
                    let c = shade as f32 / 255.0;
                    ctx.ClearRenderTargetView(target.as_ref().expect("view"), &[c, c, c, 1.0]);
                    let area = D3D11_BOX {
                        left: 0,
                        top: 0,
                        front: 0,
                        right: (CELLS * CELL) as u32,
                        bottom: CELL as u32,
                        back: 1,
                    };
                    let pitch = (CELLS * CELL * 4) as u32;
                    ctx.UpdateSubresource(&back, 0, Some(&area), marker.as_ptr().cast(), pitch, 0);
                    chain.Present(1, DXGI_PRESENT(0)).ok()?;
                } else {
                    px.fill(shade * 0x01_01_01);
                    for (row, from) in marker.chunks(CELLS * CELL).enumerate() {
                        px[row * W..row * W + CELLS * CELL].copy_from_slice(from);
                    }
                    let info = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: W as i32,
                            biHeight: -(H as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let dc = GetDC(Some(hwnd));
                    let (w, h) = (W as u32, H as u32);
                    SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, px.as_ptr().cast(), &info, DIB_RGB_COLORS);
                    ReleaseDC(Some(hwnd), dc);
                    let _ = GdiFlush();
                }
                paints.push((n, now()));
                due += step;
                thread::sleep(due.saturating_duration_since(Instant::now()));
            }
            drop(swap);
            DestroyWindow(hwnd)?;
            Ok(paints)
        }
    }

    #[derive(Clone)]
    struct Options {
        buffers: i32,
        interval_us: Option<i64>,
        regions: Option<GraphicsCaptureDirtyRegionMode>,
        cursor: bool,
        hold_ms: u64,
        /// 0: the FrameArrived event; else TryGetNextFrame this often, as the engine does.
        poll_us: u64,
    }

    /// One delivered frame: (number in its pixels, SystemRelativeTime, time it was taken), microseconds.
    type Seen = (Option<u16>, i64, i64);

    struct Reader {
        ctx: ID3D11DeviceContext,
        staging: ID3D11Texture2D,
        hold_ms: u64,
        seen: Mutex<Vec<Seen>>,
    }

    impl Reader {
        /// Takes every waiting frame.
        fn drain(&self, pool: &Direct3D11CaptureFramePool) -> Result<()> {
            let mut seen = self.seen.lock().expect("one reader");
            while let Ok(frame) = pool.TryGetNextFrame() {
                let taken = now();
                let stamp = frame.SystemRelativeTime()?.duration / 10;
                let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                let area =
                    D3D11_BOX { left: 0, top: 0, front: 0, right: (CELLS * CELL) as u32, bottom: CELL as u32, back: 1 };
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                let n = unsafe {
                    let tex: ID3D11Texture2D = access.GetInterface()?;
                    self.ctx.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &tex, 0, Some(&area));
                    self.ctx.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                    let row = map.pData.cast::<u8>().add(CELL / 2 * map.RowPitch as usize);
                    let word =
                        (0..CELLS).fold(0u32, |w, i| w << 1 | u32::from(*row.add((i * CELL + CELL / 2) * 4 + 1) > 127));
                    self.ctx.Unmap(&self.staging, 0);
                    let (n, check) = ((word >> 4) as u16, word & 0xF);
                    let want = u32::from((n ^ n >> 4 ^ n >> 8 ^ n >> 12 ^ 0xA) & 0xF);
                    (word >> 20 == 0b10 && check == want).then_some(n)
                };
                thread::sleep(Duration::from_millis(self.hold_ms));
                frame.Close()?;
                seen.push((n, stamp, taken));
            }
            Ok(())
        }
    }

    fn capture(hwnd: isize, o: &Options, seconds: f64) -> Result<Vec<Seen>> {
        let (dev, ctx) = device()?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: (CELLS * CELL) as u32,
            Height: CELL as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        unsafe { dev.CreateTexture2D(&desc, None, Some(&mut staging))? };
        let dxgi: IDXGIDevice = dev.cast()?;
        let d3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(hwnd as *mut _))? };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            o.buffers,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(o.cursor)?;
        let _ = session.SetIsBorderRequired(false);
        if let Some(mode) = o.regions {
            session.SetDirtyRegionMode(mode)?;
        }
        if let Some(us) = o.interval_us {
            session.SetMinUpdateInterval(TimeSpan { duration: us * 10 })?;
        }
        let reader = Arc::new(Reader {
            ctx,
            staging: staging.expect("staging"),
            hold_ms: o.hold_ms,
            seen: Mutex::new(Vec::new()),
        });
        if o.poll_us == 0 {
            let reader = reader.clone();
            pool.FrameArrived(&TypedEventHandler::new(
                move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| reader.drain(pool.ok()?),
            ))?;
        }
        session.StartCapture()?;
        let begin = Instant::now();
        while begin.elapsed().as_secs_f64() < seconds {
            if o.poll_us == 0 {
                thread::sleep(Duration::from_millis(20));
            } else {
                thread::sleep(Duration::from_micros(o.poll_us));
                reader.drain(&pool)?;
            }
        }
        session.Close()?;
        pool.Close()?;
        let seen = reader.seen.lock().expect("one reader").clone();
        Ok(seen)
    }

    fn gaps(t: impl Iterator<Item = i64>) -> String {
        let t: Vec<i64> = t.collect();
        let mut g: Vec<i64> = t.windows(2).map(|w| w[1] - w[0]).collect();
        g.sort_unstable();
        if g.is_empty() {
            return "-".into();
        }
        let at = |q: usize| g[(g.len() - 1) * q / 100] as f64 / 1e3;
        let long = g.iter().filter(|&&g| g > 25_000).count();
        format!("p1 {:.1} p50 {:.1} p95 {:.1} p99 {:.1} ms, {long} over 25 ms", at(1), at(50), at(95), at(99))
    }

    pub fn main() -> Result<()> {
        let mut args = std::env::args().skip(1);
        let (mut d3d, mut seconds, mut fps, mut consumers, mut csv) = (false, 10.0, 60, 1, None);
        let mut alpha = None;
        // The engine's settings.
        let mut o = Options {
            buffers: 4,
            interval_us: Some(1667),
            regions: Some(GraphicsCaptureDirtyRegionMode::ReportOnly),
            cursor: false,
            hold_ms: 0,
            poll_us: 0,
        };
        while let Some(flag) = args.next() {
            if flag == "--cursor" {
                o.cursor = true;
                continue;
            }
            let v = args.next().expect("a value");
            match flag.as_str() {
                "--source" => d3d = v == "d3d",
                "--seconds" => seconds = v.parse().expect("seconds"),
                "--alpha" => alpha = Some(v.parse::<u8>().ok()),
                "--fps" => fps = v.parse().expect("fps"),
                "--buffers" => o.buffers = v.parse().expect("buffers"),
                "--interval-us" => o.interval_us = v.parse().ok(),
                "--regions" => {
                    o.regions = match v.as_str() {
                        "report" => Some(GraphicsCaptureDirtyRegionMode::ReportOnly),
                        "render" => Some(GraphicsCaptureDirtyRegionMode::ReportAndRender),
                        _ => None,
                    }
                }
                "--hold-ms" => o.hold_ms = v.parse().expect("ms"),
                "--poll-us" => o.poll_us = v.parse().expect("us"),
                "--consumers" => consumers = v.parse().expect("count"),
                "--csv" => csv = Some(v),
                other => panic!("unknown argument {other}"),
            }
        }
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let done = Arc::new(AtomicBool::new(false));
        let (sent, received) = mpsc::channel();
        let painter = {
            let done = done.clone();
            let alpha = alpha.unwrap_or((!d3d).then_some(1));
            thread::spawn(move || source(d3d, alpha, fps, &done, sent))
        };
        let hwnd = received.recv_timeout(Duration::from_secs(10)).expect("window");
        thread::sleep(Duration::from_millis(500));
        let others: Vec<_> = (1..consumers)
            .map(|_| {
                let o = o.clone();
                thread::spawn(move || capture(hwnd, &o, seconds))
            })
            .collect();
        let mut all = vec![capture(hwnd, &o, seconds)?];
        for t in others {
            all.push(t.join().expect("consumer")?);
        }
        done.store(true, Relaxed);
        let paints = painter.join().expect("painter")?;
        let painted: HashMap<u16, i64> = paints.iter().copied().collect();

        for (i, seen) in all.iter().enumerate() {
            // The first second is left out: the capture is still starting.
            let from = seen.first().map_or(0, |s| s.2 + 1_000_000);
            let seen: Vec<&Seen> = seen.iter().filter(|s| s.2 >= from).collect();
            let numbers: Vec<u16> = seen.iter().filter_map(|s| s.0).collect();
            let (Some(&first), Some(&last)) = (numbers.first(), numbers.last()) else {
                println!("consumer {i}: no readable frame");
                continue;
            };
            let mut distinct = numbers.clone();
            distinct.dedup();
            let expected = last.wrapping_sub(first) as usize + 1;
            let mut late: Vec<i64> = seen.iter().filter_map(|s| Some(s.1 - painted.get(&s.0?)?)).collect();
            late.sort_unstable();
            println!(
                "consumer {i}: painted {expected} delivered {} distinct {} missed {} repeated {} unreadable {}",
                seen.len(),
                distinct.len(),
                expected - distinct.len(),
                numbers.len() - distinct.len(),
                seen.len() - numbers.len(),
            );
            println!("  stamp gaps: {}", gaps(seen.iter().map(|s| s.1)));
            println!("  taken gaps: {}", gaps(seen.iter().map(|s| s.2)));
            let at = |q: usize| late[(late.len() - 1) * q / 100] as f64 / 1e3;
            println!("  paint to stamp: p1 {:.1} p50 {:.1} p99 {:.1} ms", at(1), at(50), at(99));
            let mut wait: Vec<i64> = seen.iter().map(|s| s.2 - s.1).collect();
            wait.sort_unstable();
            println!("  stamp to taken: p50 {:.1} ms", wait[wait.len() / 2] as f64 / 1e3);
        }
        println!("source paint gaps: {}", gaps(paints.iter().map(|p| p.1)));
        if let Some(path) = csv {
            let mut lines: Vec<String> = paints.iter().map(|(n, t)| format!("p,{n},{t}")).collect();
            lines.extend(all[0].iter().map(|(n, s, t)| format!("c,{},{s},{t}", n.map_or(-1, i64::from))));
            std::fs::write(path, lines.join("\n")).expect("csv");
        }
        Ok(())
    }
}
