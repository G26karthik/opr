//! The beep of the avsync scene, through a WASAPI shared-mode render stream on the default output.
//!
//! The stream clock says when each written frame is heard (`IAudioClock` position paired with a
//! QueryPerformanceCounter stamp), so the beep can start at an exact host time whatever the
//! render latency is.
use std::{
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering::Relaxed},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED},
};

const RATE: u32 = 48_000;
const HZ: f64 = 1000.0;
/// About -26 dBFS before the master volume.
const LEVEL: f32 = 0.05;
const LENGTH: f64 = 0.05;
const RAMP: f64 = 0.001;

/// Host time (ns) at which frame 0 of the stream is heard, and how far the estimates scattered.
pub struct Clock {
    pub audible: i64,
    pub spread: i64,
}

pub struct Beeper {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Beeper {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// One beep at the start of every second counted from `origin` (host ns; 0 while unknown).
fn beep(seconds: f64) -> f32 {
    let p = seconds.rem_euclid(1.0);
    if seconds < 0.0 || p >= LENGTH {
        return 0.0;
    }
    let ramp = (p / RAMP).min((LENGTH - p) / RAMP).min(1.0);
    LEVEL * ramp as f32 * (std::f64::consts::TAU * HZ * p).sin() as f32
}

/// Starts the stream with silence; returns once its clock is measured. The beeps begin when
/// `origin` becomes non-zero.
pub fn start(origin: Arc<AtomicI64>) -> Result<(Beeper, Clock), String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let thread = {
        let stop = stop.clone();
        thread::spawn(move || {
            if let Err(e) = render(&stop, &origin, &tx) {
                let _ = tx.send(Err(e.to_string()));
            }
        })
    };
    let beeper = Beeper { stop, thread: Some(thread) };
    let clock = rx.recv().map_err(|_| "audio thread ended")??;
    Ok((beeper, clock))
}

fn render(
    stop: &AtomicBool,
    origin: &AtomicI64,
    ready: &mpsc::Sender<Result<Clock, String>>,
) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // IEEE float
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        let size = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        let clock: IAudioClock = client.GetService()?;
        let frequency = clock.GetFrequency()? as f64;

        let mut written = 0u64;
        let mut fill = |audible: Option<i64>| -> windows::core::Result<()> {
            let frames = size - client.GetCurrentPadding()?;
            if frames == 0 {
                return Ok(());
            }
            let data = render.GetBuffer(frames)?.cast::<f32>();
            for i in 0..frames as usize {
                let origin = origin.load(Relaxed);
                let s = match audible {
                    Some(a) if origin != 0 => {
                        let heard = a + (written as f64 * 1e9 / RATE as f64) as i64;
                        beep((heard - origin) as f64 / 1e9)
                    }
                    _ => 0.0,
                };
                ptr::write_unaligned(data.add(i * 2), s);
                ptr::write_unaligned(data.add(i * 2 + 1), s);
                written += 1;
            }
            render.ReleaseBuffer(frames, 0)
        };
        fill(None)?;
        client.Start()?;
        // The position advances in steps of the engine period, so one reading is off by up to
        // that much; many readings show the scatter.
        let mut estimates = Vec::new();
        for _ in 0..50 {
            thread::sleep(Duration::from_millis(5));
            fill(None)?;
            let (mut position, mut qpc) = (0, 0);
            clock.GetPosition(&mut position, Some(&mut qpc))?;
            estimates.push(qpc as i64 * 100 - (position as f64 / frequency * 1e9) as i64);
        }
        estimates.sort_unstable();
        let a = estimates[estimates.len() / 2];
        let audible = Some(a);
        let _ = ready.send(Ok(Clock { audible: a, spread: estimates[estimates.len() - 1] - estimates[0] }));
        while !stop.load(Relaxed) {
            thread::sleep(Duration::from_millis(5));
            fill(audible)?;
        }
        let _ = client.Stop();
    }
    Ok(())
}
