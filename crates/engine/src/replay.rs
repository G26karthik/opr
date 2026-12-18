//! Instant replay: the last seconds of encoded video and audio, kept in memory and saved on request.
//!
//! A ring of whole key-frame groups bounded by time and by bytes, so a clip always starts at a key frame
//! and never needs a decoder. The session feeds it what it also writes to the file.

use crate::{
    Error, Result,
    audio::Codec,
    mp4::{AudioTrack, Mp4Writer, VideoTrack},
    timeline::SECOND,
    video::VideoPacket,
};
use std::{collections::VecDeque, fs, path::Path, sync::Arc, time::Duration};

/// What the encoded pictures may take: 30 s of 20 Mbit/s video is 75 MB.
pub const MAX_BYTES: usize = 128 << 20;

/// One encoded picture; the first of a group is its key frame.
struct Frame {
    pts: i64,
    key: bool,
    /// Shared, so that saving does not copy the megabytes while the writer thread waits.
    data: Arc<Vec<u8>>,
}

/// A key frame and the pictures that depend on it.
struct Gop {
    start: i64,
    bytes: usize,
    frames: Vec<Frame>,
}

#[derive(Clone)]
struct Sound {
    /// Media time at which the packet begins; negative for the encoder delay at the very start.
    time: i64,
    data: Vec<u8>,
}

/// The last `window` of the recording, in whole key-frame groups: at least the window when the byte cap
/// allows, at most one group more. Times are the session's media times.
pub struct Ring {
    window: i64,
    cap: usize,
    video: Option<VideoTrack>,
    gops: VecDeque<Gop>,
    bytes: usize,
    tracks: Vec<AudioTrack>,
    /// Per track, contiguous packets from one before the oldest picture on.
    audio: Vec<VecDeque<Sound>>,
}

impl Ring {
    pub fn new(window: Duration, cap: usize) -> Self {
        let window = i64::try_from(window.as_nanos()).unwrap_or(i64::MAX);
        Self { window, cap, video: None, gops: VecDeque::new(), bytes: 0, tracks: Vec::new(), audio: Vec::new() }
    }

    /// A new video stream (the first one, or after the encoder changed): the old pictures cannot be joined to it.
    pub fn begin(&mut self, track: VideoTrack) {
        self.video = Some(track);
        self.gops.clear();
        self.bytes = 0;
    }

    pub fn set_audio(&mut self, tracks: Vec<AudioTrack>) {
        self.audio = vec![VecDeque::new(); tracks.len()];
        self.tracks = tracks;
    }

    /// Pictures arrive in order. Until the first key frame there is nothing to start a clip from.
    pub fn video(&mut self, pts: i64, key: bool, data: Vec<u8>) {
        if key {
            self.gops.push_back(Gop { start: pts, bytes: 0, frames: Vec::new() });
        }
        let Some(gop) = self.gops.back_mut() else { return };
        gop.bytes += data.len();
        self.bytes += data.len();
        gop.frames.push(Frame { pts, key, data: Arc::new(data) });
        while self.gops.get(1).is_some_and(|g| g.start <= pts - self.window) || self.bytes > self.cap {
            // The cap may also drop the group being recorded, if that alone is too large.
            let old = self.gops.pop_front().expect("bytes are only counted in groups");
            self.bytes -= old.bytes;
        }
        self.trim_audio();
    }

    /// `time` is when the packet begins, as the session computes it.
    pub fn audio(&mut self, index: usize, time: i64, data: &[u8]) {
        self.audio[index].push_back(Sound { time, data: data.to_vec() });
        self.trim_audio();
    }

    /// Drops audio that ended before the oldest picture, less what the decoder needs to warm up.
    fn trim_audio(&mut self) {
        for (queue, track) in self.audio.iter_mut().zip(&self.tracks) {
            let cutoff = match self.gops.front() {
                Some(g) => g.start - preroll(track),
                // No picture to cover: keep no more than the window.
                None => queue.back().map_or(0, |s| s.time) - self.window,
            };
            while queue.get(1).is_some_and(|s| s.time <= cutoff) {
                queue.pop_front();
            }
        }
    }

    /// What a save writes, copied out so that the recording is not held up while the file is written.
    pub fn clip(&self) -> Result<Clip> {
        let (Some(video), Some(first)) = (self.video, self.gops.front()) else {
            return Err(Error::platform("Saving the replay", "nothing has been recorded yet"));
        };
        let v0 = first.start;
        let frames = (self.gops.iter().flat_map(|g| &g.frames))
            .map(|f| Frame { pts: f.pts, key: f.key, data: f.data.clone() })
            .collect();
        let mut tracks = self.tracks.clone();
        let mut sound = Vec::new();
        for (track, queue) in tracks.iter_mut().zip(&self.audio) {
            // The packets before the key frame are only for the decoder: the edit list hides them.
            let packets: Vec<Sound> = queue.iter().cloned().collect();
            let hidden = packets.first().map_or(0, |s| (v0 - s.time).max(0) * i64::from(track.rate) / SECOND);
            track.priming = u32::try_from(hidden).unwrap_or(0);
            sound.push(packets);
        }
        Ok(Clip { video, tracks, frames, sound })
    }
}

/// Samples the decoder needs before the first one that is heard: one AAC packet, or 80 ms of Opus (RFC 7845).
fn preroll(t: &AudioTrack) -> i64 {
    let samples = match t.codec {
        Codec::Aac => 1024,
        Codec::Opus => i64::from(t.rate) * 80 / 1000,
    };
    samples * SECOND / i64::from(t.rate)
}

/// A copy of the ring that is written to a file.
pub struct Clip {
    video: VideoTrack,
    tracks: Vec<AudioTrack>,
    frames: Vec<Frame>,
    sound: Vec<Vec<Sound>>,
}

impl Clip {
    /// Writes a new MP4 at `path`; an existing file is never replaced, and a failed save leaves nothing behind.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mp4 = Mp4Writer::create(path, self.video, self.tracks.clone())?;
        self.write(mp4).inspect_err(|_| {
            let _ = fs::remove_file(path);
        })
    }

    fn write(&self, mut mp4: Mp4Writer) -> Result<()> {
        let first = self.frames[0].pts;
        let gap = match self.frames.as_slice() {
            [.., a, b] => b.pts - a.pts,
            _ => SECOND / 30,
        };
        let end = self.frames[self.frames.len() - 1].pts + gap;
        let mut next = vec![0; self.sound.len()];
        // Audio goes in as it was due, like in a recording; the first picture comes before any of it.
        let mut due = |mp4: &mut Mp4Writer, until: i64, inclusive: bool| -> Result<()> {
            for (track, packets) in self.sound.iter().enumerate() {
                while let Some(s) = packets.get(next[track]).filter(|s| s.time < until + i64::from(inclusive)) {
                    mp4.audio(track, &s.data)?;
                    next[track] += 1;
                }
            }
            Ok(())
        };
        for f in &self.frames {
            mp4.video(&VideoPacket { pts: f.pts - first, key: f.key, data: f.data.to_vec() })?;
            due(&mut mp4, f.pts, true)?;
        }
        due(&mut mp4, end, false)?;
        mp4.finish(end - first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: i64 = SECOND / 25;

    fn track() -> VideoTrack {
        VideoTrack { w: 96, h: 64, codec: Default::default() }
    }

    fn aac() -> AudioTrack {
        AudioTrack { rate: 48_000, channels: 1, config: vec![0x12, 0x08], priming: 1024, codec: Codec::Aac }
    }

    /// An access unit the MP4 writer accepts: parameter sets with a key frame, then one slice.
    fn picture(key: bool, size: usize) -> Vec<u8> {
        let mut au = if key { vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0, 0, 0, 1, 0x68, 0xee] } else { vec![] };
        au.extend([0, 0, 0, 1, if key { 0x65 } else { 0x41 }]);
        au.resize(au.len() + size, 0x55);
        au
    }

    /// A ring that has seen `seconds` of 25 fps video with a key frame every `gop` frames, and the audio that goes with it.
    fn filled(window: u64, cap: usize, seconds: i64, gop: i64, size: usize, audio: bool) -> Ring {
        let mut ring = Ring::new(Duration::from_secs(window), cap);
        ring.set_audio(if audio { vec![aac()] } else { vec![] });
        ring.begin(track());
        let (mut packets, mut i) = (0, 0);
        while i * FRAME < seconds * SECOND {
            let pts = i * FRAME;
            ring.video(pts, i % gop == 0, picture(i % gop == 0, size));
            // Audio that is due; like the session, with the encoder delay in front of media time 0.
            while audio && (packets * 1024 - 1024) * SECOND / 48_000 <= pts {
                ring.audio(0, (packets * 1024 - 1024) * SECOND / 48_000, &[packets as u8; 40]);
                packets += 1;
            }
            i += 1;
        }
        ring
    }

    fn span(clip: &Clip) -> i64 {
        clip.frames.last().unwrap().pts - clip.frames[0].pts
    }

    #[test]
    fn keeps_the_window_and_starts_at_a_key_frame() {
        let ring = filled(10, usize::MAX, 60, 50, 100, false);
        let clip = ring.clip().unwrap();
        assert!(clip.frames[0].key);
        // 10 s are covered; the group that holds the oldest second is kept whole, 2 s at most.
        assert!(span(&clip) >= 10 * SECOND - FRAME, "covers {} ns", span(&clip));
        assert!(span(&clip) <= 12 * SECOND, "covers {} ns", span(&clip));
        assert_eq!(clip.frames.last().unwrap().pts, 60 * SECOND - FRAME);
    }

    #[test]
    fn a_short_recording_is_kept_whole() {
        let clip = filled(30, usize::MAX, 4, 50, 100, false).clip().unwrap();
        assert_eq!((clip.frames.len(), clip.frames[0].pts), (100, 0));
    }

    #[test]
    fn the_byte_cap_wins_over_the_window() {
        // 1 MB a second against a 3 MB cap: the window of 30 s is out of reach.
        let ring = filled(30, 3_000_000, 60, 25, 40_000, false);
        assert!(ring.bytes <= 3_000_000, "{} bytes", ring.bytes);
        let clip = ring.clip().unwrap();
        assert!(clip.frames[0].key);
        assert!(span(&clip) < 4 * SECOND && span(&clip) >= 2 * SECOND - FRAME, "covers {} ns", span(&clip));
    }

    #[test]
    fn a_group_over_the_cap_is_dropped_and_the_next_key_frame_starts_again() {
        let mut ring = Ring::new(Duration::from_secs(30), 1000);
        ring.begin(track());
        ring.video(0, false, vec![0; 10]); // no key frame yet: nothing to start from
        assert!(ring.clip().is_err());
        ring.video(FRAME, true, vec![0; 600]);
        ring.video(2 * FRAME, false, vec![0; 600]);
        assert_eq!(ring.bytes, 0, "the group does not fit");
        assert!(ring.clip().is_err());
        ring.video(3 * FRAME, false, vec![0; 10]);
        assert!(ring.clip().is_err(), "waits for a key frame");
        ring.video(4 * FRAME, true, vec![0; 10]);
        assert_eq!(ring.clip().unwrap().frames.len(), 1);
    }

    #[test]
    fn a_new_stream_starts_an_empty_ring() {
        let mut ring = filled(10, usize::MAX, 5, 25, 100, false);
        ring.begin(VideoTrack { w: 32, h: 32, codec: Default::default() });
        assert!(ring.clip().is_err());
        assert_eq!(ring.bytes, 0);
    }

    #[test]
    fn the_audio_starts_one_packet_before_the_first_key_frame() {
        let ring = filled(10, usize::MAX, 60, 50, 100, true);
        let clip = ring.clip().unwrap();
        let v0 = clip.frames[0].pts;
        let first = clip.sound[0][0].time;
        assert!(first <= v0 - 1024 * SECOND / 48_000, "decoder preroll");
        assert!(first > v0 - 3 * 1024 * SECOND / 48_000, "no more than needed: {}", v0 - first);
        // The samples before the key frame are hidden by the edit list.
        assert_eq!(i64::from(clip.tracks[0].priming), (v0 - first) * 48_000 / SECOND);
        // Contiguous packets, and the ring did not keep the minute.
        assert!(clip.sound[0].windows(2).all(|w| w[1].data[0] == w[0].data[0].wrapping_add(1)));
        assert!(clip.sound[0].len() < 14 * 48_000 / 1024);
    }

    #[test]
    fn saves_a_file_that_starts_at_zero_with_both_tracks() {
        let ring = filled(5, usize::MAX, 20, 25, 300, true);
        let dir = std::env::temp_dir().join("opr-replay-test");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("clip-{}.mp4", std::process::id()));
        let _ = fs::remove_file(&path);
        let clip = ring.clip().unwrap();
        clip.save(&path).unwrap();
        assert!(clip.save(&path).is_err(), "never overwrites");
        let Some(ffprobe) = crate::testing::tool("ffprobe") else { return };
        let probe = |args: &[&str]| {
            let out =
                std::process::Command::new(&ffprobe).args(["-v", "error"]).args(args).arg(&path).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let frames = probe(&[
            "-select_streams",
            "v",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "csv=p=0",
        ]);
        assert_eq!(frames.trim().parse::<usize>().unwrap(), clip.frames.len());
        let starts = probe(&["-show_entries", "stream=start_time", "-of", "csv=p=0"]);
        assert_eq!(starts.lines().count(), 2);
        assert!(starts.lines().all(|s| s.parse::<f64>().unwrap().abs() < 0.001), "{starts}");
        let _ = fs::remove_file(&path);
    }
}
