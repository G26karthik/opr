//! Feature `test-devices`, never in a release: a synthetic camera and a microphone fed from a WAV file, so that the
//! whole application can be driven without the user's devices. A build with it cannot open a real camera, microphone or
//! system sound, nor even list them: nothing here calls the code that does, and that code refuses (guard.rs). The
//! same goes for the screen and for windows other than its own and the harness's.
//!
//! Both devices count from one epoch: the camera flashes and the microphone beeps at every full `PERIOD` of it.

use super::{Device, now};
use crate::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE},
    frame::{Image, PixelFormat, Yuv},
    video::{Camera, CameraFrame},
};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const CAMERA_ID: &str = "opr-test-camera";
const MICROPHONE_ID: &str = "opr-test-microphone";
const W: usize = 1280;
const H: usize = 720;
const FPS: i64 = 30;
const SECOND: i64 = 1_000_000_000;
/// Frames from one flash to the next, and frames a flash lasts.
const PERIOD: u64 = 60;
const FLASH: u64 = 3;
/// How far the background sways, to each side.
const SWAY: usize = 32;
/// Samples from one beep to the next, the same time as `PERIOD`, and samples a beep lasts.
const BEEP_EVERY: u64 = RATE as u64 * PERIOD / FPS as u64;
const BEEP: u64 = RATE as u64 / 20;

fn epoch() -> i64 {
    static EPOCH: OnceLock<i64> = OnceLock::new();
    // On a full period of the host clock, so that a window of another process can be painted in time with the beeps.
    *EPOCH.get_or_init(|| {
        let t = now();
        t - t.rem_euclid(SECOND * PERIOD as i64 / FPS)
    })
}

pub fn cameras() -> Result<Vec<Device>> {
    Ok(vec![Device { id: CAMERA_ID.into(), name: "OPR test camera".into() }])
}

pub fn microphones() -> Result<Vec<Device>> {
    Ok(vec![Device { id: MICROPHONE_ID.into(), name: "OPR test microphone".into() }])
}

pub fn open_camera(id: &str) -> Result<Arc<dyn Camera>> {
    if !id.is_empty() && id != CAMERA_ID {
        return Err(Error::DeviceLost("camera"));
    }
    epoch();
    let latency = std::env::var("OPR_TEST_CAMERA_LATENCY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok(Arc::new(TestCamera { scene: Scene::new(), latency: latency * (SECOND / 1000), last: Mutex::new(None) }))
}

pub fn open_microphone(id: &str, _reduce_echo: bool) -> Result<Box<dyn AudioInput>> {
    if !id.is_empty() && id != MICROPHONE_ID {
        return Err(Error::DeviceLost("microphone"));
    }
    let speech = match std::env::var_os("OPR_TEST_MICROPHONE_WAV") {
        Some(path) => wav(&std::fs::read(path)?)?,
        None => Vec::new(),
    };
    Ok(Box::new(Player::new(speech, true)))
}

/// Silence unless `OPR_TEST_SYSTEM_WAV` names a file to play.
pub fn open_system_audio() -> Result<Box<dyn AudioInput>> {
    let sound = std::env::var_os("OPR_TEST_SYSTEM_WAV").map(|path| wav(&std::fs::read(path)?)).transpose()?;
    Ok(Box::new(Player::new(sound.unwrap_or_default(), false)))
}

/// The application's still preview would photograph the real desktop. The scripts look for the last words in a binary
/// before they start it (liveproc.py): a build without them is not kept from the screen and other windows.
pub fn screenshot(_: &str) -> Result<Image> {
    Err(Error::Unsupported("no screen pictures with test devices (opr-test-sources-only)".into()))
}

/// The samples of a 48 kHz, 16-bit mono WAV file.
fn wav(file: &[u8]) -> Result<Vec<f32>> {
    let bad = || Error::Unsupported("the test sound must be a 48 kHz 16-bit mono WAV file".into());
    let (header, mut chunks) = file.split_at_checked(12).ok_or_else(bad)?;
    if !header.starts_with(b"RIFF") || !header.ends_with(b"WAVE") {
        return Err(bad());
    }
    let mut format_ok = false;
    while let Some((head, rest)) = chunks.split_at_checked(8) {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let body = &rest[..len.min(rest.len())];
        match &head[..4] {
            // PCM, one channel, 48 kHz, 16 bits.
            b"fmt " => {
                format_ok = body.len() >= 16
                    && body[..4] == [1, 0, 1, 0]
                    && body[4..8] == RATE.to_le_bytes()
                    && body[14..16] == [16, 0];
            }
            b"data" if format_ok => {
                return Ok(body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
                    .collect());
            }
            _ => {}
        }
        chunks = rest.get(len + len % 2..).unwrap_or_default();
    }
    Err(bad())
}

/// Plays `sound` in a loop at the pace of the host clock, in blocks of 10 ms.
struct Player {
    sound: Vec<f32>,
    beeps: bool,
    /// Next sample, counted from the epoch.
    at: u64,
}

impl Player {
    fn new(sound: Vec<f32>, beeps: bool) -> Self {
        let at = ((now() - epoch()) as i128 * i128::from(RATE) / i128::from(SECOND)) as u64;
        Self { sound, beeps, at }
    }

    /// Sample `at`: the sound at half its level, and a 1 kHz beep on top.
    fn sample(&self, at: u64) -> f32 {
        let sound = match self.sound.len() {
            0 => 0.0,
            len => 0.5 * self.sound[(at % len as u64) as usize],
        };
        let beep = if self.beeps && at % BEEP_EVERY < BEEP {
            0.4 * (std::f32::consts::TAU * 1000.0 * (at % u64::from(RATE)) as f32 / RATE as f32).sin()
        } else {
            0.0
        };
        sound + beep
    }
}

impl AudioInput for Player {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        const BLOCK: u64 = RATE as u64 / 100;
        let mut block = [0.0; BLOCK as usize * CHANNELS];
        loop {
            let time = |at: u64| epoch() + (i128::from(at) * i128::from(SECOND) / i128::from(RATE)) as i64;
            if time(self.at + BLOCK) > now() {
                return Ok(());
            }
            for (i, frame) in block.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
                frame.fill(self.sample(self.at + i as u64));
            }
            lend(time(self.at), &block);
            self.at += BLOCK;
        }
    }
}

struct TestCamera {
    scene: Scene,
    /// How long after it was taken a picture arrives, as from a real webcam; nanoseconds.
    latency: i64,
    last: Mutex<Option<(u64, Arc<CameraFrame>)>>,
}

impl Camera for TestCamera {
    fn delay(&self) -> Option<i64> {
        Some(self.latency)
    }

    fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
        // The newest picture that has arrived.
        let n = ((now() - epoch() - self.latency).max(0) as i128 * i128::from(FPS) / i128::from(SECOND)) as u64;
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref().is_none_or(|l| l.0 != n + 1) {
            let at = epoch() + (i128::from(n) * i128::from(SECOND) / i128::from(FPS)) as i64;
            *last = Some((n + 1, Arc::new(CameraFrame { at, ..self.scene.frame(n) })));
        }
        last.clone()
    }
}

/// What every picture is made of; picture `n` depends on `n` alone.
struct Scene {
    /// Luma and chroma of the textured background, `2 * SWAY` wider than the picture.
    luma: Vec<u8>,
    chroma: Vec<u8>,
    /// Sensor noise, correlated between neighbours; each picture starts somewhere else in it.
    noise: Vec<i8>,
}

/// A repeatable scramble of `x`.
fn hash(x: u64) -> u64 {
    let x = (x ^ (x >> 31) ^ 0x9e37_79b9_7f4a_7c15).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^ (x >> 29)
}

impl Scene {
    const WIDE: usize = W + 2 * SWAY;

    fn new() -> Self {
        let wide = Self::WIDE;
        let luma = (0..wide * H)
            .map(|i| {
                let (x, y) = (i % wide, i / wide);
                let wave = 40.0 * (x as f32 / 90.0).sin() * (y as f32 / 70.0).cos();
                // Blocks of 12 pixels for edges, blocks of 3 for fine texture.
                let coarse = (hash((y / 12 * wide + x / 12) as u64) % 50) as f32 - 25.0;
                let fine = (hash((y / 3 * wide + x / 3) as u64 + 1) % 17) as f32 - 8.0;
                (120.0 + wave + coarse + fine) as u8
            })
            .collect();
        let chroma = (0..wide * H / 2)
            .map(|i| {
                let (x, y) = (i % wide / 48, i / wide / 24);
                112 + (hash((y * wide + x) as u64 * 2 + (i % 2) as u64) % 33) as u8
            })
            .collect();
        let white = |i: u64| (hash(i) % 13) as i32 - 6;
        let noise = (0..W * H + 65536).map(|i| ((white(i as u64) + white(i as u64 + 1)) * 2 / 3) as i8).collect();
        Self { luma, chroma, noise }
    }

    fn frame(&self, n: u64) -> CameraFrame {
        let mut data = vec![0; W * H * 3 / 2];
        // Three seconds from one side to the other and back; even, for the chroma.
        let sway = (SWAY as f32 * (1.0 + (std::f32::consts::TAU * (n % 90) as f32 / 90.0).sin())) as usize & !1;
        let noise = &self.noise[(hash(n) % 65536) as usize..];
        let (luma, chroma) = data.split_at_mut(W * H);
        for (y, row) in luma.as_chunks_mut::<W>().0.iter_mut().enumerate() {
            let from = &self.luma[y * Self::WIDE + sway..][..W];
            for ((out, v), d) in row.iter_mut().zip(from).zip(&noise[y * W..][..W]) {
                *out = v.saturating_add_signed(*d);
            }
        }
        for (y, row) in chroma.as_chunks_mut::<W>().0.iter_mut().enumerate() {
            row.copy_from_slice(&self.chroma[y * Self::WIDE + sway..][..W]);
        }
        let mut fill = |x: usize, y: usize, w: usize, h: usize, [l, u, v]: [u8; 3]| {
            for row in y..y + h {
                luma[row * W + x..][..w].fill(l);
            }
            for row in y / 2..(y + h) / 2 {
                chroma[row * W + x..][..w].as_chunks_mut::<2>().0.fill([u, v]);
            }
        };
        // Everything below lies in the middle 720 x 720, which a square bubble shows.
        // Colour bars at 75 %, BT.709 studio range, which is how the engine reads NV12 camera pictures: white,
        // yellow, cyan, green, magenta, red, blue.
        let bars = [
            [180, 128, 128],
            [168, 44, 136],
            [145, 147, 44],
            [133, 63, 52],
            [63, 193, 204],
            [51, 109, 212],
            [28, 212, 120],
        ];
        for (i, bar) in bars.into_iter().enumerate() {
            fill(304 + 48 * i, 32, 48, 80, bar);
        }
        fill(848, 32, 128, 128, [if n % PERIOD < FLASH { 235 } else { 16 }, 128, 128]);
        // The frame number, sixteen cells from the most significant bit.
        for bit in 0..16 {
            fill(448 + 24 * bit, 640, 24, 32, [if n >> (15 - bit) & 1 == 1 { 235 } else { 16 }, 128, 128]);
        }
        CameraFrame { at: 0, format: PixelFormat::Nv12, color: Yuv::BT709, w: W as u32, h: H as u32, stride: W, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(f: &CameraFrame) -> u64 {
        (0..16).fold(0, |n, bit| n << 1 | u64::from(f.data[656 * W + 460 + 24 * bit] > 126))
    }

    #[test]
    fn only_the_test_devices_exist() {
        assert_eq!((cameras().unwrap().len(), microphones().unwrap().len()), (1, 1));
        assert!(open_camera("").unwrap().latest().is_some());
        assert!(open_microphone("", false).is_ok() && open_system_audio().is_ok());
        assert!(matches!(open_camera("another"), Err(Error::DeviceLost(_))));
        assert!(matches!(open_microphone("another", false), Err(Error::DeviceLost(_))));
    }

    #[test]
    fn a_late_picture_is_stamped_when_it_was_taken() {
        const LATENCY: i64 = SECOND / 10;
        epoch();
        std::thread::sleep(std::time::Duration::from_millis(150));
        let camera = TestCamera { scene: Scene::new(), latency: LATENCY, last: Mutex::new(None) };
        let before = now();
        let (_, f) = camera.latest().unwrap();
        assert!(f.at <= now() - LATENCY && f.at > before - LATENCY - SECOND / FPS, "{}", before - f.at);
        assert_eq!(number(&f), ((f.at - epoch()) as f64 * FPS as f64 / SECOND as f64).round() as u64);
    }

    #[test]
    fn pictures_carry_their_number_sway_and_flash() {
        let scene = Scene::new();
        let (a, b) = (scene.frame(1234), scene.frame(1234));
        assert!(a.data == b.data && a.data.len() == W * H * 3 / 2);
        assert_eq!(number(&a), 1234);
        assert!(a.data != scene.frame(1235).data);
        let flash = |n| scene.frame(n).data[96 * W + 900];
        assert_eq!((flash(60), flash(62), flash(63)), (235, 235, 16));
    }

    #[test]
    fn the_microphone_runs_at_the_clock_and_beeps_with_the_flash() {
        let mut player = Player::new(Vec::new(), true);
        let begin = now();
        std::thread::sleep(std::time::Duration::from_millis(2200));
        let (mut samples, mut onsets) = (0, Vec::new());
        let mut quiet = true;
        player
            .read(&mut |start, block| {
                samples += block.len() / CHANNELS;
                let loud = block.iter().any(|s| s.abs() > 0.1);
                if loud && quiet {
                    onsets.push(start - epoch());
                }
                quiet = !loud;
            })
            .unwrap();
        let expected = (now() - begin) * i64::from(RATE) / SECOND;
        assert!((samples as i64 - expected).abs() <= 960, "{samples} for {expected}");
        // The block in which a beep starts: blocks are counted from where the player began, not from the epoch.
        let holds_a_start = |t: i64| (t + SECOND / 100) % (2 * SECOND) < SECOND / 100 + SECOND / 1000;
        assert!(onsets.iter().any(|&t| holds_a_start(t) && t > 0), "{onsets:?}");
    }

    #[test]
    fn only_the_stated_wav_format_is_read() {
        let file = |rate: u32| {
            let mut f = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
            f.extend(rate.to_le_bytes());
            f.extend([0, 0, 0, 0, 2, 0, 16, 0]);
            f.extend(b"data\x04\0\0\0\0\x40\0\xc0");
            f
        };
        assert_eq!(wav(&file(48000)).unwrap(), [0.5, -0.5]);
        assert!(wav(&file(44100)).is_err());
        assert!(wav(b"RIFF").is_err());
    }

    /// The source pictures for `app_presenter.py`: the numbers in `OPR_TEST_FRAMES`, raw NV12, into `OPR_TEST_DUMP`.
    #[test]
    #[ignore = "a tool, run by app_presenter.py"]
    fn dump_pictures() {
        let scene = Scene::new();
        let data: Vec<u8> = std::env::var("OPR_TEST_FRAMES")
            .unwrap()
            .split(',')
            .flat_map(|n| scene.frame(n.parse().unwrap()).data)
            .collect();
        std::fs::write(std::env::var_os("OPR_TEST_DUMP").unwrap(), data).unwrap();
    }
}
