//! Hardware probe for the Windows audio adapters: records 5 s of microphone and system audio,
//! plays a quiet tone through a WASAPI render stream, and reports block sizes, timestamp jitter,
//! drift against `platform::now`, levels, and whether the tone came back at the right time and pitch.
//! Nothing is written to disk. Run with `cargo run --release --example audio_probe`.
//! The mixer is not used: its contract is still unimplemented on this branch.

#[cfg(not(windows))]
fn main() {
    println!("The audio probe needs Windows.");
}

#[cfg(windows)]
fn main() {
    probe::run();
}

#[cfg(windows)]
mod probe {
    use opr_engine::{
        audio::{AudioInput, CHANNELS, RATE},
        platform::{microphones, now, open_microphone, open_system_audio},
    };
    use std::{
        ptr,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicI64, Ordering::Relaxed},
            mpsc,
        },
        thread,
        time::Duration,
    };
    use windows::Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    };

    const SECONDS: i64 = 5;
    const TONE_HZ: f64 = 1234.0;
    const TONE_LEVEL: f32 = 0.05;
    const MS: f64 = 1e6;

    #[derive(Default)]
    struct Stats {
        /// (start host time, frames, host time of the read that delivered it)
        blocks: Vec<(i64, usize, i64)>,
        peak: f32,
        squares: f64,
        samples: usize,
        /// Left channel with the start time of each block's first sample; kept for the tone only.
        keep: Option<Vec<(i64, Vec<f32>)>>,
    }

    pub fn run() {
        let list = microphones().expect("microphones");
        println!("{} microphone(s), default first: {:?}", list.len(), list.iter().map(|d| &d.name).collect::<Vec<_>>());

        let mut inputs: Vec<(&str, Box<dyn AudioInput>, Stats)> = Vec::new();
        match open_microphone("") {
            Ok(mic) => inputs.push(("microphone", mic, Stats::default())),
            Err(e) => println!("microphone unavailable: {e}"),
        }
        match open_system_audio() {
            Ok(system) => inputs.push(("system audio", system, Stats { keep: Some(Vec::new()), ..Default::default() })),
            Err(e) => println!("system audio unavailable: {e}"),
        }
        // Start the tone only now, so that loopback is already running and sees its first sample.
        let (told, tone_started) = mpsc::channel();
        let (stop, audible) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicI64::new(0)));
        let player = {
            let (stop, audible) = (stop.clone(), audible.clone());
            thread::spawn(move || play_tone(&stop, told, &audible))
        };
        let tone_at = tone_started.recv().expect("tone player");
        let end = now() + SECONDS * 1_000_000_000;
        while now() < end {
            thread::sleep(Duration::from_millis(10));
            for (_, input, stats) in &mut inputs {
                let read_at = now();
                input
                    .read(&mut |start, samples| {
                        stats.blocks.push((start, samples.len() / CHANNELS, read_at));
                        stats.peak = samples.iter().fold(stats.peak, |p, s| p.max(s.abs()));
                        stats.squares += samples.iter().map(|&s| s as f64 * s as f64).sum::<f64>();
                        stats.samples += samples.len();
                        if let Some(keep) = &mut stats.keep {
                            keep.push((start, samples.iter().step_by(CHANNELS).copied().collect()));
                        }
                    })
                    .expect("read");
            }
        }
        stop.store(true, Relaxed);
        player.join().unwrap();

        for (name, _, stats) in &inputs {
            report(name, stats);
        }
        if let Some((_, _, stats)) = inputs.iter().find(|(n, ..)| *n == "system audio") {
            check_tone(stats, tone_at, audible.load(Relaxed));
        }
    }

    fn median(v: &mut [f64]) -> f64 {
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(f64::NAN)
    }

    fn report(name: &str, s: &Stats) {
        println!("\n== {name}: {} blocks, {} frames", s.blocks.len(), s.samples / CHANNELS);
        if s.blocks.len() < 3 {
            println!("too few blocks to analyse");
            return;
        }
        let mut sizes: Vec<f64> = s.blocks.iter().map(|b| b.1 as f64).collect();
        println!(
            "block frames: min {} median {} max {}",
            sizes.iter().cloned().fold(f64::MAX, f64::min),
            median(&mut sizes),
            sizes.iter().cloned().fold(0.0, f64::max)
        );
        // Jitter: how far each block starts from where the previous one ended.
        let gaps: Vec<f64> =
            s.blocks.windows(2).map(|w| (w[1].0 - w[0].0) as f64 - w[0].1 as f64 * 1e9 / RATE as f64).collect();
        let worst = gaps.iter().fold(0.0f64, |m, g| m.max(g.abs()));
        let mut abs: Vec<f64> = gaps.iter().map(|g| g.abs()).collect();
        println!(
            "timestamp jitter vs. contiguous: median |{:.3}| ms, max |{:.3}| ms",
            median(&mut abs) / MS,
            worst / MS
        );
        // Age: now() at the read minus the end of the block; must be small and positive.
        let mut age: Vec<f64> =
            s.blocks.iter().map(|&(t, n, r)| (r - t) as f64 / MS - n as f64 * 1e3 / RATE as f64).collect();
        let (lo, hi) = (age.iter().cloned().fold(f64::MAX, f64::min), age.iter().cloned().fold(f64::MIN, f64::max));
        println!("age of block end at read: median {:.2} ms, min {lo:.2} ms, max {hi:.2} ms", median(&mut age));
        // Drift: slope of the sample clock against the host timestamps, by least squares.
        let (mut frames, mut points) = (0usize, Vec::new());
        for &(t, n, _) in &s.blocks {
            points.push(((t - s.blocks[0].0) as f64, frames as f64 * 1e9 / RATE as f64));
            frames += n;
        }
        let k = points.len() as f64;
        let (mx, my) = (points.iter().map(|p| p.0).sum::<f64>() / k, points.iter().map(|p| p.1).sum::<f64>() / k);
        let slope = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>()
            / points.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>();
        println!("sample clock vs now(): {:+.0} ppm over {:.1} s", (slope - 1.0) * 1e6, mx * 2.0 / 1e9);
        let rms = (s.squares / s.samples as f64).sqrt();
        println!("level: peak {:.1} dBFS, rms {:.1} dBFS", 20.0 * (s.peak as f64).log10(), 20.0 * rms.log10());
    }

    /// Goertzel power of `x` at `hz`.
    fn goertzel(x: &[f32], hz: f64) -> f64 {
        let c = 2.0 * (std::f64::consts::TAU * hz / RATE as f64).cos();
        let (mut a, mut b) = (0.0, 0.0);
        for &s in x {
            (a, b) = (s as f64 + c * a - b, a);
        }
        a * a + b * b - c * a * b
    }

    fn check_tone(s: &Stats, tone_at: i64, audible: i64) {
        let Some(blocks) = &s.keep else { return };
        let onset = blocks.iter().find_map(|(start, left)| {
            let i = left.iter().position(|x| x.abs() > TONE_LEVEL / 10.0)?;
            Some(start + (i as f64 * 1e9 / RATE as f64) as i64)
        });
        let Some(onset) = onset else {
            println!("\n== tone: nothing came back through loopback (no output device playing?)");
            return;
        };
        println!(
            "\n== tone: first block of loopback starts {:.1} ms after the render stream started",
            (blocks[0].0 - tone_at) as f64 / MS
        );
        println!("tone onset in loopback: {:+.1} ms after the render Start() call", (onset - tone_at) as f64 / MS);
        println!(
            "tone onset in loopback: {:+.1} ms after the render clock says frame 0 is heard",
            (onset - audible) as f64 / MS
        );
        // Analyse the part well after the onset, where the tone is steady.
        let steady: Vec<f32> = blocks
            .iter()
            .filter(|(t, _)| *t > onset + 500_000_000)
            .flat_map(|(_, left)| left.iter().copied())
            .collect();
        let best = (0..800)
            .map(|i| TONE_HZ - 20.0 + i as f64 * 0.05)
            .max_by(|a, b| goertzel(&steady, *a).total_cmp(&goertzel(&steady, *b)))
            .unwrap();
        let amplitude = 2.0 * goertzel(&steady, best).sqrt() / steady.len() as f64;
        println!("tone frequency: {best:.2} Hz (played {TONE_HZ} Hz), amplitude {amplitude:.3} (played {TONE_LEVEL})");
    }

    /// Plays the tone on the default output until `stop`; reports the host time of Start(), and
    /// stores in `audible` the host time at which the render clock says the first frame is heard.
    fn play_tone(stop: &AtomicBool, started: mpsc::Sender<i64>, audible: &AtomicI64) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).unwrap();
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).unwrap();
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None).unwrap();
            let size = client.GetBufferSize().unwrap();
            let render: IAudioRenderClient = client.GetService().unwrap();
            let mut n = 0u64;
            let mut fill = |frames: u32| {
                let data = render.GetBuffer(frames).unwrap().cast::<f32>();
                for i in 0..frames as usize {
                    let s = TONE_LEVEL * (std::f64::consts::TAU * TONE_HZ * n as f64 / RATE as f64).sin() as f32;
                    ptr::write_unaligned(data.add(i * 2), s);
                    ptr::write_unaligned(data.add(i * 2 + 1), s);
                    n += 1;
                }
                render.ReleaseBuffer(frames, 0).unwrap();
            };
            fill(size);
            let _ = started.send(now());
            client.Start().unwrap();
            let clock: IAudioClock = client.GetService().unwrap();
            thread::sleep(Duration::from_millis(100));
            let (mut position, mut qpc) = (0, 0);
            clock.GetPosition(&mut position, Some(&mut qpc)).unwrap();
            let heard = position as f64 / clock.GetFrequency().unwrap() as f64;
            audible.store(qpc as i64 * 100 - (heard * 1e9) as i64, Relaxed);
            while !stop.load(Relaxed) {
                thread::sleep(Duration::from_millis(5));
                fill(size - client.GetCurrentPadding().unwrap());
            }
            let _ = client.Stop();
        }
    }
}
