//! Crash-tolerant MP4 writing.
//!
//! While recording, the file is a fragmented MP4, so everything up to the last flushed fragment
//! survives a crash. `finish` appends a regular index and turns the fragments into one plain
//! `mdat`, so the result is an ordinary MP4 without rewriting any media ("hybrid MP4").
//!
//! ```text
//! ftyp | free (16 B) | moov (init) | moof mdat | moof mdat | ... | moov (final)     while recording / crashed
//! ftyp | mdat (64-bit size, covers the init moov and all fragments)  | moov (final) after finish
//! ```
//!
//! Finishing writes the final moov first, syncs, and only then rewrites the 16 reserved bytes into the
//! `mdat` header. A crash before that leaves a fragmented file that players read (they skip the second
//! moov) and `recover` completes; a crash after it leaves the finished file.
//!
//! Index memory is about 4 bytes per sample plus 16 per fragment: at 60 fps with 48 kHz AAC that is
//! 0.86 MB (video sizes) + 0.68 MB (audio sizes) + about 0.1 MB (chunks, key frames) per hour, plus 8 bytes
//! per frame whose duration differs from its predecessor's (at most 1.7 MB per hour).

mod av1;
pub(crate) mod avc;
mod boxes;
mod exact;
mod index;
mod live;
mod recover;
pub mod shrink;
mod slice;
mod splice;
mod sps;
mod trim;

use crate::{
    Error, Result,
    audio::Codec,
    video::{VideoCodec, VideoPacket},
};
use avc::Params;
use boxes::{FTYP_LEN, Kind, MOVIE_SCALE, Run, Track};
use index::{Sample, Samples};
use live::Live;
use slice::Stream;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    mem,
    path::{Path, PathBuf},
};

pub use live::{Reader, Source};
pub use recover::recover;
pub(crate) use splice::Each;
pub use trim::{length, still, trim};

/// Has `write` make a file under a temporary name next to `path` and gives it that name once it is complete, so
/// that quitting half way leaves nothing that looks like a recording. An existing file is never replaced.
/// `write` creates the file with `create_new` and removes it if it fails.
pub(crate) fn complete(path: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let mut part = path.as_os_str().to_owned();
    // The process id keeps what an earlier run left behind out of the way.
    part.push(format!(".{}.part", std::process::id()));
    let part = PathBuf::from(part);
    write(&part)?;
    // Taking the name first works on every file system; a rename alone would replace someone's file.
    let done = File::create_new(path)
        .map(drop)
        .and_then(|()| retried(|| fs::rename(&part, path)).inspect_err(|_| drop(fs::remove_file(path))));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(done?)
}

/// A sync client or a virus scanner may hold a file that was just written for a moment: tries again for 1.5 s.
fn retried(mut rename: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for wait in [100, 200, 400, 800] {
        if rename().is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
    }
    rename()
}

/// A fragment ends at every key frame, and when it holds this much video or audio.
const FRAGMENT_TICKS: u64 = MOVIE_SCALE as u64;
/// How often the fragments are forced to the disk.
const SYNC_TICKS: u64 = 10 * FRAGMENT_TICKS;
/// Audio that arrives before the first key frame waits in memory, at most this many packets (~21 s).
const MAX_EARLY_AUDIO: usize = 1024;
/// The mix, the microphone and the system sound.
pub const MAX_AUDIO: usize = 3;

#[derive(Clone, Copy)]
pub struct VideoTrack {
    pub w: u32,
    pub h: u32,
    pub codec: VideoCodec,
}

/// What a key frame says about the stream: the SPS and PPS, or the sequence header OBU.
#[derive(PartialEq)]
enum Config {
    Avc(Params),
    Av1(Vec<u8>),
}

impl Config {
    fn is_empty(&self) -> bool {
        match self {
            Self::Avc(p) => p.is_empty(),
            Self::Av1(h) => h.is_empty(),
        }
    }
}

/// AAC-LC (1024 samples per packet) or Opus (960). The first track of a file is the one players play; the
/// others (at most `MAX_AUDIO`) are listed but not enabled.
#[derive(Clone)]
pub struct AudioTrack {
    pub rate: u32,
    pub channels: u16,
    /// AudioSpecificConfig, or the body of the `dOps` box.
    pub config: Vec<u8>,
    /// Samples the encoder emits before the first real one; hidden with an edit list.
    pub priming: u32,
    pub codec: Codec,
}

/// What the writer needs from a file; a trait so that tests can run out of disk space.
trait Sink: Write + Seek {
    fn truncate(&mut self, len: u64) -> io::Result<()>;
    fn sync(&mut self) -> io::Result<()>;
    fn release(&mut self) {}
    /// Where the file can be read back while it is written; only a real file can.
    fn source(&self, _entry: Vec<u8>) -> Option<Source> {
        None
    }
}

impl Sink for File {
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.sync_all()
    }

    /// Closing is not enough on Unix: a child process that is just starting may still hold a copy of the descriptor.
    fn release(&mut self) {
        let _ = self.unlock();
    }
}

#[cfg(test)]
struct NoDisk;

#[cfg(test)]
impl Write for NoDisk {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("the disk is gone"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
impl Seek for NoDisk {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Ok(0)
    }
}

#[cfg(test)]
impl Sink for NoDisk {
    fn truncate(&mut self, _: u64) -> io::Result<()> {
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        Err(io::Error::other("the disk is gone"))
    }
}

/// Writes `bufs` at `at`. On failure the file is cut back to `at`, so it ends at a complete fragment.
fn write_all(out: &mut dyn Sink, at: u64, bufs: &[&[u8]]) -> io::Result<()> {
    out.seek(SeekFrom::Start(at))?;
    let done = bufs.iter().try_for_each(|b| out.write_all(b));
    if done.is_err() {
        let _ = out.truncate(at).and_then(|()| out.seek(SeekFrom::Start(at)).map(drop));
    }
    done
}

/// Appends the final index to a file whose fragments end at `end`, then makes the fragments one `mdat`.
fn seal(out: &mut dyn Sink, tracks: &[Track], samples: &[&Samples], end: u64, ticks: u64) -> Result<()> {
    write_all(out, end, &[&boxes::final_moov(tracks, samples, ticks)])?;
    out.sync()?;
    out.seek(SeekFrom::Start(FTYP_LEN))?;
    out.write_all(&boxes::mdat_header(end - FTYP_LEN))?;
    out.sync()?;
    Ok(())
}

fn err(detail: &'static str) -> Error {
    Error::platform("mp4", detail)
}

fn ticks(ns: i64) -> u64 {
    ((ns.max(0) as u128 * u128::from(MOVIE_SCALE) + 500_000_000) / 1_000_000_000) as u64
}

/// The newest video sample; its duration is known once the next one arrives.
struct Held {
    t: u64,
    key: bool,
    /// Its bytes are the tail of the video lane's `data`, after the pending samples.
    size: u32,
}

/// Samples waiting for the next fragment.
#[derive(Default)]
struct Lane {
    index: Samples,
    pending: Vec<Sample>,
    data: Vec<u8>,
}

impl Lane {
    /// The bytes of the pending samples; `data` may go on with a sample that is not pending yet.
    fn ready(&self) -> usize {
        self.pending.iter().map(|s| s.size as usize).sum()
    }
}

/// Exists once the first key frame has fixed the stream parameters and the header is on disk.
struct Started {
    tracks: Vec<Track>,
    /// None when the samples come ready-made from another recording (`create_from`).
    config: Option<Config>,
    /// How to read its slice headers; None for AV1.
    stream: Option<Stream>,
}

/// Where a sample went: byte `at` in the file, `size` bytes. `lane` 0 is video, then the audio tracks.
pub struct Placed {
    pub lane: usize,
    pub at: u64,
    pub size: u32,
}

pub struct Mp4Writer {
    out: Box<dyn Sink>,
    video: VideoTrack,
    audio: Vec<AudioTrack>,
    started: Option<Started>,
    /// Video, then the audio tracks.
    lanes: Vec<Lane>,
    held: Option<Held>,
    last_pts: i64,
    seq: u32,
    /// Length of the file up to the last complete fragment.
    end: u64,
    /// Video ticks on disk at the last sync.
    synced: u64,
    failed: Option<io::ErrorKind>,
    /// Filled by `flush` for the replay, which takes it with `placed`.
    placed: Option<Vec<Placed>>,
}

impl Drop for Mp4Writer {
    fn drop(&mut self) {
        self.out.release();
    }
}

impl Mp4Writer {
    /// From now on the disk refuses everything, for tests of a final write that fails.
    #[cfg(test)]
    pub(crate) fn lose_disk(&mut self) {
        self.out = Box::new(NoDisk);
    }

    pub fn create(path: &Path, video: VideoTrack, audio: Vec<AudioTrack>) -> Result<Self> {
        if audio.len() > MAX_AUDIO {
            return Err(err("too many audio tracks"));
        }
        // Readable too: the replay reads the recording back. Never overwrites a recording.
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
        // Keeps `recover` in another instance of the application away from the live file. Some network drives know no locks.
        let _ = file.try_lock();
        Ok(Self::new(Box::new(Live::new(file)), video, audio))
    }

    /// A file for samples cut from another recording, whose video sample entry is `entry`; feed it with
    /// `sample` instead of `video`.
    pub fn create_from(path: &Path, video: VideoTrack, audio: Vec<AudioTrack>, entry: Vec<u8>) -> Result<Self> {
        let mut w = Self::create(path, video, audio)?;
        w.write_header(entry, None)?;
        Ok(w)
    }

    /// Starts listing where samples land on disk, for `placed`.
    pub fn watch(&mut self) {
        self.placed.get_or_insert_default();
    }

    /// The samples written since the last call, in the order they were given.
    pub fn placed(&mut self) -> Vec<Placed> {
        self.placed.as_mut().map(mem::take).unwrap_or_default()
    }

    /// How to read the file back; None until the first key frame has started it.
    pub fn source(&self) -> Option<Source> {
        self.out.source(self.started.as_ref()?.tracks[0].entry.clone())
    }

    fn new(out: Box<dyn Sink>, video: VideoTrack, audio: Vec<AudioTrack>) -> Self {
        Self {
            out,
            video,
            started: None,
            lanes: (0..=audio.len()).map(|_| Lane::default()).collect(),
            audio,
            held: None,
            last_pts: i64::MIN,
            seq: 0,
            end: 0,
            synced: 0,
            failed: None,
            placed: None,
        }
    }

    /// Packets must arrive with strictly increasing pts; the first must be a key frame.
    pub fn video(&mut self, packet: &VideoPacket) -> Result<()> {
        self.check()?;
        let mark = self.lanes[0].data.len();
        let added = self.convert_and_add(packet, mark);
        if added.is_err() {
            self.lanes[0].data.truncate(mark); // the sample is not part of the file
        }
        added
    }

    /// Converts straight into the video lane, from `mark` on.
    fn convert_and_add(&mut self, packet: &VideoPacket, mark: usize) -> Result<()> {
        let data = &mut self.lanes[0].data;
        let config = match self.video.codec {
            VideoCodec::H264 => Config::Avc(avc::convert(&packet.data, data)?),
            VideoCodec::Av1 => Config::Av1(av1::convert(&packet.data, data)?),
        };
        match &self.started {
            None if !packet.key => return Err(err("the first video packet must be a key frame")),
            None => self.start(config)?,
            Some(s) if packet.key && !config.is_empty() && Some(&config) != s.config.as_ref() => {
                return Err(Error::StreamChanged);
            }
            Some(_) => {}
        }
        let stream = self.started.as_ref().and_then(|s| s.stream.as_ref());
        if let Some(stated) = stream.and_then(|s| s.stated(&self.lanes[0].data[mark..])) {
            self.lanes[0].data.truncate(mark);
            self.lanes[0].data.extend(stated);
        }
        self.add(packet.pts, packet.key, mark)
    }

    /// A picture in the form of the file (length-prefixed, no parameter sets), for a writer made by `create_from`.
    pub fn sample(&mut self, pts: i64, key: bool, data: &[u8]) -> Result<()> {
        self.check()?;
        if self.started.is_none() {
            return Err(err("not started from another recording"));
        }
        let mark = self.lanes[0].data.len();
        self.lanes[0].data.extend_from_slice(data);
        let added = self.add(pts, key, mark);
        if added.is_err() {
            self.lanes[0].data.truncate(mark);
        }
        added
    }

    /// The picture's bytes are in the video lane from `mark` on.
    fn add(&mut self, pts: i64, key: bool, mark: usize) -> Result<()> {
        if pts <= self.last_pts {
            return Err(err("video timestamps must increase"));
        }
        let size = (self.lanes[0].data.len() - mark) as u32; // before a flush moves the bytes
        // The first frame starts at media time 0 whatever its pts. Rounded absolute times keep the
        // durations free of accumulated error.
        let t = self.held.as_ref().map_or(0, |h| ticks(pts).max(h.t + 1));
        if let Some(h) = self.held.take() {
            let dur = t - h.t;
            self.commit(h, dur);
        }
        if !self.lanes[0].pending.is_empty() && (key || t - self.lanes[0].index.ticks >= FRAGMENT_TICKS) {
            self.flush()?;
        }
        self.held = Some(Held { t, key, size });
        self.last_pts = pts;
        Ok(())
    }

    /// One packet of audio track `track`. Audio is contiguous from media time 0, so packets need no timestamp.
    pub fn audio(&mut self, track: usize, packet: &[u8]) -> Result<()> {
        self.check()?;
        let t = self.audio.get(track).ok_or(err("no audio track"))?;
        let (rate, frame) = (t.rate, t.codec.frame() as u32);
        let lane = &mut self.lanes[track + 1];
        if self.started.is_none() && lane.pending.len() >= MAX_EARLY_AUDIO {
            return Err(err("no video key frame arrived"));
        }
        lane.pending.push(Sample { size: packet.len() as u32, dur: frame, key: true });
        lane.data.extend_from_slice(packet);
        if self.started.is_some() && lane.pending.len() as u64 * u64::from(frame) >= u64::from(rate) {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes the final index. `duration` (nanoseconds of media time) ends the last video frame.
    pub fn finish(mut self, duration: i64) -> Result<()> {
        let mut flushed = Ok(());
        if self.failed.is_none() {
            if let Some(h) = self.held.take() {
                let dur = ticks(duration).saturating_sub(h.t).max(1);
                self.commit(h, dur);
            }
            flushed = self.flush();
        }
        // After a failure the index covers what reached the disk, and the duration shrinks with it.
        let Some(started) = &self.started else {
            return Err(flushed.err().unwrap_or(err("no video was recorded")));
        };
        let samples: Vec<&Samples> = self.lanes.iter().map(|l| &l.index).collect();
        let sealed = seal(&mut *self.out, &started.tracks, &samples, self.end, self.lanes[0].index.ticks);
        flushed.and(sealed)
    }

    fn check(&self) -> Result<()> {
        self.failed.map_or(Ok(()), |kind| Err(io::Error::from(kind).into()))
    }

    /// Writes the header once the first key frame has fixed the stream parameters.
    fn start(&mut self, config: Config) -> Result<()> {
        let size = |v: u32| u16::try_from(v).map_err(|_| err("video size too large"));
        let (w, h) = (size(self.video.w)?, size(self.video.h)?);
        let entry = match &config {
            Config::Avc(p) => boxes::avc1(w, h, &avc::avcc(p)?),
            Config::Av1(header) => {
                let (config, coded) = av1::av1c(header)?;
                boxes::av01(w, h, coded, &config)
            }
        };
        self.write_header(entry, Some(config))
    }

    fn write_header(&mut self, entry: Vec<u8>, config: Option<Config>) -> Result<()> {
        let size = |v: u32| u16::try_from(v).map_err(|_| err("video size too large"));
        let (w, h) = (size(self.video.w)?, size(self.video.h)?);
        let mut tracks = vec![Track { id: 1, scale: MOVIE_SCALE, kind: Kind::Video { w, h, skip: 0 }, entry }];
        for (i, a) in self.audio.iter().enumerate() {
            let entry = match a.codec {
                Codec::Aac => boxes::mp4a(a.rate, a.channels, &a.config),
                Codec::Opus => boxes::opus(a.rate, a.channels, &a.config),
            };
            tracks.push(Track { id: i as u32 + 2, scale: a.rate, kind: Kind::Audio { priming: a.priming }, entry });
        }
        let header = boxes::header(&tracks);
        if let Err(e) = write_all(&mut *self.out, 0, &[&header]) {
            return Err(self.fail(e));
        }
        self.end = header.len() as u64;
        let stream = tracks[0].entry.get(86..).and_then(|boxes| recover::child(boxes, b"avcC")).and_then(Stream::new);
        self.started = Some(Started { tracks, config, stream });
        Ok(())
    }

    fn commit(&mut self, h: Held, dur: u64) {
        let lane = &mut self.lanes[0];
        let dur = u32::try_from(dur).unwrap_or(u32::MAX);
        lane.pending.push(Sample { size: h.size, dur, key: h.key });
    }

    /// Writes everything pending as one fragment.
    fn flush(&mut self) -> Result<()> {
        let Some(started) = &self.started else { return Ok(()) };
        let used: Vec<usize> = (0..started.tracks.len()).filter(|&i| !self.lanes[i].pending.is_empty()).collect();
        if used.is_empty() {
            return Ok(());
        }
        let mut runs: Vec<Run> = used
            .iter()
            .map(|&i| {
                let lane = &self.lanes[i];
                Run { id: started.tracks[i].id, dts: lane.index.ticks, samples: &lane.pending, offset: 0 }
            })
            .collect();
        // The moof does not change size when the offsets get their values.
        let mut at = boxes::moof(self.seq + 1, &runs).len() as u32 + 8;
        let first = at;
        for (run, &i) in runs.iter_mut().zip(&used) {
            run.offset = at;
            at += self.lanes[i].ready() as u32;
        }
        let moof = boxes::moof(self.seq + 1, &runs);
        let offsets: Vec<u32> = runs.iter().map(|r| r.offset).collect();
        let head = [&moof[..], &(at - first + 8).to_be_bytes(), b"mdat"].concat();
        let bufs: Vec<&[u8]> = [&head[..]].into_iter().chain(self.lanes.iter().map(|l| &l.data[..l.ready()])).collect();
        if let Err(e) = write_all(&mut *self.out, self.end, &bufs) {
            return Err(self.fail(e));
        }
        for (&i, offset) in used.iter().zip(offsets) {
            let lane = &mut self.lanes[i];
            let ready = lane.ready();
            let mut at = self.end + u64::from(offset);
            if let Some(log) = &mut self.placed {
                log.extend(lane.pending.iter().map(|s| {
                    at += u64::from(s.size);
                    Placed { lane: i, at: at - u64::from(s.size), size: s.size }
                }));
            }
            lane.index.chunks.push((self.end + u64::from(offset), lane.pending.len() as u32));
            lane.pending.drain(..).for_each(|s| lane.index.push(s));
            lane.data.drain(..ready);
        }
        self.seq += 1;
        self.end += u64::from(at);
        // Bounds what a power cut loses; the system alone may hold written data back for 30 s.
        if self.lanes[0].index.ticks - self.synced >= SYNC_TICKS {
            self.synced = self.lanes[0].index.ticks;
            let _ = self.out.sync(); // best effort: the data is written, and a failing disk fails the next write
        }
        Ok(())
    }

    /// Remembers that the disk refused data. What was pending is lost; the file ends at a complete fragment.
    fn fail(&mut self, e: io::Error) -> Error {
        self.failed = Some(e.kind());
        self.held = None;
        for lane in &mut self.lanes {
            lane.pending.clear();
            lane.data.clear();
        }
        e.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_is_tried_again_while_another_program_holds_the_file() {
        let tries = std::cell::Cell::new(0);
        let held = |until: u32| {
            tries.set(tries.get() + 1);
            if tries.get() > until { Ok(()) } else { Err(io::Error::from(io::ErrorKind::PermissionDenied)) }
        };
        assert!(retried(|| held(2)).is_ok());
        assert_eq!(tries.replace(0), 3);
        assert_eq!(retried(|| held(u32::MAX)).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tries.get(), 5, "and then it gives up");
    }
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    #[test]
    fn the_lock_ends_with_the_writer_while_a_starting_child_process_has_a_copy_of_the_file() {
        let path = std::env::temp_dir().join(format!("opr-lock-{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let file = File::create_new(&path).unwrap();
        file.try_lock().unwrap();
        let copy = file.try_clone().unwrap();
        let writer = Mp4Writer::new(Box::new(file), VideoTrack { w: 64, h: 64, codec: Default::default() }, Vec::new());
        assert!(File::open(&path).unwrap().try_lock().is_err(), "locked while it is being recorded");
        drop(writer);
        assert!(File::open(&path).unwrap().try_lock().is_ok(), "free once the writer is gone");
        drop(copy);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_file_gets_its_name_only_when_it_is_complete() {
        let dir = std::env::temp_dir().join(format!("opr-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cut.mp4");
        complete(&path, |part| {
            std::fs::write(part, b"whole")?;
            assert!(!path.exists(), "a half written file under the final name looks complete");
            Ok(())
        })
        .unwrap();
        assert!(complete(&path, |part| Ok(std::fs::write(part, b"other")?)).is_err(), "never overwrites");
        assert_eq!(std::fs::read(&path).unwrap(), b"whole");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A disk that holds `room` bytes in total; a write that does not fit is cut short and then fails.
    struct Disk {
        data: Rc<RefCell<Vec<u8>>>,
        room: Rc<Cell<usize>>,
        pos: usize,
        syncs: Rc<Cell<usize>>,
    }

    impl Write for Disk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let n = buf.len().min(self.room.get().saturating_sub(self.pos));
            if n == 0 && !buf.is_empty() {
                return Err(io::ErrorKind::StorageFull.into());
            }
            let mut data = self.data.borrow_mut();
            let len = data.len().max(self.pos + n);
            data.resize(len, 0);
            data[self.pos..self.pos + n].copy_from_slice(&buf[..n]);
            self.pos += n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Disk {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            let SeekFrom::Start(at) = to else { unimplemented!() };
            self.pos = at as usize;
            Ok(at)
        }
    }

    impl Sink for Disk {
        fn truncate(&mut self, len: u64) -> io::Result<()> {
            self.data.borrow_mut().truncate(len as usize);
            Ok(())
        }

        fn sync(&mut self) -> io::Result<()> {
            self.syncs.set(self.syncs.get() + 1);
            Ok(())
        }
    }

    /// The top-level box types; panics unless the boxes end exactly at the end of the data.
    fn top_level(mut b: &[u8]) -> Vec<String> {
        let mut kinds = Vec::new();
        while !b.is_empty() {
            let size = match u32::from_be_bytes(b[..4].try_into().unwrap()) {
                1 => u64::from_be_bytes(b[8..16].try_into().unwrap()) as usize,
                n => n as usize,
            };
            kinds.push(String::from_utf8(b[4..8].to_vec()).unwrap());
            b = &b[size..];
        }
        kinds
    }

    #[test]
    fn a_full_disk_leaves_a_playable_file_that_finish_completes() {
        let (data, room) = (Rc::new(RefCell::new(Vec::new())), Rc::new(Cell::new(3000)));
        let disk = Disk { data: data.clone(), room: room.clone(), pos: 0, syncs: Rc::default() };
        let mut w = Mp4Writer::new(Box::new(disk), VideoTrack { w: 16, h: 16, codec: Default::default() }, Vec::new());
        let packet = |i: i64| {
            let mut au =
                if i % 5 == 0 { vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0, 0, 0, 1, 0x68, 0xee] } else { vec![] };
            au.extend([0, 0, 0, 1, if i % 5 == 0 { 0x65 } else { 0x41 }]);
            au.extend([0x55; 300]);
            VideoPacket { pts: i * 40_000_000, key: i % 5 == 0, data: au }
        };
        let failure = (0..100).find_map(|i| w.video(&packet(i)).err()).expect("3000 bytes cannot hold 100 frames");
        assert!(matches!(failure, Error::Io(ref e) if e.kind() == io::ErrorKind::StorageFull));

        // The file ends with a complete fragment, so it plays as it is.
        let kinds = top_level(&data.borrow());
        assert_eq!(kinds[..3], ["ftyp", "free", "moov"]);
        assert!(kinds[3..].chunks(2).all(|c| c == ["moof", "mdat"]));
        let committed = (kinds.len() - 3) / 2 * 5;
        assert!(committed >= 5);

        // Once there is room again, finish writes an index for what is on disk.
        room.set(usize::MAX);
        assert!(w.video(&packet(99)).is_err(), "a failed writer stays failed");
        w.finish(1_000_000_000).unwrap();
        let bytes = data.borrow();
        assert_eq!(top_level(&bytes), ["ftyp", "mdat", "moov"]);
        // The first stsz belongs to the empty init segment inside the mdat.
        let stsz = bytes.windows(4).rposition(|w| w == b"stsz").unwrap();
        assert_eq!(u32::from_be_bytes(bytes[stsz + 12..stsz + 16].try_into().unwrap()) as usize, committed);
    }
    #[test]
    fn fragments_reach_the_disk_every_few_seconds_while_recording() {
        let syncs = Rc::new(Cell::new(0));
        let disk = Disk { data: Rc::default(), room: Rc::new(Cell::new(usize::MAX)), pos: 0, syncs: syncs.clone() };
        let mut w = Mp4Writer::new(Box::new(disk), VideoTrack { w: 16, h: 16, codec: Default::default() }, Vec::new());
        for i in 0..25 * 25 {
            let mut au =
                if i % 25 == 0 { vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0, 0, 0, 1, 0x68, 0xee] } else { vec![] };
            au.extend([0, 0, 0, 1, if i % 25 == 0 { 0x65 } else { 0x41 }, 0x55]);
            w.video(&VideoPacket { pts: i * 40_000_000, key: i % 25 == 0, data: au }).unwrap();
        }
        // 25 seconds: a power cut loses at most the last few seconds, not everything since the start.
        assert!((2..=3).contains(&syncs.get()), "{} syncs", syncs.get());
    }
}
