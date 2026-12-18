//! Completes a recording that was interrupted. The input is an untrusted file: every size is checked
//! against the file or a fixed bound before it is used, and nothing is changed before the whole
//! recording has been understood.

use super::{
    boxes::{self, FTYP_LEN, Kind, NON_SYNC, Track},
    index::{Sample, Samples},
    seal,
};
use crate::{Error, Result};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

/// The init moov is a few hundred bytes; a fragment holds about a second of samples.
const MAX_INIT: u64 = 1 << 20;
const MAX_MOOF: u64 = 16 << 20;

/// Finalises a recording that was interrupted. Returns false if the file was already complete.
pub fn recover(path: &Path) -> Result<bool> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    f.try_lock().map_err(std::io::Error::from)?; // fails while the file is being recorded
    let recovered = finalise(&mut f);
    f.unlock()?; // closing is not enough, see `Sink::release`
    recovered
}

fn finalise(f: &mut File) -> Result<bool> {
    let len = f.metadata()?.len();
    let unfit = |why: &'static str| Error::platform("recover", why);

    let head = read_at(f, 0, FTYP_LEN + 16, len)?.unwrap_or_default();
    if boxes::is_finished(&head) {
        let (_, size, _) = box_at(f, FTYP_LEN, len)?.ok_or(unfit("the file is damaged"))?;
        return match box_at(f, FTYP_LEN + size, len)? {
            Some((kind, ..)) if &kind == b"moov" => Ok(false),
            _ => Err(unfit("the file is damaged")),
        };
    }
    if !boxes::is_unfinished(&head) {
        return Err(unfit("not a recording of this application"));
    }

    let moov_at = FTYP_LEN + 16;
    let tracks = match box_at(f, moov_at, len)? {
        Some((kind, size, _)) if &kind == b"moov" && size <= MAX_INIT => {
            read_at(f, moov_at, size, len)?.and_then(|b| parse_tracks(&b)).map(|t| (t, moov_at + size))
        }
        _ => None,
    };
    let Some((tracks, mut pos)) = tracks else { return Err(unfit("the header was not completely written")) };

    let mut lanes: Vec<Samples> = tracks.iter().map(|_| Samples::default()).collect();
    let mut good = pos;
    while let Some((kind, size, _)) = box_at(f, pos, len)? {
        if &kind == b"free" {
            pos += size;
            continue;
        }
        if &kind != b"moof" || size > MAX_MOOF {
            break;
        }
        let Some(buf) = read_at(f, pos, size, len)? else { break };
        let Some(parts) = parse_moof(&buf, pos, &tracks) else { break };
        let Some((kind, msize, 8)) = box_at(f, pos + size, len)? else { break };
        let (data, end) = (pos + size + 8, pos + size + msize);
        let inside = |&(_, start, ref samples): &(usize, u64, Vec<Sample>)| {
            start >= data && start + samples.iter().map(|s| u64::from(s.size)).sum::<u64>() <= end
        };
        if &kind != b"mdat" || !parts.iter().all(inside) {
            break;
        }
        for (lane, start, samples) in parts {
            lanes[lane].chunks.push((start, samples.len() as u32));
            samples.into_iter().for_each(|s| lanes[lane].push(s));
        }
        (pos, good) = (end, end);
    }
    if lanes[0].sizes.is_empty() {
        return Err(unfit("no video frame was written"));
    }

    f.set_len(good)?;
    let samples: Vec<&Samples> = lanes.iter().collect();
    seal(f, &tracks, &samples, good, lanes[0].ticks)?;
    Ok(true)
}

/// Reads `n` bytes at `pos`; None if they lie beyond the end of the file.
pub(super) fn read_at(f: &mut File, pos: u64, n: u64, len: u64) -> io::Result<Option<Vec<u8>>> {
    if pos.checked_add(n).is_none_or(|end| end > len) {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(pos))?;
    let mut buf = vec![0; n as usize];
    f.read_exact(&mut buf)?;
    Ok(Some(buf))
}

/// Type, total size and header size of the box at `pos`, if it is well formed and inside the file.
pub(super) fn box_at(f: &mut File, pos: u64, len: u64) -> io::Result<Option<([u8; 4], u64, usize)>> {
    let n = len.saturating_sub(pos).min(16);
    Ok(read_at(f, pos, n, len)?.and_then(|b| parse_header(&b, len - pos)))
}

/// `remaining` counts the bytes from the start of the box to the end of its container.
fn parse_header(b: &[u8], remaining: u64) -> Option<([u8; 4], u64, usize)> {
    let kind = b.get(4..8)?.try_into().ok()?;
    let (size, hlen) = match be32(b, 0)? {
        0 => (remaining, 8),
        1 => (u64::from_be_bytes(b.get(8..16)?.try_into().ok()?), 16),
        n => (u64::from(n), 8),
    };
    (size >= hlen as u64 && size <= remaining).then_some((kind, size, hlen))
}

pub(super) fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub(super) fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The boxes inside `buf`, which holds no more than the body of the parent.
pub(super) fn kids(mut buf: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, size, hlen) = parse_header(buf, buf.len() as u64)?;
        let (this, rest) = buf.split_at(size as usize);
        buf = rest;
        Some((kind, &this[hlen..]))
    })
}

pub(super) fn child<'a>(buf: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    kids(buf).find(|k| &k.0 == kind).map(|k| k.1)
}

/// The tracks of our init moov. Sample entries are kept as they are; the final moov repeats them.
fn parse_tracks(moov: &[u8]) -> Option<Vec<Track>> {
    let (_, body) = kids(moov).next()?;
    let tracks: Option<Vec<Track>> = kids(body)
        .filter(|k| &k.0 == b"trak")
        .map(|(_, trak)| {
            let tkhd = child(trak, b"tkhd")?;
            let mdia = child(trak, b"mdia")?;
            let mdhd = child(mdia, b"mdhd")?;
            // The init moov has version 0 boxes only: 32-bit times, so the ids start after two of them.
            if be32(tkhd, 0)? >> 24 != 0 || be32(mdhd, 0)? >> 24 != 0 {
                return None;
            }
            let stsd = child(child(child(mdia, b"minf")?, b"stbl")?, b"stsd")?;
            let entry = stsd.get(8..)?;
            if be32(entry, 0)? as usize != entry.len() {
                return None;
            }
            let kind = match entry.get(4..8)? {
                b"avc1" | b"av01" => Kind::Video { w: be16(entry, 32)?, h: be16(entry, 34)?, skip: 0 },
                b"mp4a" | b"Opus" => {
                    let elst = child(child(trak, b"edts")?, b"elst")?;
                    Kind::Audio { priming: be32(elst, 12)? }
                }
                _ => return None,
            };
            Some(Track { id: be32(tkhd, 12)?, scale: be32(mdhd, 12).filter(|&s| s > 0)?, kind, entry: entry.to_vec() })
        })
        .collect();
    let tracks = tracks?;
    let video_first = matches!(tracks.first()?.kind, Kind::Video { .. });
    (video_first
        && tracks.len() <= 1 + super::MAX_AUDIO
        && tracks[1..].iter().all(|t| matches!(t.kind, Kind::Audio { .. })))
    .then_some(tracks)
}

/// The runs of one moof as (track, file offset of the first sample, samples).
fn parse_moof(moof: &[u8], pos: u64, tracks: &[Track]) -> Option<Vec<(usize, u64, Vec<Sample>)>> {
    let (_, body) = kids(moof).next()?;
    let mut runs = Vec::new();
    for (_, traf) in kids(body).filter(|k| &k.0 == b"traf") {
        let tfhd = child(traf, b"tfhd")?;
        let trun = child(traf, b"trun")?;
        if be32(tfhd, 0)? != 0x02_0000 || be32(trun, 0)? != 0x701 {
            return None;
        }
        let lane = tracks.iter().position(|t| t.id == be32(tfhd, 4).unwrap_or(0))?;
        let n = be32(trun, 4)? as usize;
        let start = u64::try_from(pos as i64 + i64::from(be32(trun, 8)? as i32)).ok()?;
        let table = trun.get(12..)?;
        if table.len() / 12 < n {
            return None;
        }
        let samples = table
            .as_chunks::<12>()
            .0
            .iter()
            .take(n)
            .map(|c| Some(Sample { dur: be32(c, 0)?, size: be32(c, 4)?, key: be32(c, 8)? & NON_SYNC == 0 }))
            .collect::<Option<Vec<_>>>()?;
        runs.push((lane, start, samples));
    }
    (!runs.is_empty()).then_some(runs)
}
