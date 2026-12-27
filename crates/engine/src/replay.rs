//! Instant replay: the last seconds of the recording, saved on request.
//!
//! The pictures and sound are already in the recording file, so the ring keeps only where each packet lies in it
//! (offset, size, time, key flag). A save reads them back, starting at a key frame, so it never needs a decoder.
//! The session tells the ring what it hands to the writer, and the writer says where it was placed.

use crate::{
    Error, Result,
    audio::Codec,
    mp4::{AudioTrack, Mp4Writer, Reader, Source, VideoTrack, complete},
    timeline::SECOND,
};
use std::{collections::VecDeque, fs, path::Path, time::Duration};

/// One packet in the recording file.
#[derive(Clone, Copy)]
struct Entry {
    /// Media time at which the packet begins; negative for the encoder delay at the very start.
    time: i64,
    key: bool,
    at: u64,
    size: u32,
}

#[derive(Default)]
struct Lane {
    /// Given to the writer, not yet written to the file: (time, key). The writer keeps up to a second.
    waiting: VecDeque<(i64, bool)>,
    done: VecDeque<Entry>,
}

/// The last `window` of the recording that has reached the file, from a key frame on. Times are the session's
/// media times.
pub struct Ring {
    window: i64,
    video: Option<VideoTrack>,
    source: Option<Source>,
    tracks: Vec<AudioTrack>,
    /// Lane 0 is the video, then one per audio track, like the writer's lanes.
    lanes: Vec<Lane>,
}

impl Ring {
    pub fn new(window: Duration) -> Self {
        let window = i64::try_from(window.as_nanos()).unwrap_or(i64::MAX);
        Self { window, video: None, source: None, tracks: Vec::new(), lanes: vec![Lane::default()] }
    }

    /// A new video stream in a new file (the first one, or after the encoder changed): the old pictures cannot
    /// be joined to it. Call it right after `mp4` is created.
    pub fn begin(&mut self, track: VideoTrack, mp4: &mut Mp4Writer) {
        mp4.watch();
        self.video = Some(track);
        self.source = None;
        self.lanes.iter_mut().for_each(|l| *l = Lane::default());
    }

    pub fn set_audio(&mut self, tracks: Vec<AudioTrack>) {
        self.lanes.truncate(1);
        self.lanes.resize_with(1 + tracks.len(), Lane::default);
        self.tracks = tracks;
    }

    /// A picture was given to the writer. Pictures arrive in order.
    pub fn video(&mut self, pts: i64, key: bool) {
        self.lanes[0].waiting.push_back((pts, key));
    }

    /// An audio packet was given to the writer; `time` is when it begins, as the session computes it.
    pub fn audio(&mut self, index: usize, time: i64) {
        self.lanes[index + 1].waiting.push_back((time, true));
    }

    /// Call after every packet given to the writer, which writes in fragments: this learns what reached the file.
    pub fn flushed(&mut self, mp4: &mut Mp4Writer) {
        let placed = mp4.placed();
        if placed.is_empty() {
            return;
        }
        self.source = self.source.take().or_else(|| mp4.source());
        for p in placed {
            let Some(lane) = self.lanes.get_mut(p.lane) else { continue };
            let Some((time, key)) = lane.waiting.pop_front() else { continue };
            lane.done.push_back(Entry { time, key, at: p.at, size: p.size });
        }
        self.trim();
    }

    /// Drops what is older than the window: whole key-frame groups for the video, and audio that ended before
    /// the oldest picture, less what the decoder needs to warm up.
    fn trim(&mut self) {
        let video = &mut self.lanes[0].done;
        let Some(newest) = video.back().map(|e| e.time) else { return };
        if let Some(i) = video.iter().rposition(|e| e.key && e.time <= newest - self.window) {
            video.drain(..i);
        }
        let first = video.front().map(|e| e.time);
        for (lane, track) in self.lanes[1..].iter_mut().zip(&self.tracks) {
            let queue = &mut lane.done;
            let cutoff = match first {
                Some(t) => t - preroll(track),
                // No picture to cover: keep no more than the window.
                None => queue.back().map_or(0, |e| e.time) - self.window,
            };
            while queue.get(1).is_some_and(|e| e.time <= cutoff) {
                queue.pop_front();
            }
        }
    }

    /// What a save reads, copied out so that the recording is not held up while the file is written. It ends at
    /// the newest picture that has reached the file, up to a second before now.
    pub fn clip(&self) -> Result<Clip> {
        let nothing = |why| Error::platform("Saving the replay", why);
        let (Some(video), Some(first)) = (self.video, self.lanes[0].done.front()) else {
            return Err(nothing("nothing has been recorded yet"));
        };
        let reader =
            (self.source.as_ref().and_then(Source::reader)).ok_or_else(|| nothing("the recording has ended"))?;
        let v0 = first.time;
        let frames = self.lanes[0].done.iter().copied().collect();
        let mut tracks = self.tracks.clone();
        let mut sound = Vec::new();
        for (track, lane) in tracks.iter_mut().zip(&self.lanes[1..]) {
            // The packets before the key frame are only for the decoder: the edit list hides them.
            let packets: Vec<Entry> = lane.done.iter().copied().collect();
            let hidden = packets.first().map_or(0, |s| (v0 - s.time).max(0) * i64::from(track.rate) / SECOND);
            track.priming = u32::try_from(hidden).unwrap_or(0);
            sound.push(packets);
        }
        Ok(Clip { reader, video, tracks, frames, sound })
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

/// The packets of a stretch of the recording; the file is read when it is saved.
pub struct Clip {
    reader: Reader,
    video: VideoTrack,
    tracks: Vec<AudioTrack>,
    frames: Vec<Entry>,
    sound: Vec<Vec<Entry>>,
}

impl Clip {
    /// Writes a new MP4 at `path`; an existing file is never replaced, and a failed save leaves nothing behind.
    pub fn save(&self, path: &Path) -> Result<()> {
        complete(path, |part| {
            let mp4 = Mp4Writer::create_from(part, self.video, self.tracks.clone(), self.reader.entry().to_vec())?;
            self.write(mp4).inspect_err(|_| drop(fs::remove_file(part)))
        })
    }

    fn write(&self, mut mp4: Mp4Writer) -> Result<()> {
        let first = self.frames[0].time;
        let gap = match self.frames.as_slice() {
            [.., a, b] => b.time - a.time,
            _ => SECOND / 30,
        };
        let end = self.frames[self.frames.len() - 1].time + gap;
        let mut next = vec![0; self.sound.len()];
        let mut buf = Vec::new();
        // Audio goes in as it was due, like in a recording; the first picture comes before any of it.
        let mut due = |mp4: &mut Mp4Writer, buf: &mut Vec<u8>, until: i64, inclusive: bool| -> Result<()> {
            for (track, packets) in self.sound.iter().enumerate() {
                while let Some(s) = packets.get(next[track]).filter(|s| s.time < until + i64::from(inclusive)) {
                    self.reader.read(s.at, s.size, buf)?;
                    mp4.audio(track, buf)?;
                    next[track] += 1;
                }
            }
            Ok(())
        };
        for f in &self.frames {
            self.reader.read(f.at, f.size, &mut buf)?;
            mp4.sample(f.time - first, f.key, &buf)?;
            due(&mut mp4, &mut buf, f.time, true)?;
        }
        due(&mut mp4, &mut buf, end, false)?;
        mp4.finish(end - first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mp4::recover, video::VideoPacket};

    const FRAME: i64 = SECOND / 25;

    fn track() -> VideoTrack {
        VideoTrack { w: 96, h: 64, codec: Default::default() }
    }

    fn aac() -> AudioTrack {
        AudioTrack { rate: 48_000, channels: 1, config: vec![0x12, 0x08], priming: 1024, codec: Codec::Aac }
    }

    /// An access unit the MP4 writer accepts: parameter sets with a key frame, then one slice of `fill` bytes.
    fn picture(key: bool, size: usize, fill: u8) -> Vec<u8> {
        let mut au = if key { vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0, 0, 0, 1, 0x68, 0xee] } else { vec![] };
        au.extend([0, 0, 0, 1, if key { 0x65 } else { 0x41 }]);
        au.resize(au.len() + size, fill);
        au
    }

    /// A file that goes when its test ends: one of them is 300 MB.
    struct Temporary(std::path::PathBuf);

    impl std::ops::Deref for Temporary {
        type Target = std::path::Path;
        fn deref(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn path(name: &str) -> Temporary {
        let dir = std::env::temp_dir().join("opr-replay-test");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}-{}.mp4", std::process::id()));
        let _ = fs::remove_file(&path);
        Temporary(path)
    }

    /// A recording in the making, as the session drives it: the writer on a real file and the ring beside it.
    struct Rec {
        ring: Ring,
        mp4: Mp4Writer,
        path: Temporary,
        audio: bool,
        packets: i64,
        /// The next picture.
        frame: i64,
    }

    impl Rec {
        fn new(name: &str, window: u64, audio: bool) -> Self {
            let tracks = if audio { vec![aac()] } else { vec![] };
            let path = path(name);
            let mut mp4 = Mp4Writer::create(&path, track(), tracks.clone()).unwrap();
            let mut ring = Ring::new(Duration::from_secs(window));
            ring.set_audio(tracks);
            ring.begin(track(), &mut mp4);
            Self { ring, mp4, path, audio, packets: 0, frame: 0 }
        }

        /// `seconds` more of 25 fps video with a key frame every `gop` frames, and the audio that goes with it.
        /// The pictures are filled with `fill` and, for the last byte, a tag of the frame.
        fn feed(&mut self, seconds: i64, gop: i64, size: usize, fill: u8) {
            let (from, to) = (self.frame, self.frame + seconds * 25);
            for i in from..to {
                let (pts, key) = (i * FRAME, (i - from) % gop == 0);
                let mut data = picture(key, size, fill);
                *data.last_mut().unwrap() = tag(i);
                self.mp4.video(&VideoPacket { pts, key, data }).unwrap();
                self.ring.video(pts, key);
                self.ring.flushed(&mut self.mp4);
                // Audio that is due; like the session, with the encoder delay in front of media time 0.
                while self.audio && (self.packets * 1024 - 1024) * SECOND / 48_000 <= pts {
                    let time = (self.packets * 1024 - 1024) * SECOND / 48_000;
                    self.mp4.audio(0, &[self.packets as u8; 40]).unwrap();
                    self.ring.audio(0, time);
                    self.ring.flushed(&mut self.mp4);
                    self.packets += 1;
                }
            }
            self.frame = to;
        }
    }

    /// Never 0: the converter drops trailing zeros of a picture.
    fn tag(frame: i64) -> u8 {
        (frame % 255) as u8 + 1
    }

    fn span(clip: &Clip) -> i64 {
        clip.frames.last().unwrap().time - clip.frames[0].time
    }

    fn bytes(clip: &Clip, e: &Entry) -> Vec<u8> {
        let mut buf = Vec::new();
        clip.reader.read(e.at, e.size, &mut buf).unwrap();
        buf
    }

    #[test]
    fn keeps_the_window_and_starts_at_a_key_frame() {
        let mut rec = Rec::new("window", 10, false);
        rec.feed(60, 50, 100, 0x55);
        let clip = rec.ring.clip().unwrap();
        assert!(clip.frames[0].key);
        // 10 s are covered; the group that holds the oldest second is kept whole, 2 s at most.
        assert!(span(&clip) >= 10 * SECOND - 2 * FRAME, "covers {} ns", span(&clip));
        assert!(span(&clip) <= 12 * SECOND, "covers {} ns", span(&clip));
        // The file has not been finished: the newest pictures are the writer's, up to a second.
        let last = clip.frames.last().unwrap().time;
        assert!((59 * SECOND - FRAME..60 * SECOND).contains(&last), "ends at {last} ns");
        // Every entry reads back as its own picture, and the first is the key frame (length-prefixed H.264).
        for f in &clip.frames {
            let data = bytes(&clip, f);
            assert_eq!(data.len(), f.size as usize);
            assert_eq!(*data.last().unwrap(), tag(f.time / FRAME));
            assert_eq!(data[4] & 0x1f, if f.key { 5 } else { 1 });
        }
    }

    #[test]
    fn a_high_bitrate_keeps_the_whole_window() {
        // 8 MB/s for 40 s would have hit the old 128 MiB cap at 16 s.
        let mut rec = Rec::new("bitrate", 30, false);
        rec.feed(40, 50, 320_000, 0x55);
        let clip = rec.ring.clip().unwrap();
        assert!(span(&clip) >= 30 * SECOND - 2 * FRAME, "covers {} ns", span(&clip));
    }

    #[test]
    fn a_short_recording_is_kept_whole() {
        let mut rec = Rec::new("short", 30, false);
        rec.feed(4, 50, 100, 0x55);
        let clip = rec.ring.clip().unwrap();
        assert_eq!(clip.frames[0].time, 0);
        // The last second is still with the writer.
        assert!((70..100).contains(&clip.frames.len()), "{} frames", clip.frames.len());
    }

    #[test]
    fn there_is_no_clip_before_the_first_fragment() {
        let mut rec = Rec::new("early", 30, false);
        assert!(rec.ring.clip().is_err());
        rec.feed(1, 50, 100, 0x55);
        assert!(rec.ring.clip().is_err(), "nothing has reached the file");
    }

    #[test]
    fn a_new_stream_starts_an_empty_ring() {
        let mut rec = Rec::new("old", 10, false);
        rec.feed(5, 25, 100, 0x11);
        assert!(rec.ring.clip().is_ok());
        // The encoder changed: a new file, and the old pictures cannot be joined to it.
        let new = path("new");
        let small = VideoTrack { w: 32, h: 32, codec: Default::default() };
        let mut mp4 = Mp4Writer::create(&new, small, vec![]).unwrap();
        rec.ring.begin(small, &mut mp4);
        mem_finish(std::mem::replace(&mut rec.mp4, mp4), rec.frame * FRAME);
        assert!(rec.ring.clip().is_err());
        rec.feed(5, 25, 100, 0x22);
        let clip = rec.ring.clip().unwrap();
        assert!(clip.frames[0].key && clip.frames[0].time >= 5 * SECOND, "starts at {} ns", clip.frames[0].time);
        assert!(clip.frames.iter().all(|f| bytes(&clip, f)[5] == 0x22), "only the new file's pictures");
        let saved = path("new-clip");
        clip.save(&saved).unwrap();
        assert!(fs::metadata(&*saved).unwrap().len() > 0);
    }

    fn mem_finish(mp4: Mp4Writer, end: i64) {
        mp4.finish(end).unwrap();
    }

    #[test]
    fn the_audio_starts_one_packet_before_the_first_key_frame() {
        let mut rec = Rec::new("preroll", 10, true);
        rec.feed(60, 50, 100, 0x55);
        let clip = rec.ring.clip().unwrap();
        let v0 = clip.frames[0].time;
        let first = clip.sound[0][0].time;
        assert!(first <= v0 - 1024 * SECOND / 48_000, "decoder preroll");
        assert!(first > v0 - 3 * 1024 * SECOND / 48_000, "no more than needed: {}", v0 - first);
        // The samples before the key frame are hidden by the edit list.
        assert_eq!(i64::from(clip.tracks[0].priming), (v0 - first) * 48_000 / SECOND);
        // Contiguous packets, and the ring did not keep the minute.
        let tags: Vec<u8> = clip.sound[0].iter().map(|s| bytes(&clip, s)[0]).collect();
        assert!(tags.windows(2).all(|w| w[1] == w[0].wrapping_add(1)));
        assert!(tags.len() < 14 * 48_000 / 1024);
    }

    /// The numbers ffprobe reads from `path`.
    fn probe(ffprobe: &str, path: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new(ffprobe).args(["-v", "error"]).args(args).arg(path).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn saves_a_file_that_starts_at_zero_with_both_tracks_while_the_recording_goes_on() {
        let mut rec = Rec::new("live", 5, true);
        rec.feed(20, 25, 300, 0x55);
        let saved = path("live-clip");
        let clip = rec.ring.clip().unwrap();
        clip.save(&saved).unwrap();
        assert!(clip.save(&saved).is_err(), "never overwrites");
        // The recording is not harmed: it goes on, and a crash after the save still leaves it recoverable.
        rec.feed(5, 25, 300, 0x55);
        let Rec { ring, mp4, path: recording, .. } = rec;
        drop((ring, mp4));
        assert!(recover(&recording).unwrap(), "the unfinished recording is completed");
        let Some(ffprobe) = crate::testing::tool("ffprobe") else { return };
        let count =
            ["-select_streams", "v", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"];
        let n = |p: &Path| probe(&ffprobe, p, &count).trim().parse::<usize>().unwrap();
        assert_eq!(n(&saved), clip.frames.len());
        assert_eq!(n(&recording), 25 * 25 - 1, "every picture but the one the writer still held");
        let starts = probe(&ffprobe, &saved, &["-show_entries", "stream=start_time", "-of", "csv=p=0"]);
        assert_eq!(starts.lines().count(), 2);
        assert!(starts.lines().all(|s| s.parse::<f64>().unwrap().abs() < 0.001), "{starts}");
    }

    #[test]
    fn a_finished_recording_cannot_be_read_back() {
        let mut rec = Rec::new("done", 5, false);
        rec.feed(5, 25, 100, 0x55);
        let Rec { ring, mp4, path: _path, .. } = rec;
        mp4.finish(5 * SECOND).unwrap();
        assert!(ring.clip().is_err());
    }
}
