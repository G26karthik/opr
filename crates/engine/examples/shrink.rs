//! Smaller copies from the command line, for measuring them (crates/bench/scripts/shrink.py).
//!
//! `shrink mux STREAM.h264 FRAMES.csv SOUND.wav OUT.mp4 W H` makes a recording from the output of the offline
//! harness (platform/windows/video/offline.rs) and 48 kHz stereo 16-bit sound, repeated to the video's length.
//! `shrink IN.mp4 OUT.mp4 MB` makes a copy of at most MB megabytes.

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use opr_engine::{
        audio::{AAC_FRAME, CHANNELS, Codec, RATE},
        mp4::{AudioTrack, Mp4Writer, VideoTrack, shrink},
        platform,
        video::VideoPacket,
    };
    use std::{fs, path::Path, time::Instant};

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [input, output, mb] = &args[..] {
        let start = Instant::now();
        let target = mb.parse::<u64>()? * 1_000_000;
        let made = shrink::shrink(Path::new(input), Path::new(output), target, &mut |_| true)?;
        println!("{made:?} in {:.1} s", start.elapsed().as_secs_f64());
        return Ok(());
    }
    let [_, stream, frames, wav, out, w, h] = &args[..] else { return Err("see the source for the arguments".into()) };
    let (stream, frames, wav) = (fs::read(stream)?, fs::read_to_string(frames)?, fs::read(wav)?);
    let data = wav.windows(4).position(|b| b == b"data").ok_or("no data chunk")? + 8;
    let sound: Vec<f32> =
        wav[data..].as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0).collect();

    let mut aac = platform::aac_encoder(128_000)?;
    let (config, priming) = aac.config();
    let audio = AudioTrack { rate: RATE, channels: CHANNELS as u16, config, priming, codec: Codec::Aac };
    let video = VideoTrack { w: w.parse()?, h: h.parse()?, codec: Default::default() };
    let mut writer = Mp4Writer::create(Path::new(out), video, vec![audio])?;
    let (mut at, mut block, mut packets, mut end) = (0, 0usize, Vec::new(), 0);
    for row in frames.lines().skip(1) {
        let mut fields = row.split(',');
        let mut number = || fields.next().ok_or("a short row")?.parse::<i64>().map_err(|_| "not a number");
        let (pts, bytes, key) = (number()?, usize::try_from(number()?)?, number()? != 0);
        writer.video(&VideoPacket { pts, key, data: stream[at..at + bytes].to_vec() })?;
        (at, end) = (at + bytes, pts + 33_333_333);
        while (block * AAC_FRAME) as i64 * 1_000_000_000 / i64::from(RATE) <= pts {
            let pcm: Vec<f32> =
                (0..AAC_FRAME * CHANNELS).map(|i| sound[(block * AAC_FRAME * CHANNELS + i) % sound.len()]).collect();
            aac.encode(&pcm, &mut packets)?;
            packets.drain(..).try_for_each(|p| writer.audio(0, &p))?;
            block += 1;
        }
    }
    aac.finish(&mut packets)?;
    packets.drain(..).try_for_each(|p| writer.audio(0, &p))?;
    writer.finish(end)?;
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("shrink: Windows only so far");
}
