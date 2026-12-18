//! Capture through the PulseAudio protocol, which PipeWire speaks too: microphones, and the monitor of
//! the default output as system audio.

use super::now;
use crate::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE},
    platform::Device,
    timeline::SECOND,
};
use cpal::{
    BufferSize, HostId, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// A device block is 10 ms, the period the session polls at.
const BLOCK: u32 = RATE / 100;
/// How often a capture of the default device checks that it is still the default.
const CHECK: Duration = Duration::from_secs(1);
/// Blocks that arrive late are still contiguous samples, so only an offset this large, as after a
/// stall of the whole system, starts a new run.
const GAP: i64 = SECOND / 2;
const MONITOR: &str = ".monitor";

fn host() -> Result<cpal::Host> {
    cpal::host_from_id(HostId::PulseAudio).map_err(|e| to_error(&e, "audio device", "Opening the sound server"))
}

fn id(device: &impl DeviceTrait) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

pub fn microphones() -> Result<Vec<Device>> {
    let host = host()?;
    let default = host.default_input_device().as_ref().and_then(id);
    let devices = host.input_devices().map_err(|e| to_error(&e, "microphone", "Listing microphones"))?;
    let mut list: Vec<Device> = devices
        .filter_map(|d| Some(Device { id: id(&d)?, name: d.description().ok()?.name().to_owned() }))
        // The monitors of outputs are system audio, not microphones.
        .filter(|d| !d.id.ends_with(MONITOR))
        .collect();
    if let Some(i) = list.iter().position(|d| Some(&d.id) == default.as_ref()) {
        list[..=i].rotate_right(1);
    }
    Ok(list)
}

/// An empty `id` is the default microphone, which the capture then follows.
pub fn open_microphone(id: &str, _reduce_echo: bool) -> Result<Box<dyn AudioInput>> {
    Capture::open(Pick::Microphone(id.to_owned())).map(|c| Box::new(c) as _)
}

/// Everything the default output plays: its monitor source. Follows the default output.
pub fn open_system_audio() -> Result<Box<dyn AudioInput>> {
    Capture::open(Pick::Monitor).map(|c| Box::new(c) as _)
}

enum Pick {
    Microphone(String),
    Monitor,
}

impl Pick {
    fn what(&self) -> &'static str {
        match self {
            Self::Microphone(_) => "microphone",
            Self::Monitor => "audio device",
        }
    }

    /// The source to record, and the default device it was derived from, if it must follow that.
    fn source(&self, host: &cpal::Host) -> Result<(cpal::Device, Option<String>)> {
        let lost = || Error::DeviceLost(self.what());
        match self {
            Self::Microphone(wanted) if !wanted.is_empty() => {
                let device = host.input_devices().ok().and_then(|mut d| d.find(|d| id(d).as_deref() == Some(wanted)));
                Ok((device.ok_or_else(lost)?, None))
            }
            Self::Microphone(_) => {
                let device = host.default_input_device().ok_or_else(lost)?;
                let default = id(&device);
                Ok((device, default))
            }
            Self::Monitor => {
                let sink = host.default_output_device().as_ref().and_then(id).ok_or_else(lost)?;
                let monitor = format!("{sink}{MONITOR}");
                let device = host.input_devices().ok().and_then(|mut d| d.find(|d| id(d).as_ref() == Some(&monitor)));
                Ok((device.ok_or_else(lost)?, Some(sink)))
            }
        }
    }

    /// The default device now, to compare with the one a capture was opened on.
    fn current(&self, host: &cpal::Host) -> Option<String> {
        match self {
            Self::Microphone(_) => host.default_input_device().as_ref().and_then(id),
            Self::Monitor => host.default_output_device().as_ref().and_then(id),
        }
    }
}

/// What the stream thread hands to the reader.
#[derive(Default)]
struct Queue {
    blocks: Vec<(i64, Vec<f32>)>,
    failure: Option<Error>,
}

struct Capture {
    queue: Arc<Mutex<Queue>>,
    /// Closing it ends the stream thread, which owns the cpal stream: that type is not `Send`.
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    fn open(pick: Pick) -> Result<Self> {
        let queue = Arc::new(Mutex::new(Queue::default()));
        let (stop, stopped) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let thread = {
            let queue = queue.clone();
            thread::Builder::new()
                .name("opr-audio-capture".into())
                .spawn(move || run(&pick, &queue, &ready, &stopped))?
        };
        match started.recv() {
            Ok(Ok(())) => Ok(Self { queue, stop: Some(stop), thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::platform("Opening the audio device", "the capture thread ended")),
        }
    }
}

/// Opens the stream and keeps it alive until `stopped` closes, watching the default device.
fn run(pick: &Pick, queue: &Arc<Mutex<Queue>>, ready: &Sender<Result<()>>, stopped: &mpsc::Receiver<()>) {
    let opened = host().and_then(|host| Ok((stream(pick, &host, queue)?, host)));
    let (stream, host) = match opened {
        Ok((stream, host)) => (stream, host),
        Err(e) => return drop(ready.send(Err(e))),
    };
    let (_stream, followed) = stream;
    let _ = ready.send(Ok(()));
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(CHECK) {
        // Plugging in headphones changes the default device without invalidating the old one,
        // so the capture would go on recording the wrong device. Reports it as lost instead.
        if followed.is_some() && pick.current(&host) != followed {
            fail(queue, Error::DeviceLost(pick.what()));
        }
    }
}

fn stream(pick: &Pick, host: &cpal::Host, queue: &Arc<Mutex<Queue>>) -> Result<(cpal::Stream, Option<String>)> {
    let what = pick.what();
    let (device, followed) = pick.source(host)?;
    // The server converts whatever the device runs at, so the engine needs no resampler.
    let config = StreamConfig { channels: CHANNELS as u16, sample_rate: RATE, buffer_size: BufferSize::Fixed(BLOCK) };
    let (blocks, errors) = (queue.clone(), queue.clone());
    let mut next = None;
    let data = move |samples: &[f32], _: &cpal::InputCallbackInfo| {
        // The server delivers a block when it is complete, so its first sample is one block old.
        // The latency in the callback info is not used: it swings by 100 ms between callbacks.
        let frames = samples.len() / CHANNELS;
        let measured = now() - frames as i64 * SECOND / i64::from(RATE);
        let start = block_start(&mut next, measured, frames);
        blocks.lock().unwrap_or_else(PoisonError::into_inner).blocks.push((start, samples.to_vec()));
    };
    let error = move |e: cpal::Error| fail(&errors, to_error(&e, what, "Reading audio"));
    let stream = device
        .build_input_stream(config, data, error, Some(Duration::from_secs(2)))
        .map_err(|e| to_error(&e, what, "Opening the audio device"))?;
    stream.play().map_err(|e| to_error(&e, what, "Opening the audio device"))?;
    Ok((stream, followed))
}

/// The start of a block of `frames`, given the host time `measured` for it. Blocks are placed
/// back to back and the placement follows the measurements slowly: callbacks jitter by milliseconds,
/// which the mixer would otherwise stretch into audible wobble, while a drifting device clock moves
/// the measurements steadily and so still pulls the placement along.
fn block_start(next: &mut Option<i64>, measured: i64, frames: usize) -> i64 {
    let start = match *next {
        Some(expected) if (measured - expected).abs() < GAP => expected + (measured - expected) / 32,
        _ => measured,
    };
    *next = Some(start + frames as i64 * SECOND / i64::from(RATE));
    start
}

fn fail(queue: &Mutex<Queue>, e: Error) {
    queue.lock().unwrap_or_else(PoisonError::into_inner).failure.get_or_insert(e);
}

fn to_error(e: &cpal::Error, what: &'static str, context: &'static str) -> Error {
    use cpal::ErrorKind::*;
    match e.kind() {
        PermissionDenied if what == "microphone" => Error::PermissionDenied(what),
        DeviceNotAvailable | StreamInvalidated | DeviceBusy => Error::DeviceLost(what),
        HostUnavailable => Error::Unsupported("no PulseAudio or PipeWire sound server is running".into()),
        _ => Error::platform(context, e),
    }
}

impl AudioInput for Capture {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for (start, block) in queue.blocks.drain(..) {
            lend(start, &block);
        }
        queue.failure.take().map_or(Ok(()), Err)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// Plays a 440 Hz sine of amplitude 0.25 to the default output until the stream is dropped.
    fn play_tone() -> cpal::Stream {
        let host = host().unwrap();
        let device = host.default_output_device().expect("a default output");
        let config = StreamConfig { channels: 2, sample_rate: RATE, buffer_size: BufferSize::Default };
        let mut n = 0_u64;
        let fill = move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            for frame in out.as_chunks_mut::<2>().0 {
                frame.fill(0.25 * (TAU * 440.0 * n as f32 / RATE as f32).sin());
                n += 1;
            }
        };
        let stream = device.build_output_stream(config, fill, |e| panic!("{e}"), None).unwrap();
        stream.play().unwrap();
        stream
    }

    /// Reads `ms` milliseconds the way the session does, one poll every 10 ms.
    fn record(input: &mut dyn AudioInput, ms: i64) -> (i64, Vec<(i64, usize)>, Vec<f32>) {
        let begin = now();
        let (mut blocks, mut left) = (Vec::new(), Vec::new());
        while now() - begin < ms * 1_000_000 {
            thread::sleep(Duration::from_millis(10));
            input
                .read(&mut |start, samples| {
                    assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
                    blocks.push((start, samples.len() / CHANNELS));
                    left.extend(samples.iter().step_by(CHANNELS));
                })
                .unwrap();
        }
        (begin, blocks, left)
    }

    /// Needs a sound server whose default output may be played to, so it is opt-in:
    /// `OPR_TEST_TONE=1`. Without a server it skips.
    #[test]
    fn system_audio_hears_the_tone_played_to_the_default_output() {
        if std::env::var_os("OPR_TEST_TONE").is_none() {
            return eprintln!("skipped: set OPR_TEST_TONE=1 to play a test tone");
        }
        let mut input = match open_system_audio() {
            Err(Error::Unsupported(why)) => return eprintln!("skipped: {why}"),
            other => other.unwrap(),
        };
        let opened = now();
        let tone = play_tone();
        let (_, blocks, left) = record(&mut *input, 1500);
        drop(tone);
        let recorded = blocks.iter().map(|b| b.1 as i64).sum::<i64>() * SECOND / i64::from(RATE);
        // The stream was started a little before `open` returned.
        assert!(
            (recorded - (now() - opened)).abs() < SECOND * 2 / 5,
            "{recorded} ns recorded of {} ns",
            now() - opened
        );
        // Stamps lie within the recording, and each block starts where the previous one ended.
        assert!(blocks[0].0 >= opened - SECOND / 2 && blocks.last().unwrap().0 <= now());
        for w in blocks.windows(2) {
            let end = w[0].0 + w[0].1 as i64 * SECOND / i64::from(RATE);
            assert!((w[1].0 - end).abs() < 20_000_000, "gap of {} ns", w[1].0 - end);
        }
        // The last second holds the tone: the right level and pitch.
        let last = &left[left.len() - RATE as usize..];
        let rms = (last.iter().map(|s| s * s).sum::<f32>() / last.len() as f32).sqrt();
        let crossings = last.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((rms - 0.25 / 2_f32.sqrt()).abs() < 0.02, "rms {rms}");
        // Playback on a busy machine drops a few periods, so the pitch is checked loosely.
        assert!((400..=480).contains(&crossings), "{crossings} Hz");
    }

    #[test]
    fn microphones_exclude_monitors_and_open_by_listed_id() {
        let list = match microphones() {
            Err(Error::Unsupported(why)) => return eprintln!("skipped: {why}"),
            other => other.unwrap(),
        };
        assert!(list.iter().all(|d| !d.id.ends_with(MONITOR) && !d.name.is_empty()), "{list:?}");
        if let Some(first) = list.first() {
            let mut mic = open_microphone(&first.id, false).unwrap();
            record(&mut *mic, 200);
        }
        assert!(matches!(open_microphone("pulseaudio:no-such-source", false), Err(Error::DeviceLost("microphone"))));
    }

    #[test]
    fn errors_are_classified() {
        let kind = |k: cpal::ErrorKind, what| to_error(&cpal::Error::new(k), what, "x");
        assert!(matches!(kind(cpal::ErrorKind::PermissionDenied, "microphone"), Error::PermissionDenied("microphone")));
        assert!(matches!(kind(cpal::ErrorKind::DeviceNotAvailable, "microphone"), Error::DeviceLost("microphone")));
        assert!(matches!(kind(cpal::ErrorKind::PermissionDenied, "audio device"), Error::Platform { .. }));
        assert!(matches!(kind(cpal::ErrorKind::HostUnavailable, "audio device"), Error::Unsupported(_)));
    }

    #[test]
    fn jittery_callbacks_become_even_blocks_that_follow_a_drifting_clock() {
        let (mut next, frames) = (None, 480);
        let (mut max_step_error, mut last) = (0_i64, None::<i64>);
        // The device clock runs 300 ppm fast and callbacks jitter by up to 4 ms.
        for k in 0..6000_i64 {
            let jitter = (k * 7919 % 9 - 4) * 1_000_000;
            let measured = (k as f64 * 10_000_000.0 / 1.0003) as i64 + jitter;
            let start = block_start(&mut next, measured, frames);
            if let Some(previous) = last {
                max_step_error = max_step_error.max((start - previous - 10_000_000_i64).abs());
            }
            last = Some(start);
        }
        // Without the filter consecutive blocks would be up to 8 ms off their 10 ms spacing.
        assert!(max_step_error < 300_000, "{max_step_error} ns");
        // After 60 s the placement has followed the clock to within the jitter.
        let end = last.unwrap();
        let ideal = (5999.0 * 10_000_000.0 / 1.0003) as i64;
        assert!((end - ideal).abs() < 5_000_000, "{} ns", end - ideal);
    }
}
