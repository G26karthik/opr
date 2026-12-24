use super::{offers, peak_fps, shrink};
use crate::{
    audio::{AAC_FRAME, CHANNELS, Codec, RATE},
    frame::Nv12,
    mp4::{AudioTrack, Mp4Writer, VideoTrack},
    platform,
    testing::tool,
    video::{FrameHint, VideoCodec, VideoPacket},
};
use std::{fs, path::Path, process::Command};

#[test]
fn the_rate_is_that_of_the_busiest_second() {
    let ms = |t: &[i64]| t.iter().map(|t| t * 1_000_000).collect::<Vec<_>>();
    assert_eq!(peak_fps(&ms(&[0, 1000, 2000])), 1); // two frames and the end
    let mut times: Vec<i64> = (0..120).map(|i| i * 1_000_000_000 / 60).collect();
    times.extend(ms(&[5000, 9000]));
    assert_eq!(peak_fps(&times), 60);
    assert_eq!((peak_fps(&[]), peak_fps(&[0])), (0, 0));
}

const SECONDS: usize = 8;
/// Where the tone starts, in samples.
const BEEP: usize = 3 * RATE as usize;

/// Moving fine detail over a gradient, 30 frames a second, and silence with a tone from 3.0 to 3.5 s.
fn record(path: &Path, (w, h): (u32, u32)) {
    let mut video = platform::camera_encoder((w, h), 30).unwrap();
    let mut aac = platform::aac_encoder(128_000).unwrap();
    let (config, priming) = aac.config();
    let audio = AudioTrack { rate: RATE, channels: CHANNELS as u16, config, priming, codec: Codec::Aac };
    let mut writer = Mp4Writer::create(path, VideoTrack { w, h, codec: VideoCodec::H264 }, vec![audio]).unwrap();
    let mut packets: Vec<VideoPacket> = Vec::new();
    let mut picture = Nv12::new(w, h);
    for i in 0..SECONDS * 30 {
        for (at, luma) in picture.data[..(w * h) as usize].iter_mut().enumerate() {
            let (x, y) = (at % w as usize + i * 3, at / w as usize);
            // Fresh grain every frame, so that the recording is large enough to shrink.
            let grain = (at as u32 ^ (i as u32) << 18).wrapping_mul(2_654_435_761) >> 24;
            *luma = 60 + (grain % 41) as u8 + ((x / 16 + y / 16) % 2 * 80) as u8;
        }
        let hint = FrameHint { key: i % 150 == 0, qp: 22, camera: 0 };
        let pts = i as i64 * 1_000_000_000 / 30;
        video
            .encode(&picture, pts, hint, &mut |p| {
                packets.push(p);
                Ok(())
            })
            .unwrap();
    }
    video
        .finish(&mut |p| {
            packets.push(p);
            Ok(())
        })
        .unwrap();
    let mut sound = Vec::new();
    for block in 0..SECONDS * RATE as usize / AAC_FRAME {
        let pcm: Vec<f32> = (0..AAC_FRAME * CHANNELS)
            .map(|i| {
                let n = block * AAC_FRAME + i / CHANNELS;
                let on = (BEEP..BEEP + RATE as usize / 2).contains(&n);
                if on { (n as f32 * 1000.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5 } else { 0.0 }
            })
            .collect();
        aac.encode(&pcm, &mut sound).unwrap();
    }
    aac.finish(&mut sound).unwrap();
    let mut sound = sound.into_iter();
    for (i, p) in packets.iter().enumerate() {
        writer.video(p).unwrap();
        let due = (i + 1) * RATE as usize / 30 / AAC_FRAME;
        while sound.len() > SECONDS * RATE as usize / AAC_FRAME - due {
            let Some(packet) = sound.next() else { break };
            writer.audio(0, &packet).unwrap();
        }
    }
    sound.for_each(|packet| writer.audio(0, &packet).unwrap());
    writer.finish(SECONDS as i64 * 1_000_000_000).unwrap();
}

fn ffprobe(tool: &str, file: &Path, stream: &str, entry: &str) -> String {
    let out = Command::new(tool)
        .args(["-v", "error", "-count_frames", "-select_streams", stream, "-show_entries", entry, "-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// When the tone starts, in seconds, decoded as a player hears it; panics on a decode error.
fn beep(ffmpeg: &str, file: &Path) -> f64 {
    let out = Command::new(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(file)
        .args(["-map", "0:a:0", "-ac", "1", "-f", "f32le", "-"])
        .output()
        .unwrap();
    assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut samples = out.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
    samples.position(|v| v.abs() > 0.2).expect("the tone is there") as f64 / f64::from(RATE)
}

fn check(file: &Path, target: u64, (w, h): (u32, u32), frames: usize) {
    let (ffmpeg, probe) = (tool("ffmpeg").unwrap(), tool("ffprobe").unwrap());
    let bytes = fs::metadata(file).unwrap().len();
    assert!(bytes <= target, "{bytes} > {target}");
    assert!(bytes > target / 2, "far below the target wastes quality: {bytes} of {target}");
    assert_eq!(ffprobe(&probe, file, "v:0", "stream=width,height,nb_read_frames"), format!("{w},{h},{frames}"));
    let length: f64 = ffprobe(&probe, file, "v:0", "stream=duration").parse().unwrap();
    assert!((length - SECONDS as f64).abs() < 0.05, "{length}");
    let video = Command::new(&ffmpeg).args(["-v", "error", "-i"]).arg(file).args(["-f", "null", "-"]).output().unwrap();
    assert!(video.stderr.is_empty(), "{}", String::from_utf8_lossy(&video.stderr));
    let at = beep(&ffmpeg, file);
    assert!((at - 3.0).abs() < 0.015, "the sound moved: the tone starts at {at}");
}

#[test]
fn a_smaller_copy_fits_keeps_every_frame_and_the_sound_in_place() {
    if tool("ffmpeg").is_none() || tool("ffprobe").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("opr-shrink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("rec.mp4");
    record(&source, (640, 360));
    let original = fs::read(&source).unwrap();
    let size = original.len() as u64;
    assert!(size > 1_500_000, "the source must be worth shrinking: {size}");
    assert!((beep(&tool("ffmpeg").unwrap(), &source) - 3.0).abs() < 0.015);

    // Sound copied (a small part of the target), then sound encoded again.
    for (name, target, recode) in [("copy.mp4", size * 3 / 4, false), ("small.mp4", 185_000, true)] {
        let out = dir.join(name);
        let mut last = 0.0;
        let made = shrink(&source, &out, target, &mut |done| {
            assert!((last..=1.0).contains(&done) || done < 0.1, "{done} after {last}");
            last = done;
            true
        })
        .unwrap();
        assert_eq!((made.recode_audio, made.bytes), (recode, fs::metadata(&out).unwrap().len()), "{made:?}");
        // A small target halves the size, and the copy says so.
        assert_eq!(made.scaled, recode, "{made:?}");
        check(&out, target, made.size, SECONDS * if made.fps == 0 { 30 } else { made.fps as usize });
    }
    assert!(offers(&source).is_empty(), "every offered size is larger than this recording");

    // A cancelled job and a target that cannot be met leave nothing behind.
    let out = dir.join("cancelled.mp4");
    assert!(shrink(&source, &out, 185_000, &mut |done| done < 0.5).is_err());
    assert!(shrink(&source, &out, 1_000, &mut |_| true).is_err());
    // An existing file is never replaced.
    assert!(shrink(&source, &dir.join("copy.mp4"), 185_000, &mut |_| true).is_err());
    let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["copy.mp4", "rec.mp4", "small.mp4"]);
    assert_eq!(fs::read(&source).unwrap(), original, "the recording is only read");
    fs::remove_dir_all(&dir).unwrap();
}
