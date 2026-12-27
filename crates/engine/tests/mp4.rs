//! Writes a small H.264 + AAC clip with the MP4 writer, then checks the files with a box parser written
//! for this test and, when they are on PATH, with ffprobe and ffmpeg.

use opr_engine::{
    Error,
    audio::{Codec, opus_config},
    mp4::{AudioTrack, Mp4Writer, VideoTrack, recover, trim},
    video::{VideoCodec, VideoPacket},
};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
};

const H264: &[u8] = include_bytes!("data/video.h264");
const AAC: &[u8] = include_bytes!("data/audio.aac");
const PRIMING: u32 = 1024;

struct Clip {
    /// Annex B access units and whether they are key frames.
    video: Vec<(Vec<u8>, bool)>,
    /// What the file must contain for each: the length-prefixed slices.
    samples: Vec<Vec<u8>>,
    audio: Vec<Vec<u8>>,
    config: Vec<u8>,
}

fn nals(data: &[u8]) -> Vec<&[u8]> {
    let mut at: Vec<usize> = (0..data.len().saturating_sub(2)).filter(|&i| data[i..i + 3] == [0, 0, 1]).collect();
    at.push(data.len());
    at.windows(2)
        .map(|w| {
            let nal = &data[w[0] + 3..w[1]];
            &nal[..nal.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1)]
        })
        .collect()
}

fn clip() -> Clip {
    let starts: Vec<usize> = (0..H264.len() - 5).filter(|&i| H264[i..i + 5] == [0, 0, 0, 1, 9]).collect();
    let mut video = Vec::new();
    let mut samples = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let au = &H264[s..starts.get(k + 1).copied().unwrap_or(H264.len())];
        let mut sample = Vec::new();
        let mut key = false;
        for n in nals(au) {
            key |= n[0] & 0x1f == 5;
            if ![7, 8, 9].contains(&(n[0] & 0x1f)) {
                sample.extend((n.len() as u32).to_be_bytes());
                sample.extend(n);
            }
        }
        video.push((au.to_vec(), key));
        samples.push(sample);
    }
    // ADTS: 7 byte header, frame length in 13 bits.
    let (mut audio, mut at) = (Vec::new(), 0);
    while at + 7 <= AAC.len() {
        let len =
            (usize::from(AAC[at + 3] & 3) << 11) | (usize::from(AAC[at + 4]) << 3) | usize::from(AAC[at + 5] >> 5);
        audio.push(AAC[at + 7..at + len].to_vec());
        at += len;
    }
    let (object, rate, channels) = ((AAC[2] >> 6) + 1, (AAC[2] >> 2) & 15, ((AAC[2] & 1) << 2) | (AAC[3] >> 6));
    let config =
        ((u16::from(object) << 11) | (u16::from(rate) << 7) | (u16::from(channels) << 3)).to_be_bytes().to_vec();
    Clip { video, samples, audio, config }
}

/// Irregular frame times: the first frame is late, the others 20 to 48 ms apart.
fn pts(i: usize) -> i64 {
    (0..=i as i64)
        .map(|k| if k == 0 { 16_600_000 } else { 20_000_000 + (k * 37 % 29) * 1_000_000 + k * 7919 % 1000 * 1000 })
        .sum()
}

fn ticks(ns: i64) -> u64 {
    ((ns as i128 * 90_000 + 500_000_000) / 1_000_000_000) as u64
}

fn duration(clip: &Clip) -> i64 {
    pts(clip.video.len() - 1) + 25_000_000
}

fn writer(path: &Path, clip: &Clip) -> Mp4Writer {
    let audio =
        AudioTrack { rate: 48_000, channels: 1, config: clip.config.clone(), priming: PRIMING, codec: Codec::Aac };
    let _ = std::fs::remove_file(path); // left by an earlier run; the writer never overwrites
    Mp4Writer::create(path, VideoTrack { w: 96, h: 64, codec: Default::default() }, vec![audio]).unwrap()
}

/// Feeds every frame, and before each the audio packets that were due, like the session does.
fn feed(w: &mut Mp4Writer, clip: &Clip) {
    let mut next = 0;
    for (i, (data, key)) in clip.video.iter().enumerate() {
        while next < clip.audio.len() && (next as i64) * 1024 * 1_000_000_000 / 48_000 <= pts(i) {
            w.audio(0, &clip.audio[next]).unwrap();
            next += 1;
        }
        w.video(&VideoPacket { pts: pts(i), key: *key, data: data.clone() }).unwrap();
    }
    clip.audio[next..].iter().for_each(|p| w.audio(0, p).unwrap());
}

fn dir() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("mp4");
    fs::create_dir_all(&d).unwrap();
    d
}

fn finished(name: &str, clip: &Clip) -> PathBuf {
    let path = dir().join(name);
    let mut w = writer(&path, clip);
    feed(&mut w, clip);
    w.finish(duration(clip)).unwrap();
    path
}

/// A file as a crash leaves it: the writer is dropped without finish.
fn crashed(name: &str, clip: &Clip) -> PathBuf {
    let path = dir().join(name);
    let mut w = writer(&path, clip);
    feed(&mut w, clip);
    drop(w);
    path
}

// ---- an independent reader -------------------------------------------------------------------

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

fn boxes(mut b: &[u8]) -> Vec<(String, &[u8])> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let size = be32(b, 0) as usize;
        assert!(size >= 8 && size <= b.len(), "box of {size} bytes in {}", b.len());
        out.push((String::from_utf8(b[4..8].to_vec()).unwrap(), &b[8..size]));
        b = &b[size..];
    }
    out
}

fn get<'a>(b: &'a [u8], path: &str) -> &'a [u8] {
    path.split('/')
        .fold(b, |b, name| boxes(b).into_iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}")).1)
}

#[derive(Default)]
struct Trak {
    entry: String,
    deltas: Vec<u32>,
    sync: Vec<u32>,
    /// (offset, size) of every sample.
    at: Vec<(u64, u32)>,
    edit: Option<(u64, u64)>,
    co64: bool,
    /// The tkhd flags (1 enabled, 2 in the movie) and alternate group.
    flags: u32,
    group: u16,
}

struct Mp4 {
    tracks: Vec<Trak>,
    mdat: (u64, u64),
    moov_at: u64,
}

fn parse(path: &Path) -> Mp4 {
    let mut f = File::open(path).unwrap();
    let len = f.metadata().unwrap().len();
    let (mut pos, mut mdat, mut moov) = (0, (0, 0), None);
    while pos < len {
        let mut h = [0; 16];
        f.seek(SeekFrom::Start(pos)).unwrap();
        let n = f.read(&mut h).unwrap();
        let (size, hlen) = if be32(&h, 0) == 1 { (be64(&h, 8), 16) } else { (u64::from(be32(&h, 0)), 8) };
        assert!(size >= hlen && pos + size <= len && n >= 8, "bad top-level box at {pos}");
        match &h[4..8] {
            b"mdat" => mdat = (pos + hlen, pos + size),
            b"moov" => moov = Some(pos),
            _ => {}
        }
        pos += size;
    }
    let moov_at = moov.expect("no moov");
    let mut buf = vec![0; (len - moov_at) as usize];
    f.seek(SeekFrom::Start(moov_at)).unwrap();
    f.read_exact(&mut buf).unwrap();
    let tracks = boxes(get(&buf, "moov")).into_iter().filter(|(n, _)| n == "trak").map(|(_, t)| trak(t)).collect();
    Mp4 { tracks, mdat, moov_at }
}

fn trak(t: &[u8]) -> Trak {
    let stbl = get(t, "mdia/minf/stbl");
    let table = |name: &str| {
        let b = get(stbl, name);
        (b[8..].to_vec(), be32(b, 4) as usize)
    };
    let (stts, n) = table("stts");
    let deltas = (0..n).flat_map(|i| vec![be32(&stts, i * 8 + 4); be32(&stts, i * 8) as usize]).collect();
    let sync = boxes(stbl)
        .iter()
        .find(|b| b.0 == "stss")
        .map_or(vec![], |b| (0..be32(b.1, 4) as usize).map(|i| be32(b.1, 8 + i * 4)).collect());
    let (stsc, n) = table("stsc");
    let per_chunk: Vec<(u32, u32)> = (0..n).map(|i| (be32(&stsc, i * 12), be32(&stsc, i * 12 + 4))).collect();
    let sizes = get(stbl, "stsz");
    let sizes: Vec<u32> = (0..be32(sizes, 8) as usize).map(|i| be32(sizes, 12 + i * 4)).collect();
    let boxes_ = boxes(stbl);
    let co64 = boxes_.iter().any(|b| b.0 == "co64");
    let co = boxes_.iter().find(|b| b.0 == "co64" || b.0 == "stco").unwrap().1;
    let chunks: Vec<u64> = (0..be32(co, 4) as usize)
        .map(|i| if co64 { be64(co, 8 + i * 8) } else { u64::from(be32(co, 8 + i * 4)) })
        .collect();
    let mut at = Vec::new();
    for (c, &offset) in chunks.iter().enumerate() {
        let n = per_chunk.iter().rev().find(|r| r.0 as usize <= c + 1).unwrap().1;
        let mut o = offset;
        for _ in 0..n {
            let size = sizes[at.len()];
            at.push((o, size));
            o += u64::from(size);
        }
    }
    assert_eq!(at.len(), sizes.len());
    let edit = boxes(t).iter().find(|b| b.0 == "edts").map(|e| {
        let l = get(e.1, "elst");
        assert_eq!(be32(l, 4), 1);
        (u64::from(be32(l, 8)), u64::from(be32(l, 12)))
    });
    let tkhd = get(t, "tkhd");
    let entry = String::from_utf8(get(stbl, "stsd")[12..16].to_vec()).unwrap();
    Trak {
        entry,
        deltas,
        sync,
        at,
        edit,
        co64,
        flags: be32(tkhd, 0) & 0xff_ffff,
        group: u16::from_be_bytes([tkhd[34], tkhd[35]]),
    }
}

fn read(path: &Path, at: u64, n: u32) -> Vec<u8> {
    let mut f = File::open(path).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    let mut b = vec![0; n as usize];
    f.read_exact(&mut b).unwrap();
    b
}

/// Everything a finished file with `frames` video samples and `packets` audio packets must satisfy.
/// `end` is the duration in ns that ends the last video frame.
fn check(path: &Path, clip: &Clip, frames: usize, packets: usize, end: i64) -> Mp4 {
    let m = parse(path);
    let head = read(path, 0, 48);
    assert_eq!(
        (&head[4..8], be32(&head, 32), &head[36..40], be64(&head, 40)),
        (&b"ftyp"[..], 1, &b"mdat"[..], m.mdat.1 - 32)
    );
    assert_eq!(m.mdat.1, m.moov_at, "the mdat ends where the final moov starts");
    let (v, a) = (&m.tracks[0], &m.tracks[1]);
    assert_eq!((v.entry.as_str(), a.entry.as_str()), ("avc1", "mp4a"));
    assert_eq!((v.at.len(), v.deltas.len(), a.at.len()), (frames, frames, packets));
    let expected: Vec<u64> = (0..frames).map(|i| if i == 0 { 0 } else { ticks(pts(i)) }).collect();
    let dts: Vec<u64> = v
        .deltas
        .iter()
        .scan(0, |t, &d| {
            let r = *t;
            *t += u64::from(d);
            Some(r)
        })
        .collect();
    assert_eq!(dts, expected, "decode times are the rounded pts, the first frame starts at 0");
    let total: u64 = v.deltas.iter().map(|&d| u64::from(d)).sum();
    assert_eq!(total, ticks(end).max(expected[frames - 1] + 1));
    let keys: Vec<u32> = (0..frames).filter(|&i| clip.video[i].1).map(|i| i as u32 + 1).collect();
    assert_eq!(v.sync, keys);
    for (i, &(at, size)) in v.at.iter().enumerate() {
        assert!(at >= m.mdat.0 && at + u64::from(size) <= m.mdat.1);
        assert_eq!(read(path, at, size), clip.samples[i], "video sample {i}");
    }
    for (i, &(at, size)) in a.at.iter().enumerate() {
        assert_eq!(read(path, at, size), clip.audio[i], "audio packet {i}");
    }
    assert!(a.deltas.iter().all(|&d| d == 1024));
    let audio_ticks = (packets as u64 * 1024 - u64::from(PRIMING)) * 90_000 / 48_000;
    assert_eq!(a.edit, Some((audio_ticks.min(total), u64::from(PRIMING))), "audio is cut to the video duration");
    m
}

// ---- ffprobe and ffmpeg ----------------------------------------------------------------------

fn tool(name: &str, args: &[&str], path: &Path) -> Option<(bool, String)> {
    let out = Command::new(name).args(args).arg(path).output().ok()?;
    Some((out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()))
}

/// Decodes everything and stops at the first error. Returns what ffmpeg complained about: empty if all is
/// well, and also if ffmpeg is not installed.
fn decode_errors(path: &Path) -> String {
    // Without these options ffmpeg rounds the timestamps of irregular frames to milliseconds and complains.
    let args = ["-v", "error", "-xerror", "-i"];
    let out = ["-enc_time_base:v", "1:90000", "-fps_mode", "passthrough", "-f", "null", "-"];
    let Ok(out) = Command::new("ffmpeg").args(args).arg(path).args(out).output() else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() || !text.is_empty() { text } else { "ffmpeg failed".into() }
}

fn probe(path: &Path, stream: &str, fields: &str) -> Option<Vec<Vec<String>>> {
    let (ok, out) =
        tool("ffprobe", &["-v", "error", "-select_streams", stream, "-show_entries", fields, "-of", "csv=p=0"], path)?;
    assert!(ok, "ffprobe: {out}");
    Some(out.lines().map(|l| l.split(',').map(str::to_owned).collect()).collect())
}

fn check_with_ffmpeg(path: &Path, frames: usize, packets: usize, end: Option<i64>) {
    let Some(rows) = probe(path, "v:0", "packet=pts,dts,duration") else { return };
    assert_eq!(rows.len(), frames);
    for (i, r) in rows.iter().enumerate() {
        let want = if i == 0 { 0 } else { ticks(pts(i)) };
        assert_eq!((r[0].parse::<u64>().unwrap(), r[1].parse::<u64>().unwrap()), (want, want), "frame {i}");
    }
    assert_eq!(probe(path, "a:0", "packet=pts").unwrap().len(), packets);
    assert_eq!(decode_errors(path), "", "{}", path.display());
    let args = [
        "-v",
        "error",
        "-count_frames",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=nb_read_frames",
        "-of",
        "csv=p=0",
    ];
    assert_eq!(tool("ffprobe", &args, path).unwrap().1.trim().parse::<usize>().unwrap(), frames);
    let (_, out) =
        tool("ffprobe", &["-v", "error", "-show_entries", "stream=start_time", "-of", "csv=p=0"], path).unwrap();
    let starts: Vec<f64> = out.lines().map(|l| l.parse().unwrap()).collect();
    assert!(starts.iter().all(|&s| s.abs() < 0.001), "audio and video both start at 0: {starts:?}");
    if let Some(end) = end {
        let (_, out) =
            tool("ffprobe", &["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"], path).unwrap();
        assert!((out.trim().parse::<f64>().unwrap() - end as f64 / 1e9).abs() < 0.001, "duration {out}");
    }
}

// ---- tests -----------------------------------------------------------------------------------

struct Frag {
    start: usize,
    end: usize,
    /// Video and audio samples in this and all earlier fragments.
    video: usize,
    audio: usize,
}

/// Walks the fragments of an unfinished file with its own parser.
fn fragments(b: &[u8]) -> Vec<Frag> {
    let mut at = 48 + be32(b, 48) as usize;
    let (mut video, mut audio, mut out) = (0, 0, Vec::new());
    while at + 8 <= b.len() && &b[at + 4..at + 8] == b"moof" {
        let moof = be32(b, at) as usize;
        let end = at + moof + be32(b, at + moof) as usize;
        for (_, traf) in boxes(&b[at + 8..at + moof]).iter().filter(|x| x.0 == "traf") {
            let count = be32(get(traf, "trun"), 4) as usize;
            if be32(get(traf, "tfhd"), 4) == 1 { video += count } else { audio += count }
        }
        out.push(Frag { start: at, end, video, audio });
        at = end;
    }
    out
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn cut(name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir().join(name);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn finished_file_has_a_complete_index_and_plays() {
    let clip = clip();
    let path = finished("plain.mp4", &clip);
    let m = check(&path, &clip, clip.video.len(), clip.audio.len(), duration(&clip));
    assert!(!m.tracks[0].co64);
    check_with_ffmpeg(&path, clip.video.len(), clip.audio.len(), Some(duration(&clip)));
}

/// An Opus track (packets are stand-ins; the writer never looks inside them): the sample entry,
/// the `dOps` box, 960-sample durations and the pre-skip edit, finished and after a crash.
#[test]
fn opus_audio_gets_its_own_entry_and_survives_recovery() {
    let clip = clip();
    let config = opus_config(2, 312, 48_000);
    let packets: Vec<Vec<u8>> = (0..80u8).map(|i| vec![0xFC, i, i ^ 5, 7]).collect();
    let make = |name: &str, finish: bool| {
        let path = dir().join(name);
        let _ = fs::remove_file(&path);
        let audio = AudioTrack { rate: 48_000, channels: 2, config: config.clone(), priming: 312, codec: Codec::Opus };
        let mut w =
            Mp4Writer::create(&path, VideoTrack { w: 96, h: 64, codec: Default::default() }, vec![audio]).unwrap();
        let mut next = 0;
        for (i, (data, key)) in clip.video.iter().enumerate() {
            while next < packets.len() && (next as i64) * 960 * 1_000_000_000 / 48_000 <= pts(i) {
                w.audio(0, &packets[next]).unwrap();
                next += 1;
            }
            w.video(&VideoPacket { pts: pts(i), key: *key, data: data.clone() }).unwrap();
        }
        packets[next..].iter().for_each(|p| w.audio(0, p).unwrap());
        if finish {
            w.finish(duration(&clip)).unwrap()
        } else {
            drop(w)
        }
        path
    };
    let looks_right = |path: &Path| {
        let a = &parse(path).tracks[1];
        assert_eq!(a.entry, "Opus");
        assert!(a.deltas.iter().all(|&d| d == 960), "{:?}", a.deltas);
        assert_eq!(a.edit.map(|e| e.1), Some(312));
        let bytes = fs::read(path).unwrap();
        let want: Vec<u8> = [&(config.len() as u32 + 8).to_be_bytes()[..], b"dOps", &config].concat();
        assert!(bytes.windows(want.len()).any(|w| w == want), "dOps box");
        a.at.len()
    };
    assert_eq!(looks_right(&make("opus.mp4", true)), packets.len());
    let crashed = make("opus-crash.mp4", false);
    assert!(recover(&crashed).unwrap());
    assert!(looks_right(&crashed) > 0);
}

/// The mix plus a microphone and a system track (shorter, so that the tracks can be told apart): all three
/// are written and survive recovery, and only the first is enabled, so that players do not mix them.
#[test]
fn extra_audio_tracks_are_listed_decoded_and_recovered_but_only_the_first_is_enabled() {
    let clip = clip();
    let n = clip.audio.len();
    let lens = [n, n - 10, n - 20];
    let make = |name: &str, finish: bool| {
        let path = dir().join(name);
        let _ = fs::remove_file(&path);
        let track = || AudioTrack {
            rate: 48_000,
            channels: 1,
            config: clip.config.clone(),
            priming: PRIMING,
            codec: Codec::Aac,
        };
        let mut w = Mp4Writer::create(
            &path,
            VideoTrack { w: 96, h: 64, codec: Default::default() },
            vec![track(), track(), track()],
        )
        .unwrap();
        let mut next = 0;
        let due = |next: usize, i: usize| (next as i64) * 1024 * 1_000_000_000 / 48_000 <= pts(i);
        for (i, (data, key)) in clip.video.iter().enumerate() {
            while next < n && due(next, i) {
                (0..3).filter(|&k| next < lens[k]).for_each(|k| w.audio(k, &clip.audio[next]).unwrap());
                next += 1;
            }
            w.video(&VideoPacket { pts: pts(i), key: *key, data: data.clone() }).unwrap();
        }
        (0..3).for_each(|k| clip.audio[next.min(lens[k])..lens[k]].iter().for_each(|p| w.audio(k, p).unwrap()));
        if finish {
            w.finish(duration(&clip)).unwrap()
        } else {
            drop(w)
        }
        path
    };
    let looks_right = |path: &Path, whole: bool| {
        let m = parse(path);
        assert_eq!(m.tracks.len(), 4);
        assert_eq!(m.tracks.iter().map(|t| t.entry.as_str()).collect::<Vec<_>>(), ["avc1", "mp4a", "mp4a", "mp4a"]);
        assert_eq!(
            m.tracks.iter().map(|t| t.flags).collect::<Vec<_>>(),
            [3, 3, 2, 2],
            "enabled, then in the movie only"
        );
        assert_eq!(
            m.tracks.iter().map(|t| t.group).collect::<Vec<_>>(),
            [0, 1, 1, 1],
            "one group, so that players pick one"
        );
        for (k, a) in m.tracks[1..].iter().enumerate() {
            assert!(!a.at.is_empty() && (!whole || a.at.len() == lens[k]), "track {k}: {} packets", a.at.len());
            for (i, &(at, size)) in a.at.iter().enumerate() {
                assert_eq!(read(path, at, size), clip.audio[i], "track {k} packet {i}");
            }
            assert_eq!(a.edit.map(|e| e.1), Some(u64::from(PRIMING)));
        }
        m
    };
    let path = make("three-audio.mp4", true);
    looks_right(&path, true);
    if let Some(rows) = probe(&path, "a", "stream=index:stream_disposition=default") {
        assert_eq!(rows, [["1", "1"], ["2", "0"], ["3", "0"]], "ffprobe: only the first audio stream is the default");
        for (k, len) in lens.iter().enumerate() {
            assert_eq!(probe(&path, &format!("a:{k}"), "packet=pts").unwrap().len(), *len);
            let out = Command::new("ffmpeg")
                .args(["-v", "error", "-xerror", "-i"])
                .arg(&path)
                .args(["-map", &format!("0:a:{k}"), "-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                out.status.success() && out.stderr.is_empty(),
                "track {k}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let crashed = make("three-audio-crash.mp4", false);
    assert!(recover(&crashed).unwrap());
    looks_right(&crashed, false);
    assert_eq!(decode_errors(&crashed), "");
}

#[test]
fn crashed_file_plays_and_recovery_completes_it() {
    let clip = clip();
    let path = crashed("crash.mp4", &clip);
    let frags = fragments(&fs::read(&path).unwrap());
    let last = frags.last().unwrap();
    assert!(frags.len() >= 8, "{} fragments", frags.len());
    assert_eq!(last.end as u64, fs::metadata(&path).unwrap().len());
    assert!(last.video < clip.video.len(), "the newest frame is still waiting for its duration");
    assert_eq!(decode_errors(&path), "", "the crashed file");
    assert!(recover(&path).unwrap());
    check(&path, &clip, last.video, last.audio, pts(last.video));
    check_with_ffmpeg(&path, last.video, last.audio, None);
    let bytes = fs::read(&path).unwrap();
    assert!(!recover(&path).unwrap());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn cut_files_recover_to_the_last_complete_fragment() {
    let clip = clip();
    let bytes = fs::read(crashed("cuts-source.mp4", &clip)).unwrap();
    let frags = fragments(&bytes);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let cuts: Vec<usize> = frags.iter().map(|f| f.end).chain((0..40).map(|_| rng.below(bytes.len()))).collect();
    for (k, &at) in cuts.iter().enumerate() {
        let path = cut("cuts.mp4", &bytes[..at]);
        let boundary = frags.iter().rev().find(|f| f.end <= at);
        if k < frags.len() {
            assert_eq!(decode_errors(&path), "", "cut at fragment end {at}");
        }
        let Some(f) = boundary else {
            assert!(recover(&path).is_err(), "cut at {at} has no complete fragment");
            assert_eq!(fs::read(&path).unwrap(), bytes[..at], "a failed recovery leaves the file alone");
            continue;
        };
        assert!(recover(&path).unwrap(), "cut at {at}");
        check(&path, &clip, f.video, f.audio, pts(f.video));
        if k < frags.len() || k % 8 == 0 {
            check_with_ffmpeg(&path, f.video, f.audio, None);
        }
    }
}

#[test]
fn interrupted_finish_is_recovered_or_already_playable() {
    let clip = clip();
    let done = fs::read(finished("interrupted-done.mp4", &clip)).unwrap();
    let unfinished = fs::read(crashed("interrupted-source.mp4", &clip)).unwrap();
    // Everything up to the rewrite of the reserved box: the moov is complete, then cut at several points.
    let mut base = done.clone();
    base[32..48].copy_from_slice(&unfinished[32..48]);
    let moov_at = parse(&dir().join("interrupted-done.mp4")).moov_at as usize;
    let path = cut("interrupted.mp4", &base);
    check_with_ffmpeg(&path, clip.video.len(), clip.audio.len(), Some(duration(&clip)));
    for at in (0..6).map(|k| moov_at + (done.len() - moov_at) * k / 5).chain([moov_at + 3]) {
        let path = cut("interrupted.mp4", &base[..at]);
        assert!(recover(&path).unwrap(), "moov cut at {at}");
        check(&path, &clip, clip.video.len(), clip.audio.len(), duration(&clip));
    }
}

#[test]
fn recovery_leaves_foreign_and_finished_files_alone() {
    let clip = clip();
    let path = finished("foreign-done.mp4", &clip);
    let bytes = fs::read(&path).unwrap();
    assert!(!recover(&path).unwrap());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    for (name, content) in [
        ("foreign-empty", vec![]),
        ("foreign-text", b"hello world, not a video".repeat(9)),
        ("foreign-ftyp", bytes[..32].to_vec()),
    ] {
        let path = cut(name, &content);
        assert!(matches!(recover(&path), Err(Error::Platform { .. })), "{name}");
        assert_eq!(fs::read(&path).unwrap(), content);
    }
    assert!(recover(&dir().join("missing.mp4")).is_err());
}

#[test]
fn av1_files_keep_their_samples_and_brand_through_finish_recovery_and_trim() {
    // Not decodable pictures: the writer only looks at the OBU structure. The key frames repeat the header.
    let header = [0x0a, 0x0b, 0x00, 0, 0, 0, 0x04, 0, 0, 0, 0x7b, 0, 0];
    let frame = |i: u8| vec![0x32, 2, i, i];
    let unit = |i: u8, key: bool| [&[0x12, 0][..], if key { &header } else { &[] }, &frame(i)].concat();
    let sample = |i: u8, key: bool| [if key { &header[..] } else { &[] }, &frame(i)].concat();
    let t = |i: usize| i as i64 * 33_333_333;
    let av1 = VideoTrack { w: 96, h: 64, codec: VideoCodec::Av1 };
    let (done, cut, out) = (dir().join("av1.mp4"), dir().join("av1-crash.mp4"), dir().join("av1-trim.mp4"));
    let _ = (fs::remove_file(&done), fs::remove_file(&cut), fs::remove_file(&out));
    for (path, finish) in [(&done, true), (&cut, false)] {
        let mut w = Mp4Writer::create(path, av1, Vec::new()).unwrap();
        for i in 0..8 {
            w.video(&VideoPacket { pts: t(i), key: i % 3 == 0, data: unit(i as u8, i % 3 == 0) }).unwrap();
        }
        if finish {
            w.finish(t(8)).unwrap();
        } else {
            drop(w);
        }
    }
    assert!(recover(&cut).unwrap());
    for path in [&done, &cut] {
        let bytes = fs::read(path).unwrap();
        assert_eq!(&bytes[16..32], b"isomiso5av01mp41", "brands of {path:?}");
        assert!(bytes.windows(4).any(|w| w == b"av1C"));
        let v = &parse(path).tracks[0];
        // A crash loses the frames after the last complete fragment, which ends before the key frame at 6.
        assert_eq!(v.sync[..2], [1, 4], "{path:?}");
        for (i, &(at, size)) in v.at.iter().enumerate() {
            assert_eq!(read(path, at, size), sample(i as u8, i % 3 == 0), "frame {i} of {path:?}");
        }
    }
    trim(&done, &out, t(3), t(5)).unwrap();
    assert_eq!(&fs::read(&out).unwrap()[16..32], b"isomiso5av01mp41");
    let v = &parse(&out).tracks[0];
    assert_eq!((v.at.len(), v.sync.clone()), (2, vec![1]));
    assert_eq!(read(&out, v.at[0].0, v.at[0].1), sample(3, true));
}

#[test]
fn a_changed_stream_asks_for_a_new_file() {
    let clip = clip();
    let path = dir().join("changed.mp4");
    let mut w = writer(&path, &clip);
    let key = |i: usize| VideoPacket { pts: pts(i), key: true, data: clip.video[i].0.clone() };
    w.video(&key(0)).unwrap();
    w.video(&VideoPacket { key: false, ..key(1) }).unwrap();
    let mut other = key(12);
    let sps = other.data.windows(5).position(|x| x == [0, 0, 0, 1, 0x67]).unwrap();
    other.data[sps + 7] ^= 1;
    assert!(matches!(w.video(&other), Err(Error::StreamChanged)));
    w.video(&key(12)).unwrap();
    w.finish(pts(13)).unwrap();
    assert_eq!(parse(&path).tracks[0].at.len(), 3);
}

#[test]
fn offsets_beyond_4_gib_use_co64() {
    let clip = clip();
    let bytes = fs::read(crashed("sparse-source.mp4", &clip)).unwrap();
    let frags = fragments(&bytes);
    let start = frags[0].start;
    let gap = (4u64 << 30) + (512 << 20);
    let path = dir().join("sparse.mp4");
    let mut f = File::create(&path).unwrap();
    // Without sparse files the 4.5 GiB gap would be written out; then the test is not worth its cost.
    if cfg!(windows) {
        let ok =
            Command::new("fsutil").args(["sparse", "setflag"]).arg(&path).output().is_ok_and(|o| o.status.success());
        if !ok {
            return;
        }
    }
    f.write_all(&bytes[..start]).unwrap();
    f.write_all(&[&1u32.to_be_bytes()[..], b"free", &(16 + gap).to_be_bytes()].concat()).unwrap();
    f.set_len(start as u64 + 16 + gap).unwrap();
    f.seek(SeekFrom::End(0)).unwrap();
    f.write_all(&bytes[start..]).unwrap();
    drop(f);
    let last = frags.last().unwrap();
    assert!(recover(&path).unwrap());
    let m = check(&path, &clip, last.video, last.audio, pts(last.video));
    assert!(m.tracks[0].co64 && m.tracks[1].co64 && m.tracks[0].at[0].0 > u64::from(u32::MAX));
    check_with_ffmpeg(&path, last.video, last.audio, None);
    fs::remove_file(&path).unwrap();
}

#[test]
fn recovery_survives_corrupted_files() {
    let clip = clip();
    let crashed = fs::read(crashed("fuzz-source.mp4", &clip)).unwrap();
    let finished = fs::read(finished("fuzz-done.mp4", &clip)).unwrap();
    let frags = fragments(&crashed);
    // The bytes that describe the file rather than carry samples.
    let mut hot: Vec<usize> = (0..frags[0].start).collect();
    hot.extend(frags.iter().flat_map(|f| f.start..f.start + 8 + 4 * 12 + 120));
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let path = dir().join("fuzz.mp4");
    let (mut recovered, mut refused) = (0, 0);
    for round in 0..4000 {
        let mut b = if round % 8 == 0 { finished.clone() } else { crashed.clone() };
        match rng.below(5) {
            0 => (0..1 + rng.below(3)).for_each(|_| b[hot[rng.below(hot.len())]] = rng.next() as u8),
            1 => {
                let at = hot[rng.below(hot.len())].min(b.len() - 4);
                let v = [0, 1, 8, u32::MAX, i32::MAX as u32, b.len() as u32, rng.next() as u32][rng.below(7)];
                b[at..at + 4].copy_from_slice(&v.to_be_bytes());
            }
            2 => b.truncate(rng.below(b.len())),
            3 => (0..1 + rng.below(3)).for_each(|_| {
                let at = rng.below(b.len());
                b[at] ^= 1 << rng.below(8);
            }),
            _ => {
                let at = hot[rng.below(hot.len())].min(b.len() - 16);
                b[at..at + 4 + rng.below(12)].fill(0);
            }
        }
        fs::write(&path, &b).unwrap();
        match recover(&path) {
            Ok(true) => {
                recovered += 1;
                assert!(!recover(&path).unwrap(), "round {round}: a recovered file is complete");
            }
            Ok(false) => {}
            Err(_) => {
                refused += 1;
                assert_eq!(fs::read(&path).unwrap(), b, "round {round}: a refused file stays as it is");
            }
        }
    }
    println!("fuzz: {recovered} recovered, {refused} refused");
    assert!(recovered > 500 && refused > 500);
}

// ---- trim ------------------------------------------------------------------------------------

fn rescale(v: u64, from: u64, to: u64) -> u64 {
    ((u128::from(v) * u128::from(to) + u128::from(from) / 2) / u128::from(from)) as u64
}

fn dts(i: usize) -> u64 {
    if i == 0 { 0 } else { ticks(pts(i)) }
}

/// Like `finished`, with the audio three times as a recording with a microphone and system sound has it
/// (the second and third a little shorter).
fn finished3(name: &str, clip: &Clip) -> PathBuf {
    let path = dir().join(name);
    let _ = fs::remove_file(&path);
    let track =
        || AudioTrack { rate: 48_000, channels: 1, config: clip.config.clone(), priming: PRIMING, codec: Codec::Aac };
    let video = VideoTrack { w: 96, h: 64, codec: Default::default() };
    let mut w = Mp4Writer::create(&path, video, vec![track(), track(), track()]).unwrap();
    let (n, mut next) = (clip.audio.len(), 0);
    let lens = [n, n - 10, n - 20];
    for (i, (data, key)) in clip.video.iter().enumerate() {
        while next < n && (next as i64) * 1024 * 1_000_000_000 / 48_000 <= pts(i) {
            (0..3).filter(|&k| next < lens[k]).for_each(|k| w.audio(k, &clip.audio[next]).unwrap());
            next += 1;
        }
        w.video(&VideoPacket { pts: pts(i), key: *key, data: data.clone() }).unwrap();
    }
    (0..3).for_each(|k| clip.audio[next.min(lens[k])..lens[k]].iter().for_each(|p| w.audio(k, p).unwrap()));
    w.finish(duration(clip)).unwrap();
    path
}

/// What a cut must satisfy from its sample tables alone, whatever its edit lists say: the video starts on a
/// key frame at or after `start_ns`, no audio packet of any track starts before it, and the audio starts
/// with the video (less than one packet late). Returns the index of the first video frame.
fn assert_clean_cut(out: &Path, clip: &Clip, start_ns: i64, audio_tracks: usize) -> usize {
    let m = parse(out);
    assert_eq!(m.tracks.len(), 1 + audio_tracks);
    let v = &m.tracks[0];
    let first = (0..clip.video.len()).find(|&i| read(out, v.at[0].0, v.at[0].1) == clip.samples[i]).unwrap();
    assert!(clip.video[first].1 && v.sync.first() == Some(&1), "the cut starts on a key frame");
    assert!(dts(first) >= ticks(start_ns), "the video starts at frame {first}, before the cut");
    for (i, &(at, size)) in v.at.iter().enumerate() {
        assert_eq!(read(out, at, size), clip.samples[first + i], "frame {}", first + i);
    }
    let priming = u64::from(PRIMING);
    let wanted = priming + rescale(ticks(start_ns), 90_000, 48_000);
    let video_start = priming + rescale(dts(first), 90_000, 48_000);
    for (k, a) in m.tracks[1..].iter().enumerate() {
        let j0 = (0..clip.audio.len()).find(|&j| read(out, a.at[0].0, a.at[0].1) == clip.audio[j]).unwrap();
        for (i, &(at, size)) in a.at.iter().enumerate() {
            assert_eq!(read(out, at, size), clip.audio[j0 + i], "track {k} packet {}", j0 + i);
        }
        assert!(j0 as u64 * 1024 >= wanted, "track {k}: packet {j0} starts before the cut");
        let skip = a.edit.unwrap().1;
        let heard = j0 as u64 * 1024 + skip;
        assert!(skip < 2 * priming, "track {k}: {skip} samples of lead-in");
        assert!(
            heard >= video_start && heard - video_start < 1024,
            "track {k}: audio at {heard}, video at {video_start}"
        );
    }
    first
}

#[test]
fn trim_starts_at_the_first_key_frame_at_or_after_the_cut_and_keeps_nothing_before_it() {
    // The clip's frames have several references, so it can only be cut at its key frames (`splice`).
    let clip = clip();
    let src = finished3("trim-src.mp4", &clip);
    let (out, exact, again) = (dir().join("trim-out.mp4"), dir().join("trim-exact.mp4"), dir().join("trim-again.mp4"));
    let _ = (fs::remove_file(&out), fs::remove_file(&exact), fs::remove_file(&again));
    let n = clip.video.len();
    let keys: Vec<usize> = (0..n).filter(|&i| clip.video[i].1).collect();
    assert!(keys.len() >= 3 && keys[1] > keys[0] + 1, "the clip needs key frames to cut between: {keys:?}");
    // From the frame after the first key frame, so the second one is the start, to frame n-3.
    let (t0, t1) = (pts(keys[0] + 1), pts(n - 3));
    let (start, end) = trim(&src, &out, t0, t1).unwrap();
    assert_eq!((ticks(start), ticks(end)), (dts(keys[1]), dts(n - 3)), "the actual start and end");
    assert!(start >= t0);

    let first = assert_clean_cut(&out, &clip, t0, 3);
    assert_eq!(first, keys[1]);
    let mp4 = parse(&out);
    let v = &mp4.tracks[0];
    assert_eq!(v.at.len(), n - 3 - first, "no frame after the one the end falls in");
    assert_eq!(v.edit, None, "no lead-in to hide");
    assert_eq!(v.deltas.iter().map(|&d| u64::from(d)).sum::<u64>(), dts(n - 3) - dts(first));
    let end_audio = u64::from(PRIMING) + rescale(dts(n - 3), 90_000, 48_000);
    for (k, a) in mp4.tracks[1..].iter().enumerate() {
        let j0 = (0..clip.audio.len()).find(|&j| read(&out, a.at[0].0, a.at[0].1) == clip.audio[j]).unwrap();
        assert!(((j0 + a.at.len() - 1) * 1024) as u64 <= end_audio, "track {k} runs past the end");
        assert!(a.at.len() >= 2);
    }
    assert!(!recover(&out).unwrap(), "a cut file reads as finished");
    if let Some(d) = probe(&out, "v:0", "stream=start_time,duration") {
        let (start, len) = (d[0][0].parse::<f64>().unwrap(), d[0][1].parse::<f64>().unwrap());
        assert!(start.abs() < 0.002 && (len - (dts(n - 3) - dts(first)) as f64 / 90_000.0).abs() < 0.03, "{d:?}");
        for stream in ["a:0", "a:1", "a:2"] {
            let a = probe(&out, stream, "stream=start_time").unwrap()[0][0].parse::<f64>().unwrap();
            assert!((-0.002..0.03).contains(&a), "{stream} starts at {a} s, the video at 0");
        }
        assert_eq!(decode_errors(&out), "");
    }

    // A start that is a key frame stays there.
    let (start, _) = trim(&src, &exact, pts(keys[1]), t1).unwrap();
    assert_eq!(ticks(start), dts(keys[1]));
    assert_eq!(assert_clean_cut(&exact, &clip, pts(keys[1]), 3), keys[1]);

    // Cutting a cut never brings anything back: the video is the same, no audio from before comes with it.
    let (start, _) = trim(&out, &again, 0, i64::MAX / 2).unwrap();
    assert_eq!(start, 0);
    let twice = parse(&again);
    assert_eq!((twice.tracks[0].at.len(), twice.tracks[0].edit), (v.at.len(), v.edit));
    for (a, b) in mp4.tracks[1..].iter().zip(&twice.tracks[1..]) {
        assert!(b.at.len() <= a.at.len() && !b.at.is_empty());
        let (last, first) = (a.at.len() - 1, a.at.len() - b.at.len());
        assert_eq!(read(&again, b.at[0].0, b.at[0].1), read(&out, a.at[first].0, a.at[first].1));
        assert_eq!(
            read(&again, b.at[b.at.len() - 1].0, b.at[b.at.len() - 1].1),
            read(&out, a.at[last].0, a.at[last].1)
        );
    }
}

#[test]
fn trim_refuses_unfinished_files_and_empty_cuts_and_leaves_nothing_behind() {
    let clip = clip();
    let (src, broken) = (finished("trim-src2.mp4", &clip), crashed("trim-crashed.mp4", &clip));
    let out = dir().join("trim-none.mp4");
    let _ = fs::remove_file(&out);
    assert!(trim(&broken, &out, 0, 1_000_000_000).is_err());
    assert!(trim(&src, &out, 500_000_000, 500_000_000).is_err());
    assert!(trim(&src, &out, duration(&clip) + 1_000_000_000, i64::MAX / 2).is_err());
    // After the last key frame there is no clean place to start.
    let last_key = (0..clip.video.len()).rfind(|&i| clip.video[i].1).unwrap();
    let why = trim(&src, &out, pts(last_key + 1) + 1_000_000, duration(&clip)).unwrap_err().to_string();
    assert!(why.contains("clean starting point"), "{why}");
    assert!(!out.exists());
    assert!(trim(&src, &src, 0, 1_000_000_000).is_err(), "never overwrites");
}

/// A still screen: the encoder sends about one frame a second while the sound goes on. A cut that ends between
/// two frames keeps no frame time, audio packet or encoded sound after its end. Read from the sample tables
/// alone, whatever the edit lists say.
#[test]
fn trim_keeps_nothing_after_the_end_even_when_one_frame_lasts_a_second() {
    let clip = clip();
    let src = dir().join("trim-still.mp4");
    let _ = fs::remove_file(&src);
    let audio =
        AudioTrack { rate: 48_000, channels: 1, config: clip.config.clone(), priming: PRIMING, codec: Codec::Aac };
    let mut w = Mp4Writer::create(&src, VideoTrack { w: 96, h: 64, codec: Default::default() }, vec![audio]).unwrap();
    // Every audio packet says which one it is; the writer never looks inside.
    let packets: Vec<Vec<u8>> = (0..282u16).map(|j| [&[0x21][..], &j.to_be_bytes(), &[0x5A]].concat()).collect();
    let second = 1_000_000_000i64;
    let mut next = 0;
    for (i, (data, key)) in clip.video[..6].iter().enumerate() {
        let pts = i as i64 * second;
        while next < packets.len() && (next as i64) * 1024 * second / 48_000 <= pts {
            w.audio(0, &packets[next]).unwrap();
            next += 1;
        }
        w.video(&VideoPacket { pts, key: *key, data: data.clone() }).unwrap();
    }
    packets[next..].iter().for_each(|p| w.audio(0, p).unwrap());
    w.finish(6 * second).unwrap();

    let out = dir().join("trim-still-out.mp4");
    let _ = fs::remove_file(&out);
    let end = 2 * second + second / 2;
    assert_eq!(trim(&src, &out, 0, end).unwrap(), (0, end), "the end stays where it was asked for");
    let m = parse(&out);
    let v = &m.tracks[0];
    assert_eq!(v.at.len(), 3, "the frames from 0, 1 and 2 s");
    assert_eq!(v.deltas.iter().map(|&d| u64::from(d)).sum::<u64>(), ticks(end), "the last frame ends at the end");
    let ids: Vec<u64> = m.tracks[1]
        .at
        .iter()
        .map(|&(at, size)| {
            let p = read(&out, at, size);
            u64::from(u16::from_be_bytes([p[1], p[2]]))
        })
        .collect();
    assert_eq!(ids, (ids[0]..=ids[ids.len() - 1]).collect::<Vec<_>>(), "no packet skipped");
    // AAC packet j encodes the samples j * 1024 to (j + 2) * 1024 (its window); PRIMING of them come first.
    let (last, limit) = (ids[ids.len() - 1], u64::from(PRIMING) + rescale(ticks(end), 90_000, 48_000));
    assert!((last + 2) * 1024 <= limit, "packet {last} holds sound from after the end, sample {limit}");
    assert!((last + 4) * 1024 > limit, "the sound stops {} samples early", limit - (last + 2) * 1024);
}
