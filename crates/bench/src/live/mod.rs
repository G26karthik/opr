//! `opr-bench play`: shows a scene in real time in a borderless topmost window that covers a
//! display, so that recorders see real screen content. Every frame carries a marker with the
//! number of the scene frame it shows, and the player logs when each one reached the screen.
//!
//! The avsync scene also beeps through the default output at the instant of each flash.
mod audio;
mod window;

use opr_bench::{
    gfx::Rect,
    marker,
    scenes::{Kind, Scene},
};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicI64, Ordering::Relaxed},
        mpsc::{channel, sync_channel, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::Duration,
};
use window::{last_input, wait_for_compositor, Window};

pub struct Options {
    pub kind: Kind,
    pub seconds: f64,
    pub fps: u32,
    pub display: Option<String>,
    pub log: Option<String>,
}

/// Exit status when the owner touched the keyboard or mouse.
pub const EXIT_INPUT: i32 = 3;
/// The scene starts this long after the audio clock is known.
const LEAD: i64 = 500_000_000;

/// QueryPerformanceCounter in nanoseconds: the clock the recorders and WASAPI use.
pub fn now() -> i64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut ticks, mut frequency) = (0, 0);
    unsafe {
        let _ = QueryPerformanceFrequency(&mut frequency);
        let _ = QueryPerformanceCounter(&mut ticks);
    }
    (i128::from(ticks) * 1_000_000_000 / i128::from(frequency)) as i64
}

struct Frame {
    index: u64,
    /// Number of the latest frame up to this one whose picture differs from its predecessor.
    version: u16,
    /// Pixels that changed, with the marker; empty when the picture is the previous one.
    dirty: Rect,
    bgra: Vec<u8>,
}

/// Renders ahead of the clock on its own thread; the buffers come back through `free`.
fn render_frames(scene: Scene, fps: f64, total: u64, out: SyncSender<Frame>, free: Receiver<Vec<u8>>) {
    let stride = scene.w as usize * 4;
    let mut version = 0;
    for index in 0..total {
        let mut bgra = free.try_recv().unwrap_or_else(|_| vec![0; stride * scene.h as usize]);
        scene.render(index, fps, &mut bgra, stride);
        let dirty = scene.dirty(index, fps).into_iter().fold(Rect::default(), Rect::union);
        let dirty = if dirty.is_empty() { dirty } else { dirty.union(marker::RECT) };
        if !dirty.is_empty() {
            version = index as u16;
        }
        marker::draw(&mut bgra, stride, version);
        if out.send(Frame { index, version, dirty, bgra }).is_err() {
            return;
        }
    }
}

pub fn play(o: Options) -> Result<(), String> {
    let mut window = Window::open(o.display.as_deref())?;
    let (fps, total) = (f64::from(o.fps), (o.seconds * f64::from(o.fps)).round() as u64);
    if total >= 1 << 16 {
        return Err("the marker holds 65535 frames".into());
    }
    let scene = Scene::new(o.kind, window.size.0, window.size.1, 1);
    let origin = Arc::new(AtomicI64::new(0));
    let audio = (o.kind == Kind::AvSync).then(|| audio::start(origin.clone())).transpose()?;
    let (frames, queue) = sync_channel(6);
    let (free, recycled) = channel();
    thread::spawn(move || render_frames(scene, fps, total, frames, recycled));

    let t0 = now() + LEAD;
    origin.store(t0, Relaxed);
    let owner = last_input();
    // Written as it happens, because the benchmark script kills the player once the recording is done.
    let mut log = o.log.map(std::fs::File::create).transpose().map_err(|e| e.to_string())?;
    let mut emit = |line: String| {
        if let Some(file) = &mut log {
            let _ = writeln!(file, "{line}");
        }
    };
    emit(format!("origin,{t0}"));
    if let Some((_, clock)) = &audio {
        emit(format!("audible,{},{}", clock.audible, clock.spread));
    }
    // Frame 0 is on screen before the scene starts, so that nothing else is ever recorded.
    let first = queue.recv().map_err(|_| "the render thread ended")?;
    window.show(&first.bgra, Rect::new(0, 0, window.size.0, window.size.1));
    wait_for_compositor();
    emit(format!("frame,0,{}", now()));
    let (mut next, mut current, mut changed, mut late, mut ready, mut beeps) =
        (None, Some(first), Rect::default(), 0, false, 0);
    loop {
        window.pump();
        if last_input() != owner {
            eprintln!("play: input from the owner, stopping");
            std::process::exit(EXIT_INPUT);
        }
        let t = now();
        let due = if t < t0 { 0 } else { ((t - t0) as f64 * fps / 1e9) as u64 };
        if due >= total {
            break;
        }
        if t >= t0 && !ready {
            ready = true;
            println!("READY");
            let _ = std::io::stdout().flush();
        }
        while t0 + beeps * 1_000_000_000 <= t && audio.is_some() {
            emit(format!("beep,{beeps},{}", t0 + beeps * 1_000_000_000));
            beeps += 1;
        }
        // The newest frame that is due; older ones are not shown.
        while let Some(f) = next.take().or_else(|| queue.try_recv().ok()) {
            if f.index > due {
                next = Some(f);
                break;
            }
            changed = changed.union(f.dirty);
            if let Some(old) = current.replace(f) {
                let _ = free.send(old.bgra);
            }
        }
        let frame = current.as_ref().expect("set before the loop");
        if changed.is_empty() {
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        if frame.index < due {
            late += 1;
            emit(format!("late,{late}"));
        }
        window.show(&frame.bgra, changed);
        changed = Rect::default();
        wait_for_compositor();
        emit(format!("frame,{},{}", frame.version, now()));
    }
    Ok(())
}
