use super::{AAC_BITRATE, Made, Plan, Probe, Rate, TARGETS, UNREADABLE_QP, keep, plan};
use crate::{
    Error, Result,
    audio::{AAC_FRAME, AacEncoder, CHANNELS, Codec, RATE},
    frame::Nv12,
    mp4::{
        AudioTrack, Mp4Writer, VideoTrack,
        boxes::{self, Kind},
        trim::{Source, sources},
    },
    platform,
    scale::{Scratch, Taps, resample},
    video::{FrameHint, Nv12Encoder, VideoCodec, VideoPacket},
};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::Path,
};

/// A key frame at least this often, for seeking: the longest distance of Automatic recordings.
const KEY_EVERY: i64 = 10_000_000_000;
/// The last picture before a pause this long is what gets read: it is coded this much finer.
const PAUSE: i64 = 500_000_000;
const REST_STEPS: u8 = 4;

fn unfit(why: &'static str) -> Error {
    Error::platform("Making a smaller copy", why)
}

/// The tracks of `input` that a copy is made from: H.264 video and, if there is sound, the first AAC track.
fn open(input: &Path) -> Result<(File, Source, Option<Source>, Probe)> {
    // Each pass opens the recording again, and it may have gone meanwhile.
    let mut file = File::open(input).map_err(|e| match e.kind() {
        ErrorKind::NotFound => unfit("the recording was moved or deleted"),
        _ => e.into(),
    })?;
    let mut all = sources(&mut file)?.into_iter();
    let video = all.next().ok_or_else(|| unfit("there is no video"))?;
    let audio = all.next();
    let Kind::Video { w, h, .. } = video.track.kind else { return Err(unfit("there is no video")) };
    if video.track.entry.get(4..8) != Some(b"avc1") {
        return Err(unfit("only H.264 recordings can be made smaller"));
    }
    if audio.as_ref().is_some_and(|a| a.track.entry.get(4..8) != Some(b"mp4a") || a.track.scale != RATE) {
        return Err(unfit("only AAC sound can be kept"));
    }
    let bytes = |s: &Source| s.items.iter().map(|i| u64::from(i.size)).sum();
    let scale = video.track.scale;
    let ns = |t: u64| i64::try_from(boxes::rescale(t, scale, 1_000_000_000)).unwrap_or(i64::MAX);
    let mut times: Vec<i64> = video.items.iter().map(|i| ns(i.dts)).collect();
    times.extend(video.items.last().map(|i| ns(i.dts + u64::from(i.dur))));
    let probe = Probe {
        file_bytes: file.metadata()?.len(),
        video_bytes: bytes(&video),
        audio_bytes: audio.as_ref().map_or(0, bytes),
        size: (u32::from(w), u32::from(h)),
        times,
    };
    Ok((file, video, audio, probe))
}

/// The sizes of `TARGETS` that a copy of `input` can be made for; none when it cannot be read.
pub fn offers(input: &Path) -> Vec<u64> {
    let Ok((.., probe)) = open(input) else { return Vec::new() };
    TARGETS.into_iter().filter(|&t| plan(&probe, t).is_some()).collect()
}

/// The sound of the copy, handed to the writer packet by packet as the video advances.
struct Track {
    packets: Packets,
    /// Packets written; each holds 1024 samples.
    written: u64,
}

enum Packets {
    Copy(File, std::vec::IntoIter<crate::mp4::trim::Item>),
    Recode {
        pcm: platform::Sound,
        aac: Box<dyn AacEncoder>,
        block: Vec<f32>,
        ready: VecDeque<Vec<u8>>,
        /// Sample frames of the original still to be encoded.
        left: u64,
        ended: bool,
    },
}

impl Packets {
    fn next(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Packets::Copy(file, items) => {
                let Some(item) = items.next() else { return Ok(None) };
                let mut data = vec![0; item.size as usize];
                file.seek(SeekFrom::Start(item.at))?;
                file.read_exact(&mut data)?;
                Ok(Some(data))
            }
            Packets::Recode { pcm, aac, block, ready, left, ended } => {
                let size = AAC_FRAME * CHANNELS;
                let mut out = Vec::new();
                while ready.is_empty() && !*ended {
                    while block.len() < size && pcm.next(block)? {}
                    if *left == 0 || block.is_empty() {
                        aac.finish(&mut out)?;
                        *ended = true;
                    } else {
                        block.resize(block.len().max(size), 0.0);
                        aac.encode(&block[..size], &mut out)?;
                        block.drain(..size);
                        *left = left.saturating_sub(AAC_FRAME as u64);
                    }
                    ready.extend(out.drain(..));
                }
                Ok(ready.pop_front())
            }
        }
    }
}

/// The new file while it is written, and the budget of its video.
struct Out {
    writer: Mp4Writer,
    sound: Option<Track>,
    /// The share of each frame at the encoder, oldest first.
    pending: VecDeque<f64>,
    rate: Rate,
    quantisers: u64,
    frames: u64,
}

impl Out {
    fn video(&mut self, packet: VideoPacket) -> Result<()> {
        let share = self.pending.pop_front().unwrap_or(0.0);
        self.rate.packet(packet.data.len(), share);
        self.writer.video(&packet)?;
        self.sound_until(packet.pts)
    }

    fn sound_until(&mut self, pts: i64) -> Result<()> {
        let Some(sound) = &mut self.sound else { return Ok(()) };
        while sound.written * AAC_FRAME as u64 * 1_000_000_000 / u64::from(RATE) <= pts.max(0) as u64 {
            let Some(packet) = sound.packets.next()? else { break };
            self.writer.audio(0, &packet)?;
            sound.written += 1;
        }
        Ok(())
    }
}

/// Scales an NV12 picture by area average, plane by plane.
struct Scaler {
    luma: (Taps, Taps),
    chroma: (Taps, Taps),
    scratch: Scratch,
}

impl Scaler {
    fn new((sw, sh): (u32, u32), (w, h): (u32, u32)) -> Self {
        let taps = |from: u32, to: u32| Taps::new(0.0, f64::from(from), to as usize, from as usize, false);
        Scaler {
            luma: (taps(sw, w), taps(sh, h)),
            chroma: (taps(sw / 2, w / 2), taps(sh / 2, h / 2)),
            scratch: Scratch::default(),
        }
    }

    fn run(&mut self, from: &Nv12, to: &mut Nv12) {
        let (sw, sh, w, h) = (from.w as usize, from.h as usize, to.w as usize, to.h as usize);
        let (luma, chroma) = to.planes_mut();
        let (x, y) = &self.luma;
        resample::<1>(&from.data, sw, (x, y), 0..w, 0..h, luma, &mut self.scratch);
        let (x, y) = &self.chroma;
        resample::<2>(&from.data[sw * sh..], sw, (x, y), 0..w / 2, 0..h / 2, chroma, &mut self.scratch);
    }
}

/// The most frames that begin within a second. The encoder writes the level its rate needs into the file.
fn peak_fps(times: &[i64]) -> u32 {
    let starts = &times[..times.len().saturating_sub(1)]; // the last is the end
    let mut first = 0;
    let mut most = 0;
    for (i, t) in starts.iter().enumerate() {
        while t - starts[first] >= 1_000_000_000 {
            first += 1;
        }
        most = most.max(i - first + 1);
    }
    most as u32
}

/// One pass: writes the whole copy to `part`, aiming the video at `plan`. The mean quantiser of its frames;
/// None when `may_give_up` and the pass was on course to be unreadable.
fn encode(
    input: &Path,
    part: &Path,
    plan: Plan,
    may_give_up: bool,
    progress: &mut dyn FnMut(f32) -> bool,
    open_encoder: &mut Open,
    encoder_failed: &mut bool,
) -> Result<Option<u8>> {
    let (file, video, audio, probe) = open(input)?;
    let kept = keep(&probe.times, plan.fps);
    // The sizes of the original say where the picture is busy: the budget is spread the same way. A dropped
    // frame's share goes to the next one kept.
    let mut shares = Vec::with_capacity(kept.len());
    let mut share = 0.0;
    for (item, &kept) in video.items.iter().zip(&kept) {
        share += f64::from(item.size);
        shares.push(if kept { std::mem::take(&mut share) } else { 0.0 });
    }
    let total: f64 = shares.iter().sum::<f64>().max(1.0);

    let fps = if plan.fps == 0 { peak_fps(&probe.times).max(30) } else { plan.fps };
    let mut encoder = open_encoder(plan.size, fps)?;
    let mut tracks = Vec::new();
    let sound = match audio {
        None => None,
        Some(audio) => {
            let aac = platform::aac_encoder(AAC_BITRATE)?;
            let (config, priming) = aac.config();
            let samples: u64 = audio.items.iter().map(|i| u64::from(i.dur)).sum();
            let (packets, priming) = if plan.recode_audio {
                let mut pcm = platform::Sound::open(input)?;
                // The reader also decodes what the edit list hides.
                let mut block = Vec::new();
                let skip = audio.start as usize * CHANNELS;
                while block.len() < skip && pcm.next(&mut block)? {}
                block.drain(..skip.min(block.len()));
                let left = samples.saturating_sub(audio.start);
                (Packets::Recode { pcm, aac, block, ready: VecDeque::new(), left, ended: false }, priming)
            } else {
                let priming = u32::try_from(audio.start).map_err(|_| unfit("the file is damaged"))?;
                (Packets::Copy(File::open(input)?, audio.items.into_iter()), priming)
            };
            // Both kinds are AAC-LC, 48 kHz stereo, so the encoder's description fits copied packets too.
            tracks.push(AudioTrack { rate: RATE, channels: CHANNELS as u16, config, priming, codec: Codec::Aac });
            Some(Track { packets, written: 0 })
        }
    };
    drop(file);
    let writer =
        Mp4Writer::create(part, VideoTrack { w: plan.size.0, h: plan.size.1, codec: VideoCodec::H264 }, tracks)?;
    let rate = Rate::new(plan.qp, plan.video_bytes, total);
    let mut out = Out { writer, sound, pending: VecDeque::new(), rate, quantisers: 0, frames: 0 };

    let mut decoded = platform::Frames::open(input)?;
    let mut picture = Nv12::new(probe.size.0, probe.size.1);
    let mut scaled =
        (plan.size != probe.size).then(|| (Scaler::new(probe.size, plan.size), Nv12::new(plan.size.0, plan.size.1)));
    let mut key_at = i64::MIN;
    for (i, &kept_frame) in kept.iter().enumerate() {
        if !decoded.next(&mut picture)? {
            return Err(unfit("the recording could not be read to the end"));
        }
        if !progress(i as f32 / kept.len() as f32) {
            return Err(unfit("cancelled"));
        }
        // A quarter in, the budget has said what it says.
        if may_give_up && i >= kept.len() / 4 && out.quantisers > u64::from(UNREADABLE_QP) * out.frames {
            return Ok(None);
        }
        if !kept_frame {
            continue;
        }
        let pts = probe.times[i];
        let key = pts >= key_at;
        if key {
            key_at = pts + KEY_EVERY;
        }
        let next = kept[i + 1..].iter().position(|&k| k).map_or(probe.times[kept.len()], |n| probe.times[i + 1 + n]);
        let mut qp = out.rate.qp();
        if next - pts >= PAUSE {
            qp = qp.saturating_sub(REST_STEPS).max(super::FINEST_QP as u8);
        }
        out.quantisers += u64::from(qp);
        out.frames += 1;
        out.pending.push_back(shares[i]);
        let frame = match &mut scaled {
            Some((scaler, small)) => {
                scaler.run(&picture, small);
                &*small
            }
            None => &picture,
        };
        // Whose failure it is: the encoder's, unless writing what it gave failed.
        let mut wrote = true;
        let encoded = encoder.encode(frame, pts, FrameHint { key, qp, camera: 0 }, &mut |p| {
            out.video(p).inspect_err(|_| wrote = false)
        });
        if let Err(e) = encoded {
            *encoder_failed = wrote;
            platform::let_go(encoder);
            return Err(e);
        }
    }
    let mut wrote = true;
    if let Err(e) = encoder.finish(&mut |p| out.video(p).inspect_err(|_| wrote = false)) {
        *encoder_failed = wrote;
        platform::let_go(encoder);
        return Err(e);
    }
    out.sound_until(i64::MAX / 2)?;
    out.writer.finish(probe.times[kept.len()])?;
    Ok(Some((out.quantisers / out.frames.max(1)) as u8))
}

/// Writes a copy of `input` of at most `target` bytes to the new file `output`. `progress` gets the share
/// of the current pass, from 0 to 1, and returns false to cancel; it may also block to pause the work. A pass
/// that cannot be readable or comes out too large is followed by a smaller one (`Plan::smaller`, then a
/// smaller budget). When the hardware encoder fails, the software encoder does it again. Nothing is left
/// behind when this fails.
pub fn shrink(input: &Path, output: &Path, target: u64, progress: &mut dyn FnMut(f32) -> bool) -> Result<Made> {
    shrink_with(input, output, target, progress, &mut platform::camera_encoder, &mut platform::software_encoder)
}

type Open<'a> = dyn FnMut((u32, u32), u32) -> Result<Box<dyn Nv12Encoder>> + 'a;

fn shrink_with<'a>(
    input: &Path,
    output: &Path,
    target: u64,
    progress: &mut dyn FnMut(f32) -> bool,
    hardware: &mut Open<'a>,
    software: &mut Open<'a>,
) -> Result<Made> {
    let (.., probe) = open(input)?;
    let mut plan = plan(&probe, target).ok_or_else(|| unfit("this recording cannot be made that small"))?;
    // Said now, not after minutes of work.
    if platform::free_space(output).is_some_and(|free| free < target + target / 10) {
        return Err(std::io::Error::from(ErrorKind::StorageFull).into());
    }
    let mut made = None;
    crate::mp4::complete(output, |part| {
        let (mut retries, mut in_software) = (0, false);
        let mut run = || {
            while retries < 3 {
                let smaller = plan.smaller(probe.size);
                let open_encoder = if in_software { &mut *software } else { &mut *hardware };
                let (give_up, mut encoder_failed) = (smaller.is_some(), false);
                let qp = match encode(input, part, plan, give_up, progress, open_encoder, &mut encoder_failed) {
                    Ok(qp) => qp,
                    Err(_) if encoder_failed && !in_software => {
                        fs::remove_file(part)?;
                        in_software = true;
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let bytes = fs::metadata(part)?.len();
                let scaled = plan.size != probe.size;
                match qp {
                    Some(qp) if bytes <= target => {
                        let fps = plan.fps;
                        made = Some(Made { bytes, size: plan.size, scaled, fps, recode_audio: plan.recode_audio, qp });
                        return Ok(());
                    }
                    _ => fs::remove_file(part)?,
                }
                match smaller {
                    Some(smaller) if qp.is_none_or(|qp| qp > UNREADABLE_QP - 4) => plan = smaller,
                    _ => {
                        // Less in the proportion it was too large, and a little more.
                        plan.video_bytes = (plan.video_bytes as f64 * target as f64 / bytes as f64 * 0.95) as u64;
                        plan.qp = (plan.qp + 4).min(51);
                        retries += 1;
                    }
                }
            }
            Err(unfit("the copy would not fit"))
        };
        run().inspect_err(|_| drop(fs::remove_file(part)))
    })?;
    made.ok_or_else(|| unfit("the copy would not fit"))
}

#[cfg(test)]
mod tests;
