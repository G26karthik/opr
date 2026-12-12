//! Records the screen to an MP4 file with the Windows video path, without the session.
//!
//! `record --display \\.\DISPLAY1 | --window TITLE | --region X,Y,W,H [--seconds 10] [--fps 30]
//!        [--quality compact|automatic|high] [--software] [--layer] [--out record.mp4]`
//!
//! A region is relative to the display `--display` names (default \\.\DISPLAY1). Every 30 seconds
//! the process prints its CPU use, private memory and handle count.

#[cfg(windows)]
fn main() {
    if let Err(e) = windows::run() {
        eprintln!("record: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("record: the Windows video path is only built on Windows");
}

#[cfg(windows)]
mod windows {
    use ::windows::{
        Win32::{
            Foundation::{FILETIME, HWND, LPARAM},
            System::{
                ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
                Threading::{GetCurrentProcess, GetProcessHandleCount, GetProcessTimes},
            },
            UI::{
                HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
                WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible},
            },
        },
        core::BOOL,
    };
    use opr_engine::{
        frame::{Image, Layer, Rect},
        mp4::{Mp4Writer, VideoTrack},
        platform::{self, Quality, Source, VideoRequest},
        schedule::Scheduler,
        video::VideoPacket,
    };
    use std::{path::PathBuf, sync::Arc, time::Duration};

    const SECOND: i64 = 1_000_000_000;

    struct Args {
        source: Source,
        seconds: u64,
        fps: u32,
        quality: Quality,
        software: bool,
        layer: bool,
        out: PathBuf,
    }

    fn parse() -> Result<Args, String> {
        let mut display = r"\\.\DISPLAY1".to_string();
        let mut source = None;
        let mut args = Args {
            source: Source::Display(String::new()),
            seconds: 10,
            fps: 30,
            quality: Quality::Automatic,
            software: false,
            layer: false,
            out: "record.mp4".into(),
        };
        let mut it = std::env::args().skip(1);
        while let Some(flag) = it.next() {
            let mut value = || it.next().ok_or(format!("{flag} needs a value"));
            match flag.as_str() {
                "--display" => display = value()?,
                "--window" => source = Some(Source::Window(find_window(&value()?)?)),
                "--region" => {
                    let n: Vec<i32> =
                        value()?.split(',').map(|n| n.parse().map_err(|e| format!("{e}"))).collect::<Result<_, _>>()?;
                    let [x, y, w, h] = n[..] else { return Err("--region wants X,Y,W,H".into()) };
                    source = Some(Source::Region(String::new(), Rect { x, y, w: w as u32, h: h as u32 }));
                }
                "--seconds" => args.seconds = value()?.parse().map_err(|e| format!("{e}"))?,
                "--fps" => args.fps = value()?.parse().map_err(|e| format!("{e}"))?,
                "--quality" => {
                    args.quality = match value()?.as_str() {
                        "compact" => Quality::Compact,
                        "automatic" => Quality::Automatic,
                        "high" => Quality::High,
                        other => return Err(format!("unknown quality {other}")),
                    }
                }
                "--out" => args.out = value()?.into(),
                "--software" => args.software = true,
                "--layer" => args.layer = true,
                other => return Err(format!("unknown argument {other}")),
            }
        }
        args.source = match source {
            Some(Source::Region(_, r)) => Source::Region(display, r),
            Some(s) => s,
            None => Source::Display(display),
        };
        Ok(args)
    }

    fn find_window(title: &str) -> Result<u64, String> {
        struct Search<'a>(&'a str, Option<u64>);
        unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let search = unsafe { &mut *(lparam.0 as *mut Search) };
            let mut text = [0u16; 256];
            let n = unsafe { GetWindowTextW(hwnd, &mut text) } as usize;
            let found =
                unsafe { IsWindowVisible(hwnd) }.as_bool() && String::from_utf16_lossy(&text[..n]).contains(search.0);
            if found {
                search.1 = Some(hwnd.0 as u64);
            }
            (!found).into()
        }
        let mut search = Search(title, None);
        let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut search as isize)) };
        search.1.ok_or(format!("no visible window has \"{title}\" in its title"))
    }

    /// A disc with a soft edge, premultiplied.
    fn sprite() -> Arc<Image> {
        const N: u32 = 160;
        let mut data = Vec::new();
        for y in 0..N {
            for x in 0..N {
                let d = ((x as f32 - 79.5).hypot(y as f32 - 79.5) - 70.0).clamp(0.0, 10.0) / 10.0;
                let a = 1.0 - d;
                data.extend([(40.0 * a) as u8, (150.0 * a) as u8, (255.0 * a) as u8, (255.0 * a) as u8]);
            }
        }
        Arc::new(Image { w: N, h: N, data })
    }

    fn cpu_seconds() -> f64 {
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as f64 / 1e7;
        ticks(kernel) + ticks(user)
    }

    /// `since` is the CPU time and the clock at the start.
    fn report(since: (f64, i64), frames: u64, dropped: u64) {
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        let mut handles = 0;
        unsafe {
            let _ = GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut memory).cast(), size_of_val(&memory) as u32);
            let _ = GetProcessHandleCount(GetCurrentProcess(), &mut handles);
        }
        eprintln!(
            "cpu {:.1}% of a core, private {:.1} MB, {handles} handles, {frames} frames, {dropped} dropped ticks",
            (cpu_seconds() - since.0) * 100.0 / ((platform::now() - since.1) as f64 / 1e9),
            memory.PrivateUsage as f64 / 1048576.0,
        );
    }

    pub fn run() -> Result<(), String> {
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let args = parse()?;
        let request = VideoRequest {
            source: args.source,
            quality: args.quality,
            fps: args.fps,
            cursor: true,
            software: args.software,
        };
        let mut path = platform::open_video(&request).map_err(|e| e.to_string())?;
        let size = path.size();
        eprintln!("{} {}x{}", path.name(), size.0, size.1);
        let mut writer =
            Mp4Writer::create(&args.out, VideoTrack { w: size.0, h: size.1 }, None).map_err(|e| e.to_string())?;
        let mut scheduler = Scheduler::new(args.quality, size, args.fps);
        let sprite = sprite();

        let (wall, cpu) = (platform::now(), cpu_seconds());
        let (frame, total) = (SECOND / i64::from(args.fps), args.seconds as i64 * SECOND);
        let (mut tick, mut frames, mut dropped, mut bytes, mut reported) = (0i64, 0u64, 0u64, 0usize, 0i64);
        let mut spent = Vec::new();
        let fail = |e: opr_engine::Error| e.to_string();
        loop {
            let due = tick * frame;
            if due >= total {
                break;
            }
            let now = platform::now() - wall;
            if now < due {
                std::thread::sleep(Duration::from_nanos((due - now) as u64));
            } else if now - due >= frame {
                // The ticks that passed while the previous frame was encoded are gone.
                let late = (now - due) / frame;
                dropped += late as u64;
                tick += late;
                continue;
            }
            let pts = platform::now() - wall;
            let changed = path.update().map_err(fail)?;
            let layers: Vec<Layer> = if args.layer {
                let phase = pts as f32 / SECOND as f32;
                let (x, y) = (
                    (size.0 as f32 * (0.5 + 0.4 * phase.sin()) - 80.0) as i32,
                    (size.1 as f32 * (0.5 + 0.4 * (1.7 * phase).cos()) - 80.0) as i32,
                );
                vec![Layer { image: sprite.clone(), x, y }]
            } else {
                Vec::new()
            };
            if let Some(hint) = scheduler.tick(pts, changed || args.layer) {
                let mut sink = |packet: VideoPacket| {
                    scheduler.spent(packet.data.len());
                    bytes += packet.data.len();
                    frames += 1;
                    writer.video(packet)
                };
                let started = platform::now();
                path.encode(&layers, pts, hint, &mut sink).map_err(fail)?;
                spent.push((platform::now() - started) as f64 / 1e6);
            }
            tick += 1;
            if pts - reported >= 30 * SECOND {
                reported = pts;
                report((cpu, wall), frames, dropped);
            }
        }
        let mut sink = |packet: VideoPacket| {
            bytes += packet.data.len();
            frames += 1;
            writer.video(packet)
        };
        path.finish(&mut sink).map_err(fail)?;
        let elapsed = (platform::now() - wall) as f64 / 1e9;
        writer.finish(platform::now() - wall).map_err(fail)?;
        report((cpu, wall), frames, dropped);
        spent.sort_by(f64::total_cmp);
        let at = |q: f64| spent.get(((spent.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(0.0);
        eprintln!(
            "{frames} frames, {:.0} bytes per minute, {dropped} dropped ticks, {elapsed:.1} s; encode call median {:.1} ms, p95 {:.1}, max {:.1}",
            bytes as f64 * 60.0 / elapsed,
            at(0.5),
            at(0.95),
            at(1.0)
        );
        Ok(())
    }
}
