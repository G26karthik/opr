//! Serialises boxes into byte vectors, so the layout can be tested without any I/O.

use super::index::{Sample, Samples};

/// Video timescale and movie timescale.
pub const MOVIE_SCALE: u32 = 90_000;
/// The `free` box that finish turns into the 64-bit `mdat` header carries this, which marks files we wrote.
const MAGIC: [u8; 8] = *b"OPR rec1";
/// Size of `ftyp`, after which the reserved box starts.
pub const FTYP_LEN: u64 = 32;
/// Flag bit of a sample that is not a sync sample.
pub const NON_SYNC: u32 = 0x0001_0000;
const KEY: u32 = 0x0200_0000;
const NON_KEY: u32 = 0x0101_0000;
const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

pub enum Kind {
    /// `skip`: media time at which playback starts, after the key frame a cut starts from.
    Video {
        w: u16,
        h: u16,
        skip: u32,
    },
    Audio {
        priming: u32,
    },
}

/// A track as the init segment describes it. `entry` is the complete sample entry box.
pub struct Track {
    pub id: u32,
    pub scale: u32,
    pub kind: Kind,
    pub entry: Vec<u8>,
}

/// One track's samples inside a fragment. `offset` is the sample data position relative to the moof.
pub struct Run<'a> {
    pub id: u32,
    pub dts: u64,
    pub samples: &'a [Sample],
    pub offset: u32,
}

fn bx(o: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let at = o.len();
    o.extend_from_slice(&[0; 4]);
    o.extend_from_slice(kind);
    body(o);
    let size = (o.len() - at) as u32;
    o[at..at + 4].copy_from_slice(&size.to_be_bytes());
}

fn full(o: &mut Vec<u8>, kind: &[u8; 4], version_flags: u32, body: impl FnOnce(&mut Vec<u8>)) {
    bx(o, kind, |o| {
        put(o, &[version_flags]);
        body(o);
    });
}

fn put(o: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        o.extend_from_slice(&v.to_be_bytes());
    }
}

/// A time field of a version 0 or version 1 box.
fn time(o: &mut Vec<u8>, long: bool, v: u64) {
    if long {
        o.extend_from_slice(&v.to_be_bytes());
    } else {
        put(o, &[v as u32]);
    }
}

pub(super) fn rescale(v: u64, from: u32, to: u32) -> u64 {
    let scaled = (u128::from(v) * u128::from(to) + u128::from(from) / 2) / u128::from(from.max(1));
    u64::try_from(scaled).unwrap_or(u64::MAX)
}

/// The compatible brand that names the video codec of a file.
const BRANDS: [&[u8; 4]; 2] = [b"avc1", b"av01"];

/// ftyp and the reserved box, which makes the file recognisable as ours.
fn preamble(brand: &[u8; 4]) -> Vec<u8> {
    let mut o = Vec::new();
    bx(&mut o, b"ftyp", |o| {
        o.extend_from_slice(b"isom");
        put(o, &[0x200]);
        o.extend_from_slice(b"isomiso5");
        o.extend_from_slice(brand);
        o.extend_from_slice(b"mp41");
    });
    bx(&mut o, b"free", |o| o.extend_from_slice(&MAGIC));
    o
}

/// Everything a player needs to read the fragments that follow.
pub fn header(tracks: &[Track]) -> Vec<u8> {
    let av1 = tracks.first().is_some_and(|t| t.entry.get(4..8) == Some(b"av01"));
    [preamble(BRANDS[usize::from(av1)]), moov(tracks, None)].concat()
}

/// True if `b` starts like a file that finish has not completed.
pub fn is_unfinished(b: &[u8]) -> bool {
    BRANDS.iter().any(|brand| b.starts_with(&preamble(brand)))
}

/// True if `b` starts like a file that finish has completed.
pub fn is_finished(b: &[u8]) -> bool {
    BRANDS.iter().any(|brand| b.get(..FTYP_LEN as usize) == preamble(brand).get(..FTYP_LEN as usize))
        && b.get(FTYP_LEN as usize + 4..).is_some_and(|r| r.starts_with(b"mdat"))
}

/// Header of the `mdat` that replaces the reserved box; `size` counts the header itself.
pub fn mdat_header(size: u64) -> [u8; 16] {
    let mut o = Vec::with_capacity(16);
    put(&mut o, &[1]);
    o.extend_from_slice(b"mdat");
    o.extend_from_slice(&size.to_be_bytes());
    o.try_into().unwrap()
}

/// The final moov. `ticks` is the video duration in movie time; the audio edit list is cut to it.
pub fn final_moov(tracks: &[Track], samples: &[&Samples], ticks: u64) -> Vec<u8> {
    moov(tracks, Some((samples, ticks)))
}

fn moov(tracks: &[Track], fin: Option<(&[&Samples], u64)>) -> Vec<u8> {
    let mut o = Vec::new();
    bx(&mut o, b"moov", |o| {
        let ticks = fin.map_or(0, |f| f.1);
        let long = ticks > u64::from(u32::MAX);
        full(o, b"mvhd", u32::from(long) << 24, |o| {
            time(o, long, 0);
            time(o, long, 0);
            put(o, &[MOVIE_SCALE]);
            time(o, long, ticks);
            put(o, &[0x10000, 0x0100_0000, 0, 0]);
            put(o, &MATRIX);
            put(o, &[0; 6]);
            put(o, &[tracks.len() as u32 + 1]);
        });
        let empty = Samples::default();
        for (i, t) in tracks.iter().enumerate() {
            trak(o, t, fin.map_or((&empty, 0), |(s, ticks)| (s[i], ticks)));
        }
        if fin.is_none() {
            bx(o, b"mvex", |o| {
                for t in tracks {
                    full(o, b"trex", 0, |o| put(o, &[t.id, 1, 0, 0, 0]));
                }
            });
        }
    });
    o
}

fn trak(o: &mut Vec<u8>, t: &Track, (s, movie_ticks): (&Samples, u64)) {
    // Video plays from `skip` to its end. Audio skips the encoder delay and ends with the video.
    let (track_ticks, edit) = match t.kind {
        Kind::Video { skip, .. } => {
            (rescale(s.ticks.saturating_sub(u64::from(skip)), t.scale, MOVIE_SCALE), (skip > 0).then_some(skip))
        }
        Kind::Audio { priming } => {
            let own = rescale(s.ticks.saturating_sub(u64::from(priming)), t.scale, MOVIE_SCALE);
            (own.min(movie_ticks), Some(priming))
        }
    };
    // Track 2 is the one players play; the rest are listed in the movie but not enabled, and share its alternate group.
    let (video, handler) = match t.kind {
        Kind::Video { w, h, .. } => (Some((w, h)), b"vide"),
        Kind::Audio { .. } => (None, b"soun"),
    };
    let name = match (video, t.id) {
        (Some(_), _) => "Video",
        (_, 2) => "Audio",
        (_, 3) => "Microphone",
        _ => "System audio",
    };
    let flags = if t.id > 2 { 2 } else { 3 };
    bx(o, b"trak", |o| {
        let long = track_ticks > u64::from(u32::MAX);
        full(o, b"tkhd", u32::from(long) << 24 | flags, |o| {
            time(o, long, 0);
            time(o, long, 0);
            put(o, &[t.id, 0]);
            time(o, long, track_ticks);
            put(o, &[0, 0, if video.is_some() { 0 } else { 1 }, if video.is_some() { 0 } else { 0x0100_0000 }]);
            put(o, &MATRIX);
            let (w, h) = video.unwrap_or((0, 0));
            put(o, &[u32::from(w) << 16, u32::from(h) << 16]);
        });
        if let Some(media_time) = edit {
            bx(o, b"edts", |o| {
                full(o, b"elst", u32::from(long) << 24, |o| {
                    put(o, &[1]);
                    time(o, long, track_ticks);
                    time(o, long, u64::from(media_time));
                    put(o, &[0x10000]);
                });
            });
        }
        bx(o, b"mdia", |o| {
            let long = s.ticks > u64::from(u32::MAX);
            full(o, b"mdhd", u32::from(long) << 24, |o| {
                time(o, long, 0);
                time(o, long, 0);
                put(o, &[t.scale]);
                time(o, long, s.ticks);
                put(o, &[0x55c4_0000]);
            });
            full(o, b"hdlr", 0, |o| {
                put(o, &[0]);
                o.extend_from_slice(handler);
                put(o, &[0; 3]);
                o.extend_from_slice(name.as_bytes());
                o.push(0);
            });
            bx(o, b"minf", |o| {
                if video.is_some() {
                    full(o, b"vmhd", 1, |o| put(o, &[0, 0]));
                } else {
                    full(o, b"smhd", 0, |o| put(o, &[0]));
                }
                bx(o, b"dinf", |o| {
                    full(o, b"dref", 0, |o| {
                        put(o, &[1]);
                        full(o, b"url ", 1, |_| {});
                    })
                });
                bx(o, b"stbl", |o| stbl(o, t, s, video.is_some()));
            });
        });
    });
}

fn stbl(o: &mut Vec<u8>, t: &Track, s: &Samples, video: bool) {
    full(o, b"stsd", 0, |o| {
        put(o, &[1]);
        o.extend_from_slice(&t.entry);
    });
    full(o, b"stts", 0, |o| {
        put(o, &[s.runs.len() as u32]);
        for &(n, dur) in &s.runs {
            put(o, &[n, dur]);
        }
    });
    if video {
        full(o, b"stss", 0, |o| {
            put(o, &[s.sync.len() as u32]);
            put(o, &s.sync);
        });
    }
    full(o, b"stsc", 0, |o| {
        let runs = s.chunk_runs();
        put(o, &[runs.len() as u32]);
        for (first, n) in runs {
            put(o, &[first, n, 1]);
        }
    });
    full(o, b"stsz", 0, |o| {
        put(o, &[0, s.sizes.len() as u32]);
        put(o, &s.sizes);
    });
    if s.chunks.iter().any(|c| c.0 > u64::from(u32::MAX)) {
        full(o, b"co64", 0, |o| {
            put(o, &[s.chunks.len() as u32]);
            for c in &s.chunks {
                o.extend_from_slice(&c.0.to_be_bytes());
            }
        });
    } else {
        full(o, b"stco", 0, |o| {
            put(o, &[s.chunks.len() as u32]);
            for c in &s.chunks {
                put(o, &[c.0 as u32]);
            }
        });
    }
}

/// The moof of one fragment.
pub fn moof(seq: u32, runs: &[Run]) -> Vec<u8> {
    let mut o = Vec::new();
    bx(&mut o, b"moof", |o| {
        full(o, b"mfhd", 0, |o| put(o, &[seq]));
        for r in runs {
            bx(o, b"traf", |o| {
                // 0x020000: data offsets count from the start of the moof.
                full(o, b"tfhd", 0x02_0000, |o| put(o, &[r.id]));
                full(o, b"tfdt", 1 << 24, |o| o.extend_from_slice(&r.dts.to_be_bytes()));
                // Data offset, sample duration, size and flags are present.
                full(o, b"trun", 0x701, |o| {
                    put(o, &[r.samples.len() as u32, r.offset]);
                    for s in r.samples {
                        put(o, &[s.dur, s.size, if s.key { KEY } else { NON_KEY }]);
                    }
                });
            });
        }
    });
    o
}

pub fn avc1(w: u16, h: u16, avcc: &[u8]) -> Vec<u8> {
    visual(b"avc1", b"avcC", (w, h), None, avcc)
}

/// `av1c` is the body of the `av1C` box. An encoder that codes more lines than the track shows (the AMD
/// one codes 1080 as 1082) gets a clean aperture box that crops them off again.
pub fn av01(w: u16, h: u16, coded: (u16, u16), av1c: &[u8]) -> Vec<u8> {
    let crop = (coded.0 >= w && coded.1 >= h && coded != (w, h)).then_some(coded);
    visual(b"av01", b"av1C", (w, h), crop, av1c)
}

/// `coded` is the size of the pictures when it is larger than `shown`, the size the track shows.
fn visual(
    kind: &[u8; 4],
    config_kind: &[u8; 4],
    shown: (u16, u16),
    coded: Option<(u16, u16)>,
    config: &[u8],
) -> Vec<u8> {
    let (w, h) = coded.unwrap_or(shown);
    let mut o = Vec::new();
    bx(&mut o, kind, |o| {
        put(o, &[0, 1, 0, 0, 0, 0]);
        put(o, &[u32::from(w) << 16 | u32::from(h), 0x0048_0000, 0x0048_0000, 0]);
        o.extend_from_slice(&1u16.to_be_bytes());
        o.extend_from_slice(&[0; 32]);
        put(o, &[0x0018_ffff]);
        bx(o, config_kind, |o| o.extend_from_slice(config));
        // BT.709 primaries, transfer and matrix, limited range.
        bx(o, b"colr", |o| {
            o.extend_from_slice(b"nclx");
            o.extend_from_slice(&[0, 1, 0, 1, 0, 1, 0]);
        });
        if coded.is_some() {
            // Width and height, then the offset of the centre, as fractions: the extra lines are cut from the end.
            let off = |shown: u16, coded: u16| (i32::from(shown) - i32::from(coded)) as u32;
            let (sw, sh) = (u32::from(shown.0), u32::from(shown.1));
            bx(o, b"clap", |o| put(o, &[sw, 1, sh, 1, off(shown.0, w), 2, off(shown.1, h), 2]));
        }
        bx(o, b"pasp", |o| put(o, &[1, 1]));
    });
    o
}

pub fn mp4a(rate: u32, channels: u16, config: &[u8]) -> Vec<u8> {
    audio_entry(b"mp4a", rate, channels, |o| {
        full(o, b"esds", 0, |o| {
            let decoder = [&[0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..], &descriptor(5, config)].concat();
            let es = [&[0, 0, 0][..], &descriptor(4, &decoder), &descriptor(6, &[2])].concat();
            o.extend(descriptor(3, &es));
        });
    })
}

/// `config` is the body of the `dOps` box.
pub fn opus(rate: u32, channels: u16, config: &[u8]) -> Vec<u8> {
    audio_entry(b"Opus", rate, channels, |o| bx(o, b"dOps", |o| o.extend_from_slice(config)))
}

fn audio_entry(kind: &[u8; 4], rate: u32, channels: u16, config: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut o = Vec::new();
    bx(&mut o, kind, |o| {
        put(o, &[0, 1, 0, 0]);
        o.extend_from_slice(&channels.to_be_bytes());
        o.extend_from_slice(&16u16.to_be_bytes());
        put(o, &[0, rate.min(0xffff) << 16]);
        config(o);
    });
    o
}

/// An MPEG-4 descriptor with the four byte length form every reader accepts.
fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let n = body.len() as u32;
    let mut o = vec![tag, 0x80 | (n >> 21 & 0x7f) as u8, 0x80 | (n >> 14 & 0x7f) as u8, 0x80 | (n >> 7 & 0x7f) as u8];
    o.push((n & 0x7f) as u8);
    o.extend_from_slice(body);
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av01_crops_rows_the_encoder_added() {
        let has_clap = |e: &[u8]| e.windows(4).position(|w| w == b"clap");
        let exact = av01(1280, 720, (1280, 720), &[]);
        assert!(has_clap(&exact).is_none());
        let padded = av01(1920, 1080, (1920, 1082), &[]);
        assert_eq!(&padded[32..36], &[7, 0x80, 4, 0x3a], "the entry gives the coded size");
        let at = has_clap(&padded).unwrap() + 4;
        let clap: Vec<i32> = padded[at..at + 32].chunks(4).map(|c| i32::from_be_bytes(c.try_into().unwrap())).collect();
        assert_eq!(clap, [1920, 1, 1080, 1, 0, 2, -2, 2]);
    }

    fn find<'a>(buf: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
        let mut at = 0;
        while at + 8 <= buf.len() {
            let size = u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()) as usize;
            if &buf[at + 4..at + 8] == kind {
                return Some(&buf[at + 8..at + size]);
            }
            at += size;
        }
        None
    }

    #[test]
    fn header_sizes_match_the_constants() {
        let h = header(&[]);
        assert_eq!(&h[4..8], b"ftyp");
        assert_eq!(&h[FTYP_LEN as usize + 4..FTYP_LEN as usize + 8], b"free");
        assert!(is_unfinished(&h) && !is_finished(&h));
        assert_eq!(u32::from_be_bytes(h[FTYP_LEN as usize..][..4].try_into().unwrap()), 16);
        let mut done = h[..FTYP_LEN as usize].to_vec();
        done.extend(mdat_header(0x20));
        assert!(is_finished(&done) && !is_unfinished(&done));
    }

    #[test]
    fn offsets_beyond_4_gib_switch_to_co64() {
        let track =
            Track { id: 1, scale: MOVIE_SCALE, kind: Kind::Video { w: 2, h: 2, skip: 0 }, entry: avc1(2, 2, &[]) };
        let mut s = Samples::default();
        s.push(Sample { size: 5, dur: 1, key: true });
        s.chunks = vec![(40, 1)];
        let small = final_moov(std::slice::from_ref(&track), &[&s], 1);
        assert!(small.windows(4).any(|w| w == b"stco") && !small.windows(4).any(|w| w == b"co64"));
        s.chunks = vec![(40, 1), (5 << 32, 1)];
        let big = final_moov(std::slice::from_ref(&track), &[&s], 1);
        let at = big.windows(4).position(|w| w == b"co64").unwrap();
        assert_eq!(big[at + 8..at + 12], [0, 0, 0, 2]);
        assert_eq!(big[at + 20..at + 28], (5u64 << 32).to_be_bytes());
        assert!(find(&big, b"moov").is_some());
    }
}
