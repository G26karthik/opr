//! Audio contracts and the mixer. Everything is 48 kHz interleaved stereo f32.

use crate::{Result, platform::Quality, timeline::SECOND};
use std::collections::VecDeque;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Sample frames per AAC packet.
pub const AAC_FRAME: usize = 1024;
/// Sample frames per Opus packet (20 ms).
pub const OPUS_FRAME: usize = 960;

/// What the sound track holds. The packets of one codec all have the same length in sample frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Aac,
    Opus,
}

impl Codec {
    /// Sample frames per packet.
    pub fn frame(self) -> usize {
        match self {
            Codec::Aac => AAC_FRAME,
            Codec::Opus => OPUS_FRAME,
        }
    }
}

/// The body of the `dOps` box: the Opus identification header without its magic, with the
/// integers big-endian (opus-codec.org/docs/opus_in_isobmff.html). `pre_skip` is the encoder delay.
pub fn opus_config(channels: u8, pre_skip: u16, rate: u32) -> Vec<u8> {
    let mut o = vec![0, channels];
    o.extend(pre_skip.to_be_bytes());
    o.extend(rate.to_be_bytes());
    o.extend([0, 0, 0]); // output gain 0 dB, channel mapping family 0 (mono or stereo)
    o
}

/// The explicit sound bitrates, bits per second for the stereo track. The Windows AAC encoder takes exactly
/// 96, 128, 160 and 192 kbit/s (12000 to 24000 bytes per second in steps of 4000); the macOS AAC and the Opus encoders take all of them.
pub const BITRATES: [u32; 4] = [96_000, 128_000, 160_000, 192_000];

/// The rate that carries a microphone alone: speech is mono (the microphone is on both channels), so
/// Opus holds it at 48 kbit/s. The Windows encoder takes nothing below 96.
// shortcut: macOS keeps 96 too; AAC-LC at 64 is untested there (no macOS CI job), lower it once a Mac run opens the encoder at 64.
pub const SPEECH_BITRATE: u32 = if cfg!(target_os = "linux") { 48_000 } else { 96_000 };

/// Bits per second of the stereo sound track: `explicit` snapped to the nearest of [`BITRATES`], or what the
/// quality follows. Without a choice, a recording of the microphone alone (`speech_only`) needs no more than
/// [`SPEECH_BITRATE`] unless the quality asks for High or Maximum.
pub fn bitrate(quality: Quality, explicit: Option<u32>, speech_only: bool) -> u32 {
    match explicit {
        Some(bps) => *BITRATES.iter().min_by_key(|b| b.abs_diff(bps)).unwrap(),
        None => match quality {
            Quality::Compact => 96_000,
            Quality::Automatic | Quality::Custom(_) => 128_000,
            Quality::High => 160_000,
            Quality::Maximum => 192_000,
        }
        .min(if speech_only && !matches!(quality, Quality::High | Quality::Maximum) {
            SPEECH_BITRATE
        } else {
            u32::MAX
        }),
    }
}

/// A running microphone or system-audio capture.
pub trait AudioInput: Send {
    /// Lends every block captured since the last call with the host time of its first sample.
    /// Never blocks. No blocks is normal: system audio delivers nothing while nothing plays.
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()>;
}

/// Named for AAC, the codec of Windows and macOS; the Linux one delivers Opus through the same trait.
pub trait AacEncoder {
    fn codec(&self) -> Codec {
        Codec::Aac
    }
    /// AudioSpecificConfig (Opus: the `dOps` body) and encoder delay in samples.
    fn config(&self) -> (Vec<u8>, u32);
    /// Takes exactly `codec().frame()` sample frames; emits zero or more raw packets.
    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()>;
    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()>;
}

/// Replaces packets that hold only silence. Constant-bitrate encoders spend as much on silence as
/// on music: 58 MB per hour while system audio is recorded and nothing plays.
pub struct Silence {
    /// Encoder delay in samples.
    priming: i64,
    codec: Codec,
    /// Whether each of the newest blocks was silent; the last one has number `blocks - 1`.
    recent: VecDeque<bool>,
    blocks: i64,
    packets: i64,
}

impl Silence {
    /// A stereo AAC-LC frame without any spectrum.
    const PACKET: [u8; 6] = [0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];
    const REMEMBERED: usize = 64;
    /// Three steps of 16-bit samples, -81 dBFS. Windows dithers an output that some program keeps open, also
    /// while nothing plays, with peaks of up to two steps.
    const INAUDIBLE: f32 = 3.0 / 32768.0;

    pub fn new(priming: u32, codec: Codec) -> Self {
        Self { priming: priming.into(), codec, recent: VecDeque::new(), blocks: 0, packets: 0 }
    }

    /// Notes a block on its way into the encoder.
    pub fn block(&mut self, pcm: &[f32]) {
        self.recent.push_back(pcm.iter().all(|s| s.abs() < Self::INAUDIBLE));
        self.blocks += 1;
        if self.recent.len() > Self::REMEMBERED {
            self.recent.pop_front();
        }
    }

    /// Passes a packet from the encoder on, or the silent one in its place.
    pub fn packet(&mut self, data: Vec<u8>) -> Vec<u8> {
        // shortcut: Opus packets pass unchanged, its variable bitrate makes silence cost a few bytes; swap in a silent packet if that proves too much.
        if self.codec == Codec::Opus {
            return data;
        }
        let frame = AAC_FRAME as i64;
        // The transform of packet n covers two frames; one more on each side stays untouched, so that
        // the encoder's neighbouring windows fit together.
        let start = (self.packets - 1) * frame - self.priming;
        self.packets += 1;
        let oldest = self.blocks - self.recent.len() as i64;
        let silent = |block: i64| match usize::try_from(block - oldest) {
            Ok(i) => self.recent.get(i).copied().unwrap_or(false),
            Err(_) => block < 0, // before the recording
        };
        let mut covered = start.div_euclid(frame)..=(start + 4 * frame - 1).div_euclid(frame);
        if covered.all(silent) { Self::PACKET.to_vec() } else { data }
    }
}

/// Places the blocks of several sources on the media timeline and sums them.
///
/// The media clock rules: gaps become silence, and a device clock that runs fast or slow is
/// corrected continuously by stretching blocks by at most one sample, so drift never builds up.
pub struct Mixer {
    sources: Vec<Source>,
    /// Position of the next frame `pull` returns.
    next: i64,
}

/// Blocks starting within this many frames (10 ms) of the expected position are appended; the
/// difference is absorbed one frame per block.
const SLIP: i64 = 480;
/// Differences up to this many frames are ignored.
const JITTER: i64 = 1;
/// Shorter blocks are appended unchanged: a one-frame stretch would change their pitch too much.
const MIN_STRETCH: usize = 64;
/// Longest buffered span per source. It also bounds the silence a timestamp can create.
const MAX_BUFFER: i64 = 5 * RATE as i64;
/// Where the soft limiter starts to act.
const KNEE: f32 = 0.8;
/// Frames (5 ms) over which a microphone fades when it is switched off or on.
const FADE: usize = RATE as usize / 200;

struct Source {
    /// Interleaved samples, starting at frame `start`.
    buf: VecDeque<f32>,
    start: i64,
}

impl Source {
    fn frames(&self) -> i64 {
        (self.buf.len() / CHANNELS) as i64
    }

    fn end(&self) -> i64 {
        self.start + self.frames()
    }

    /// Appends `block`, which starts at frame `pos`.
    fn append(&mut self, pos: i64, block: &[f32]) {
        let err = pos - self.end();
        if self.buf.is_empty() {
            self.start = pos;
            self.buf.extend(block);
        } else if err > SLIP {
            self.buf.extend(std::iter::repeat_n(0.0, err as usize * CHANNELS));
            self.buf.extend(block);
        } else if err < -SLIP {
            // The start of the block is already buffered.
            let skip = ((-err) as usize).min(block.len() / CHANNELS);
            self.buf.extend(&block[skip * CHANNELS..]);
        } else {
            let frames = block.len() / CHANNELS;
            if err.abs() <= JITTER || frames < MIN_STRETCH {
                self.buf.extend(block);
            } else {
                // The buffer lags (err > 0) or leads, so one frame more or fewer brings its end
                // towards the block's position.
                let len = if err > 0 { frames + 1 } else { frames - 1 };
                self.buf.extend(resample(block, len));
            }
        }
        let excess = self.buf.len().saturating_sub(MAX_BUFFER as usize * CHANNELS);
        self.buf.drain(..excess);
        self.start += (excess / CHANNELS) as i64;
    }

    /// Drops the frames before `pos`.
    fn drop_before(&mut self, pos: i64) {
        let n = (pos - self.start).clamp(0, self.frames());
        self.buf.drain(..n as usize * CHANNELS);
        self.start = (self.start + n).max(pos);
    }
}

impl Mixer {
    pub fn new(sources: usize) -> Self {
        let source = || Source { buf: VecDeque::new(), start: 0 };
        Self { sources: (0..sources).map(|_| source()).collect(), next: 0 }
    }

    /// `media_time` is the nanosecond position of the first sample of `block`.
    pub fn push(&mut self, source: usize, media_time: i64, block: &[f32]) {
        let block = &block[..block.len() / CHANNELS * CHANNELS];
        let pos = frame_at(media_time);
        if pos - self.next > MAX_BUFFER {
            return; // a broken timestamp; buffering it would silence the source until then
        }
        // Frames before the pulled position can no longer be heard.
        let late = (self.next - pos).clamp(0, (block.len() / CHANNELS) as i64) as usize;
        let samples: Vec<f32> = block[late * CHANNELS..].iter().map(|&x| if x.is_finite() { x } else { 0.0 }).collect();
        self.sources[source].append(pos + late as i64, &samples);
    }

    /// Fades out what a source has buffered last, so that it goes silent without a click.
    pub fn fade_out(&mut self, source: usize) {
        for (i, x) in self.sources[source].buf.iter_mut().rev().take(FADE * CHANNELS).enumerate() {
            *x *= (i / CHANNELS) as f32 / FADE as f32;
        }
    }

    /// Fills `out` with the next samples if they all lie before `until` (nanoseconds of media
    /// time), else returns false. The caller keeps `until` behind the clock by the latency it
    /// grants late blocks.
    pub fn pull(&mut self, until: i64, out: &mut [f32]) -> bool {
        let frames = (out.len() / CHANNELS) as i64;
        let next = self.next;
        let end = next + frames;
        if end > frame_at(until) {
            return false;
        }
        out.fill(0.0);
        let (out_frames, _) = out.as_chunks_mut::<CHANNELS>();
        for s in &mut self.sources {
            for (i, frame) in out_frames.iter_mut().enumerate() {
                let idx = next + i as i64 - s.start;
                if (0..s.frames()).contains(&idx) {
                    let k = idx as usize * CHANNELS;
                    for (c, y) in frame.iter_mut().enumerate() {
                        *y += s.buf[k + c];
                    }
                }
            }
            s.drop_before(end);
        }
        for x in out.iter_mut() {
            *x = limit(*x);
        }
        self.next = end;
        true
    }
}

/// Sample position of a media time in nanoseconds.
fn frame_at(media_time: i64) -> i64 {
    (media_time as i128 * RATE as i128 / 1_000_000_000) as i64
}

/// Linearly resamples interleaved `block` to `frames` frames, keeping its first and last frame.
fn resample(block: &[f32], frames: usize) -> Vec<f32> {
    let n = block.len() / CHANNELS;
    let mut out = Vec::with_capacity(frames * CHANNELS);
    for i in 0..frames {
        let t = i as f64 * (n - 1) as f64 / (frames - 1) as f64;
        let j = t as usize;
        let k = (j + 1).min(n - 1);
        let f = (t - j as f64) as f32;
        for c in 0..CHANNELS {
            let (a, b) = (block[j * CHANNELS + c], block[k * CHANNELS + c]);
            out.push(a + (b - a) * f);
        }
    }
    out
}

/// Blocks that arrive late are still contiguous samples, so only an offset this large, as after a
/// stall of the whole system, starts a new run.
const GAP: i64 = SECOND / 2;

/// The start of a block of `frames`, given the host time `measured` for it. Blocks are placed
/// back to back and the placement follows the measurements slowly (1/32 of the offset per block):
/// the stamps of a capture API jitter by milliseconds under load, which the mixer would otherwise
/// stretch into audible wobble, while a drifting device clock moves the measurements steadily and
/// so still pulls the placement along. `next` is where the previous block ended; `None` or an
/// offset of `GAP` takes the measurement as it is.
pub fn block_start(next: &mut Option<i64>, measured: i64, frames: usize) -> i64 {
    let start = match *next {
        Some(expected) if (measured - expected).abs() < GAP => expected + (measured - expected) / 32,
        _ => measured,
    };
    *next = Some(start + frames as i64 * SECOND / i64::from(RATE));
    start
}

/// Places blocks that a capture can only stamp on delivery (PulseAudio). A stall delivers what is left of its backlog
/// at once and drops the rest, so a single late stamp does not say which happened: blocks continue back to back
/// until the stamps have stayed late for a tenth of a second, and then the smallest lateness was a gap.
#[derive(Default)]
pub struct Arrivals {
    next: Option<i64>,
    /// While stamps are late: when the first of them was made, and the smallest lateness since.
    late: Option<(i64, i64)>,
}

impl Arrivals {
    /// The start of a block of `frames`, given the host time `measured` for it.
    pub fn start(&mut self, measured: i64, frames: usize) -> i64 {
        const LATE: i64 = SECOND * 3 / 100;
        let Some(expected) = self.next.filter(|&e| measured - e > LATE) else {
            self.late = None;
            return block_start(&mut self.next, measured, frames);
        };
        let late = measured - expected;
        let (since, least) = self.late.map_or((measured, late), |(since, least)| (since, least.min(late)));
        let gap = if measured - since >= SECOND / 10 { least } else { 0 };
        self.late = (gap == 0).then_some((since, least));
        let start = expected + gap;
        self.next = Some(start + frames as i64 * SECOND / i64::from(RATE));
        start
    }
}

/// `block` with its first frames faded in, for a microphone that was switched on.
pub fn fade_in(block: &[f32]) -> Vec<f32> {
    block.iter().enumerate().map(|(i, x)| x * ((i / CHANNELS) as f32 / FADE as f32).min(1.0)).collect()
}

/// Identity up to `KNEE`; above it the magnitude approaches 1.0 with a matching slope.
fn limit(x: f32) -> f32 {
    let m = x.abs();
    if m <= KNEE {
        return x;
    }
    let u = (m - KNEE) / (1.0 - KNEE);
    (KNEE + (1.0 - KNEE) * u / (1.0 + u)).copysign(x)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::{f64::consts::TAU, io::Write, process::Command};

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

    #[test]
    fn explicit_bitrates_snap_to_what_every_encoder_takes_and_quality_is_the_default() {
        assert_eq!(bitrate(Quality::Automatic, None, false), 128_000);
        assert_eq!(bitrate(Quality::Maximum, None, false), 192_000);
        assert_eq!(bitrate(Quality::Compact, Some(192_000), false), 192_000);
        assert_eq!(bitrate(Quality::High, Some(100_000), false), 96_000);
        assert_eq!(bitrate(Quality::High, Some(1_000_000), false), 192_000);
        // A microphone alone: the speech rate for the automatic choice, never an explicit or a High/Maximum one.
        assert_eq!(bitrate(Quality::Automatic, None, true), SPEECH_BITRATE);
        assert_eq!(bitrate(Quality::Compact, None, true), SPEECH_BITRATE.min(96_000));
        assert_eq!(bitrate(Quality::High, None, true), 160_000);
        assert_eq!(bitrate(Quality::Automatic, Some(192_000), true), 192_000);
        assert!(BITRATES.contains(&SPEECH_BITRATE) || !cfg!(windows), "the Windows encoder takes only BITRATES");
        assert!(BITRATES.iter().all(|b| b % 32_000 == 0), "whole 4000 bytes per second steps for the Windows encoder");
    }

    const CHIRP: usize = 4096;
    const BLOCKS: usize = 48;

    fn chirp() -> Vec<f32> {
        (0..CHIRP)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                0.5 * (std::f32::consts::TAU * (500.0 * t + 0.5 * 40_000.0 * t * t)).sin()
            })
            .collect()
    }

    /// Wraps raw AAC-LC 48 kHz stereo packets in ADTS so that ffmpeg can decode them.
    fn adts(packets: &[Vec<u8>]) -> Vec<u8> {
        let mut file = Vec::new();
        for p in packets {
            let n = p.len() + 7;
            file.extend([0xFF, 0xF1, 0x4C, 0x80 | (n >> 11) as u8, (n >> 3) as u8, (n << 5) as u8 | 0x1F, 0xFC]);
            file.extend(p);
        }
        file
    }

    /// Encodes a chirp at the start and one at the end, decodes with ffmpeg, and checks that both come
    /// back intact, exactly `priming` samples late, and that the silence between them costs nothing.
    pub fn check_encoder(encoder: Box<dyn AacEncoder>) {
        let Some(ffmpeg) = crate::testing::tool("ffmpeg") else {
            eprintln!("skipped: no ffmpeg to decode with");
            return;
        };
        assert_eq!(encoder.config().0, [0x11, 0x90], "AAC-LC, 48 kHz, stereo");
        check_decoded(encoder, |packets| {
            let path = std::env::temp_dir().join(format!("opr-aac-{}.aac", std::process::id()));
            std::fs::File::create(&path).unwrap().write_all(&adts(packets)).unwrap();
            let decoded = Command::new(ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-f", "f32le", "-"])
                .output()
                .unwrap();
            std::fs::remove_file(&path).unwrap();
            assert!(decoded.stderr.is_empty(), "{}", String::from_utf8_lossy(&decoded.stderr));
            decoded.stdout.as_chunks::<8>().0.iter().map(|f| f32::from_le_bytes([f[0], f[1], f[2], f[3]])).collect()
        });
    }

    /// The test of `check_encoder`, with the decoder left to the caller: it returns the left channel.
    pub fn check_decoded(mut encoder: Box<dyn AacEncoder>, decode: impl FnOnce(&[Vec<u8>]) -> Vec<f32>) {
        let codec = encoder.codec();
        let frame = codec.frame();
        let (_, priming) = encoder.config();
        // The first and the last stretch of the stream are where encoders lose samples.
        let at_positions = [0, BLOCKS * frame - CHIRP];

        let reference = chirp();
        let mut signal = vec![0.0; BLOCKS * frame * CHANNELS];
        for at in at_positions {
            for (i, &x) in reference.iter().enumerate() {
                signal[(at + i) * CHANNELS] = x;
            }
        }
        let mut packets = Vec::new();
        let mut silence = Silence::new(priming, codec);
        let mut done = 0;
        let mut silent = 0;
        for block in signal.chunks(frame * CHANNELS) {
            silence.block(block);
            encoder.encode(block, &mut packets).unwrap();
            for packet in &mut packets[done..] {
                *packet = silence.packet(std::mem::take(packet));
                silent += (packet.len() == 6) as usize;
            }
            done = packets.len();
        }
        encoder.finish(&mut packets).unwrap();
        // The silence between the chirps costs nothing, and replacing it does not harm them.
        assert!(codec == Codec::Opus || silent > BLOCKS - 20, "{silent}");
        assert!(packets.len() > BLOCKS && packets.iter().all(|p| !p.is_empty() && p.len() < 1500), "{}", packets.len());

        let left = decode(&packets);
        let energy: f32 = reference.iter().map(|x| x * x).sum();
        for at in at_positions {
            let score = |lag: usize| -> f32 { reference.iter().zip(&left[lag..]).map(|(a, b)| a * b).sum() };
            let lag = (at.saturating_sub(100)..at + 3000).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
            assert_eq!(lag - at, priming as usize, "chirp at {at}");
            assert!(score(lag) > 0.9 * energy, "chirp at {at} is damaged: {} of {energy}", score(lag));
        }
    }

    #[test]
    fn the_dither_of_a_sound_card_is_silence_and_a_whisper_is_not() {
        let packet = |level: f32| {
            let mut silence = Silence::new(0, Codec::Aac);
            let noise: Vec<f32> = (0..AAC_FRAME * CHANNELS).map(|i| [level, -level, 0.0][i % 3]).collect();
            (0..8).for_each(|_| silence.block(&noise));
            (0..4).map(|_| silence.packet(vec![0; 300]).len()).last()
        };
        // Measured on a laptop whose output was open and played nothing: peaks of 1.6 steps of 16 bits.
        assert_eq!(packet(2.0 / 32768.0), Some(6));
        assert_eq!(packet(10f32.powf(-60.0 / 20.0)), Some(300));
    }

    /// Media time of frame `frame`, rounded up so that `frame_at` maps it back to `frame`.
    fn ns(frame: i64) -> i64 {
        (frame * 1_000_000_000 + RATE as i64 - 1) / RATE as i64
    }

    /// Interleaved 100 Hz sine at amplitude 0.5, `frames` long, starting at media time `t` (ns).
    /// The samples come at `rate` per second, which differs from the nominal rate for a drifting device.
    fn tone(t: i64, frames: usize, rate: f64) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = t as f64 / 1e9 + i as f64 / rate;
                let v = (0.5 * (TAU * 100.0 * s).sin()) as f32;
                [v; CHANNELS]
            })
            .collect()
    }

    /// The tone at frame `q` of the timeline.
    fn ideal(q: i64) -> f64 {
        0.5 * (TAU * 100.0 * q as f64 / RATE as f64).sin()
    }

    #[test]
    fn contiguous_blocks_pass_bit_exact_at_unity_gain() {
        let blocks: Vec<Vec<f32>> = (0..100).map(|k| tone(ns(480 * k), 480, RATE as f64)).collect();
        let mut m = Mixer::new(1);
        for (k, block) in blocks.iter().enumerate() {
            m.push(0, ns(480 * k as i64), block);
        }
        let mut out = vec![0.0_f32; 48_000 * CHANNELS];
        assert!(m.pull(ns(48_000), &mut out));
        assert!(out == blocks.concat());
    }

    #[test]
    fn gap_is_silence_of_exact_length_at_the_right_position() {
        let mut m = Mixer::new(1);
        m.push(0, ns(0), &[0.5; 480 * CHANNELS]);
        m.push(0, ns(2480), &[0.25; 480 * CHANNELS]);
        let mut out = [9.0_f32; 2960 * CHANNELS];
        assert!(m.pull(ns(2960), &mut out));
        assert!(out[..480 * CHANNELS].iter().all(|&x| x == 0.5));
        assert!(out[480 * CHANNELS..2480 * CHANNELS].iter().all(|&x| x == 0.0));
        assert!(out[2480 * CHANNELS..].iter().all(|&x| x == 0.25));
    }

    #[test]
    fn drift_of_200_ppm_keeps_alignment_and_sample_count() {
        const TICKS: i64 = 6_000; // one minute of 10 ms host ticks; uncorrected drift would reach 12 ms
        for ppm in [200.0, -200.0] {
            // The device delivers 480 frames per block at its own rate, so its timestamps drift
            // against the host clock that paces the pulls.
            let device_rate = RATE as f64 * (1.0 + ppm * 1e-6);
            let stamp = |k: i64| (k as f64 * 480.0 * 1e9 / device_rate).round() as i64;
            let mut m = Mixer::new(1);
            let mut chunk = [0.0_f32; 480 * CHANNELS];
            let (mut block, mut frames, mut max_err) = (0_i64, 0_i64, 0.0_f64);
            for tick in 0..TICKS {
                let now = tick * 10_000_000;
                while stamp(block) <= now {
                    let t = stamp(block);
                    m.push(0, t, &tone(t, 480, device_rate));
                    block += 1;
                }
                // Pulls trail the host clock by 20 ms, the latency grant for late blocks.
                while m.pull(now - 20_000_000, &mut chunk) {
                    for f in chunk.chunks(CHANNELS) {
                        max_err = max_err.max((f[0] as f64 - ideal(frames)).abs());
                        frames += 1;
                    }
                }
            }
            assert_eq!(frames, 480 * (TICKS - 3));
            // An error of 1 ms in this tone reaches 0.5 * TAU * 100 * 1e-3.
            assert!(max_err < 0.5 * TAU * 100.0 * 1e-3, "{ppm} ppm: max error {max_err}");
        }
    }

    #[test]
    fn overlap_beyond_tolerance_drops_the_start_of_the_block() {
        let mut m = Mixer::new(1);
        m.push(0, ns(0), &[0.1; 1000 * CHANNELS]);
        m.push(0, ns(500), &[0.3; 1000 * CHANNELS]);
        let mut out = [0.0_f32; 1500 * CHANNELS];
        assert!(m.pull(ns(1500), &mut out));
        assert!(out[..1000 * CHANNELS].iter().all(|&x| x == 0.1));
        assert!(out[1000 * CHANNELS..].iter().all(|&x| x == 0.3));
    }

    #[test]
    fn sources_sum_and_non_finite_samples_become_silence() {
        let mut m = Mixer::new(2);
        m.push(0, ns(0), &[0.25; 2 * CHANNELS]);
        m.push(1, ns(0), &[0.125, 0.125, f32::NAN, f32::INFINITY]);
        let mut out = [0.0_f32; 2 * CHANNELS];
        assert!(m.pull(ns(2), &mut out));
        assert_eq!(out, [0.375, 0.375, 0.25, 0.25]);
    }

    #[test]
    fn late_samples_are_trimmed() {
        let mut m = Mixer::new(1);
        let mut silence = [0.0_f32; 1000 * CHANNELS];
        assert!(m.pull(ns(1000), &mut silence)); // the cursor is now at frame 1000
        m.push(0, ns(0), &[0.5; 500 * CHANNELS]); // entirely late
        let ramp: Vec<f32> = (0..500).flat_map(|i| [i as f32 * 1e-3; CHANNELS]).collect();
        m.push(0, ns(800), &ramp); // its first 200 frames are late
        let mut out = [0.0_f32; 300 * CHANNELS];
        assert!(m.pull(ns(1300), &mut out));
        let expected: Vec<f32> = (200..500).flat_map(|i| [i as f32 * 1e-3; CHANNELS]).collect();
        assert_eq!(out.to_vec(), expected);
    }

    /// What a sound server does after a stall (measured: about 0.28 s of the backlog arrives at once, the rest is
    /// dropped): the backlog keeps its time, and what follows is placed after the loss, not at the stall's end.
    #[test]
    fn late_deliveries_are_placed_where_they_were_captured() {
        const B: i64 = SECOND / 100;
        // Stalled from 1 s for `stall` blocks, of which the first `kept` survive; `gap` blocks are lost without a stall.
        for (stall, kept, gap) in [(100, 28, 0), (49, 27, 0), (30, 30, 0), (3, 3, 0), (0, 0, 40)] {
            let mut arrivals = Arrivals::default();
            let mut misplaced = Vec::new();
            for k in 0..300_i64 {
                if (100 + kept..100 + stall).contains(&k) || (100..100 + gap).contains(&k) {
                    continue;
                }
                let arrived = if (100..100 + stall).contains(&k) { 100 + stall } else { k + 1 };
                let jitter = k * 7 % 5 * 1_000_000; // up to 4 ms
                let start = arrivals.start((arrived - 1) * B + jitter, 480);
                if (start - k * B).abs() > SECOND / 100 {
                    misplaced.push(k);
                }
            }
            // A loss shows only once the stamps have stayed late for a tenth of a second.
            assert!(misplaced.len() <= 11, "stall {stall}, kept {kept}, gap {gap}: {misplaced:?}");
            let settled = 100 + stall.max(gap) + 11;
            assert!(misplaced.iter().all(|&k| k <= settled), "stall {stall}, kept {kept}, gap {gap}: {misplaced:?}");
        }
    }

    #[test]
    fn far_future_and_oversized_blocks_are_bounded() {
        let mut m = Mixer::new(1);
        m.push(0, i64::MAX, &[0.5; 480 * CHANNELS]);
        m.push(0, 0, &[0.25; 480 * CHANNELS]); // the source still works
        let mut out = [1.0_f32; 480 * CHANNELS];
        assert!(m.pull(ns(480), &mut out));
        assert!(out.iter().all(|&x| x == 0.25));

        let mut m = Mixer::new(1);
        let long: Vec<f32> = (0..6 * RATE as usize).flat_map(|i| [i as f32; CHANNELS]).collect();
        m.push(0, 0, &long);
        assert_eq!(m.sources[0].buf.len(), MAX_BUFFER as usize * CHANNELS);
        assert_eq!(m.sources[0].buf[0], 48_000.0); // the oldest second is dropped
    }

    #[test]
    fn switching_a_microphone_fades_over_5_ms() {
        let mut m = Mixer::new(1);
        m.push(0, ns(0), &[0.5; 480 * CHANNELS]);
        m.fade_out(0);
        m.push(0, ns(1200), &fade_in(&[0.5; 480 * CHANNELS]));
        let mut out = [0.0_f32; 1680 * CHANNELS];
        assert!(m.pull(ns(1680), &mut out));
        let want = |i: usize| match i {
            0..240 => 0.5,
            240..480 => 0.5 * (479 - i) as f32 / 240.0,
            480..1200 => 0.0,
            1200..1440 => 0.5 * (i - 1200) as f32 / 240.0,
            _ => 0.5,
        };
        for (i, f) in out.chunks(CHANNELS).enumerate() {
            assert!((f[0] - want(i)).abs() < 1e-6 && f[0] == f[1], "frame {i}: {f:?} vs {}", want(i));
        }
    }

    #[test]
    fn limiter_is_transparent_below_the_knee_and_bounded_above() {
        assert_eq!(limit(0.5), 0.5);
        assert_eq!(limit(-0.8), -0.8);
        for x in [0.81, 1.0, 2.0, 1000.0] {
            let y = limit(x);
            assert!(0.8 < y && y < 1.0, "{x} -> {y}");
            assert_eq!(limit(-x), -y);
        }
    }
}
