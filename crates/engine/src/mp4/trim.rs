//! Cuts a finished recording without encoding again. Video starts at the cut, with the picture that is on the screen
//! then (`splice`). Where that cannot be done (AV1, a foreign stream, no decoder on this computer) it starts at the
//! first key frame after the cut. Either way the file holds nothing from before it.
//! It ends exactly at the requested end: the last frame is shown until then and no longer. Audio keeps the
//! packets from the cut on, plus the one packet the decoder needs before the new start when that packet also
//! starts at or after the cut; an edit list hides that packet. It stops at the last packet whose sound ends
//! by the requested end, so it can stop up to two packets early. The input is checked like
//! `recover` checks its input: every size and offset is bounded by the file before it is used.

use super::{
    boxes::{self, FTYP_LEN, Kind, MOVIE_SCALE, Track, rescale},
    index::{Sample, Samples},
    recover::{be16, be32, box_at, child, kids, read_at},
    splice::{last_picture, splice},
};
use crate::{Error, Result, color::BT709, frame::Image, platform};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

/// The final moov of a ten hour recording at 60 fps is about 0.2 GB.
const MAX_MOOV: u64 = 1 << 30;
/// Items from here on lie in the new samples of a cut, not in the file.
const NEW: u64 = 1 << 62;
/// The most video between two key frames that is held in memory for a cut.
const MAX_GROUP: u64 = 1 << 29;

#[derive(Clone, Copy)]
pub(super) struct Item {
    pub at: u64,
    pub size: u32,
    pub dts: u64,
    pub dur: u32,
    pub key: bool,
}

pub(super) struct Source {
    pub track: Track,
    /// Media time at which playback starts, from the edit list.
    pub start: u64,
    pub items: Vec<Item>,
}

fn unfit(why: &'static str) -> Error {
    Error::platform("trim", why)
}

/// Writes the part of `input` between `start_ns` and `end_ns` to the new file `output`. The start may move
/// forward to the first key frame after it, see above; the end stays, or becomes the end of `input` when it is
/// later. Returns the start and end used, in ns on the timeline of `input`. Nothing is left at `output` when this fails.
pub fn trim(input: &Path, output: &Path, start_ns: i64, end_ns: i64) -> Result<(i64, i64)> {
    let mut f = File::open(input)?;
    let mut sources = sources(&mut f)?;
    let new = restart(&mut f, &mut sources[0], start_ns, end_ns).unwrap_or_default();
    let (tracks, kept, ticks, span) = cut(sources, start_ns, end_ns)?;
    super::complete(output, |part| {
        let out = File::create_new(part)?;
        write(&mut f, &new, out, &tracks, &kept, ticks).inspect_err(|_| drop(fs::remove_file(part)))
    })?;
    Ok(span)
}

/// How long a finished recording is, in ns.
pub fn length(input: &Path) -> Result<i64> {
    let v = &sources(&mut File::open(input)?)?[0];
    let end = v.items.last().map_or(0, |s| s.dts + u64::from(s.dur));
    Ok(i64::try_from(rescale(end.saturating_sub(v.start), v.track.scale, 1_000_000_000)).unwrap_or(i64::MAX))
}

/// The picture that a finished recording shows at `at_ns`, opaque.
pub fn still(input: &Path, at_ns: i64) -> Result<Image> {
    let none = || unfit("this recording cannot be shown here");
    let mut f = File::open(input)?;
    let v = &sources(&mut f)?[0];
    let at = v.start + units(at_ns, v.track.scale);
    let shown = v.items.partition_point(|s| s.dts <= at).max(1);
    let (_, samples) = group(&mut f, v, shown - 1, shown).ok_or_else(none)?;
    let picture = last_picture(avcc(v).ok_or_else(none)?, &samples, &platform::pictures)?.ok_or_else(none)?;
    let Kind::Video { w, h, .. } = v.track.kind else { return Err(none()) };
    let (w, h, stride) = (usize::from(w), usize::from(h), picture.w as usize);
    if w > stride || h > picture.h as usize {
        return Err(none());
    }
    let (luma, chroma) = picture.data.split_at(stride * picture.h as usize);
    let colors = BT709.inverse(false);
    let mut data = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let (ys, cs) = (&luma[y * stride..][..w], &chroma[y / 2 * stride..][..stride]);
        data.extend(ys.iter().enumerate().flat_map(|(x, &luma)| {
            let [b, g, r] = colors.bgr(luma, cs[x & !1], cs[x | 1]);
            [b, g, r, 255]
        }));
    }
    Ok(Image { w: w as u32, h: h as u32, data })
}

/// The body of the `avcC` box of an H.264 track.
fn avcc(v: &Source) -> Option<&[u8]> {
    v.track.entry.get(4..8).filter(|kind| kind == b"avc1")?;
    child(v.track.entry.get(86..)?, b"avcC")
}

/// The samples up to `end` from the last key frame up to `first` on, and which one that is.
fn group(f: &mut File, v: &Source, first: usize, end: usize) -> Option<(usize, Vec<Vec<u8>>)> {
    let key = v.items[..=first].iter().rposition(|s| s.key)?;
    let items = &v.items[key..end];
    if items.iter().map(|s| u64::from(s.size)).sum::<u64>() > MAX_GROUP {
        return None;
    }
    let len = f.metadata().ok()?.len();
    Some((key, items.iter().map(|s| read_at(f, s.at, s.size.into(), len).ok()?).collect::<Option<_>>()?))
}

/// Makes the picture that is on the screen at the cut a key frame that starts there. Returns the new samples; None when
/// this video has to start at one of its own key frames, and `v` is as it was then.
fn restart(f: &mut File, v: &mut Source, start_ns: i64, end_ns: i64) -> Option<Vec<u8>> {
    let (from, to) = (v.start + units(start_ns, v.track.scale), v.start + units(end_ns, v.track.scale));
    let first = v.items.partition_point(|s| s.dts <= from).checked_sub(1)?;
    let mut new = Vec::new();
    if !v.items[first].key {
        let next = first + v.items[first..].iter().position(|s| s.key || s.dts >= to).unwrap_or(v.items.len() - first);
        let (key, samples) = group(f, v, first, next)?;
        let samples = splice(avcc(v)?, &samples, first - key, &platform::pictures).ok()??;
        for (item, sample) in v.items[first..next].iter_mut().zip(samples) {
            (item.at, item.size) = (NEW + new.len() as u64, u32::try_from(sample.len()).ok()?);
            new.extend(sample);
        }
    }
    let item = &mut v.items[first];
    let late = u32::try_from(from - item.dts).ok().filter(|&late| late < item.dur)?;
    (item.key, item.dts, item.dur) = (true, from, item.dur - late);
    v.items.drain(..first);
    Some(new)
}

pub(super) fn sources(f: &mut File) -> Result<Vec<Source>> {
    let len = f.metadata()?.len();
    let head = read_at(f, 0, FTYP_LEN + 16, len)?.unwrap_or_default();
    if !boxes::is_finished(&head) {
        return Err(unfit("only complete recordings of this application can be cut"));
    }
    let damaged = || unfit("the file is damaged");
    let (_, size, hlen) = box_at(f, FTYP_LEN, len)?.ok_or_else(damaged)?;
    let data = FTYP_LEN + hlen as u64..FTYP_LEN + size;
    let moov = match box_at(f, data.end, len)? {
        Some((kind, size, _)) if &kind == b"moov" && size <= MAX_MOOV => read_at(f, data.end, size, len)?,
        _ => None,
    };
    let sources = moov.and_then(|moov| {
        let (_, body) = kids(&moov).next()?;
        kids(body).filter(|k| &k.0 == b"trak").map(|(_, trak)| source(trak, &data)).collect::<Option<Vec<_>>>()
    });
    let sources = sources.ok_or_else(damaged)?;
    let video_first = sources.first().is_some_and(|s| matches!(s.track.kind, Kind::Video { .. }));
    if !video_first || sources[1..].iter().any(|s| !matches!(s.track.kind, Kind::Audio { .. })) {
        return Err(damaged());
    }
    Ok(sources)
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// One track of a final moov whose samples lie in `data`.
fn source(trak: &[u8], data: &Range<u64>) -> Option<Source> {
    let long = |b: &[u8]| be32(b, 0).map(|v| v >> 24 == 1);
    let tkhd = child(trak, b"tkhd")?;
    let mdia = child(trak, b"mdia")?;
    let mdhd = child(mdia, b"mdhd")?;
    let id = be32(tkhd, if long(tkhd)? { 20 } else { 12 })?;
    let scale = be32(mdhd, if long(mdhd)? { 20 } else { 12 }).filter(|&s| s > 0)?;
    let start = match child(trak, b"edts") {
        None => 0,
        Some(edts) => {
            let elst = child(edts, b"elst")?;
            if be32(elst, 4)? != 1 {
                return None;
            }
            if long(elst)? { be64(elst, 16)? } else { u64::from(be32(elst, 12)?) }
        }
    };
    let stbl = child(child(mdia, b"minf")?, b"stbl")?;
    if child(stbl, b"ctts").is_some() {
        return None; // shortcut: no reordered frames, which our encoders never produce
    }
    let stsd = child(stbl, b"stsd")?;
    let entry = stsd.get(8..)?;
    if be32(stsd, 4)? != 1 || be32(entry, 0)? as usize != entry.len() {
        return None;
    }
    let kind = match entry.get(4..8)? {
        b"avc1" | b"av01" => Kind::Video { w: be16(entry, 32)?, h: be16(entry, 34)?, skip: 0 },
        b"mp4a" | b"Opus" => Kind::Audio { priming: 0 },
        _ => return None,
    };

    let stsz = child(stbl, b"stsz")?;
    let n = be32(stsz, 8)? as usize;
    if be32(stsz, 4)? != 0 {
        return None;
    }
    let sizes = stsz.get(12..12usize.checked_add(n.checked_mul(4)?)?)?;
    let stts = child(stbl, b"stts")?;
    let mut durs = Vec::with_capacity(n);
    for i in 0..be32(stts, 4)? as usize {
        let (count, dur) = (be32(stts, 8 + i * 8)? as usize, be32(stts, 12 + i * 8)?);
        if count > n - durs.len() {
            return None;
        }
        durs.extend(std::iter::repeat_n(dur, count));
    }
    let stsc = child(stbl, b"stsc")?;
    let runs = (0..be32(stsc, 4)? as usize)
        .map(|i| Some((be32(stsc, 8 + i * 12)? as usize, be32(stsc, 12 + i * 12)?)))
        .collect::<Option<Vec<_>>>()?;
    let (co, wide) = match (child(stbl, b"stco"), child(stbl, b"co64")) {
        (Some(co), None) => (co, false),
        (None, Some(co)) => (co, true),
        _ => return None,
    };
    if durs.len() != n || runs.first()?.0 != 1 {
        return None;
    }
    let (mut items, mut run, mut dts) = (Vec::with_capacity(n), 0, 0u64);
    for c in 1..=be32(co, 4)? as usize {
        let mut at = if wide { be64(co, c * 8)? } else { u64::from(be32(co, 4 + c * 4)?) };
        while runs.get(run + 1).is_some_and(|r| r.0 <= c) {
            run += 1;
        }
        for _ in 0..runs[run].1 {
            let i = items.len();
            let size = be32(sizes, i * 4)?;
            let end = at.checked_add(u64::from(size))?;
            if at < data.start || end > data.end {
                return None;
            }
            items.push(Item { at, size, dts, dur: durs[i], key: true });
            dts += u64::from(durs[i]);
            at = end;
        }
    }
    if items.len() != n || n == 0 {
        return None;
    }
    if let Some(stss) = child(stbl, b"stss") {
        items.iter_mut().for_each(|s| s.key = false);
        for i in 0..be32(stss, 4)? as usize {
            items.get_mut((be32(stss, 8 + i * 4)? as usize).checked_sub(1)?)?.key = true;
        }
    }
    (start < dts).then_some(Source { track: Track { id, scale, kind, entry: entry.to_vec() }, start, items })
}

fn units(ns: i64, scale: u32) -> u64 {
    ((ns.max(0) as u128 * u128::from(scale) + 500_000_000) / 1_000_000_000) as u64
}

/// Samples the decoder needs before the first one that is heard: one AAC packet, or 80 ms of Opus (RFC 7845).
fn preroll(t: &Track) -> u64 {
    if t.entry.get(4..8) == Some(b"Opus") { u64::from(t.scale) * 80 / 1000 } else { 1024 }
}

/// The tracks of the cut, their samples, its duration in movie time, and its start and end in ns.
#[allow(clippy::type_complexity)]
fn cut(sources: Vec<Source>, start_ns: i64, end_ns: i64) -> Result<(Vec<Track>, Vec<Vec<Item>>, u64, (i64, i64))> {
    let v = &sources[0];
    let total = v.items.last().map_or(0, |s| s.dts + u64::from(s.dur));
    let m0 = v.start + units(start_ns, v.track.scale);
    let m1 = (v.start + units(end_ns, v.track.scale)).min(total);
    if m0 >= m1 {
        return Err(unfit("the part to keep is empty"));
    }
    let end = v.items.partition_point(|s| s.dts < m1);
    let first = v.items[..end]
        .iter()
        .position(|s| s.key && s.dts >= m0)
        .ok_or_else(|| unfit("the cut has no clean starting point: choose an earlier start or a later end"))?;
    let (t0, t1) = (v.items[first].dts - v.start, m1 - v.start);
    let ticks = rescale(t1 - t0, v.track.scale, MOVIE_SCALE);
    let vscale = v.track.scale;
    let span = |t| i64::try_from(rescale(t, vscale, 1_000_000_000)).unwrap_or(i64::MAX);

    let (mut tracks, mut kept) = (Vec::new(), Vec::new());
    for (i, s) in sources.into_iter().enumerate() {
        let mut track = s.track;
        let items = if let Kind::Video { w, h, .. } = track.kind {
            track.kind = Kind::Video { w, h, skip: 0 };
            // On a still screen one frame can last a second: the last one is shown until the end, not past it.
            let mut items = s.items[first..end].to_vec();
            if let Some(last) = items.last_mut() {
                last.dur = u32::try_from(m1 - last.dts).unwrap_or(last.dur);
            }
            items
        } else {
            let a0 = s.start + rescale(t0, vscale, track.scale);
            let a1 = s.start + rescale(t1, vscale, track.scale);
            // Nothing before the requested start, not even the decoder's lead-in. The packet that holds the
            // new start may begin before it and is then left out: the audio starts less than one packet late.
            let wanted = s.start + units(start_ns, track.scale);
            let lead = s.items.partition_point(|x| x.dts <= a0.saturating_sub(preroll(&track))).saturating_sub(1);
            let from = lead.max(s.items.partition_point(|x| x.dts < wanted));
            // An AAC packet's window reaches one packet past its own: it holds sound up to dts + 2 * dur.
            let to = s.items.partition_point(|x| x.dts + 2 * u64::from(x.dur) <= a1);
            // Audio that ended before the cut.
            if from >= to || s.items[to - 1].dts + u64::from(s.items[to - 1].dur) <= a0 {
                continue;
            }
            let priming =
                u32::try_from(a0.saturating_sub(s.items[from].dts)).map_err(|_| unfit("the file is damaged"))?;
            track.kind = Kind::Audio { priming };
            s.items[from..to].to_vec()
        };
        debug_assert!(i > 0 || matches!(track.kind, Kind::Video { .. }));
        tracks.push(track);
        kept.push(items);
    }
    Ok((tracks, kept, ticks, (span(t0), span(t1))))
}

/// Writes `ftyp | mdat | moov` like a finished recording, with the tracks interleaved in chunks of about a second.
fn write(f: &mut File, new: &[u8], out: File, tracks: &[Track], kept: &[Vec<Item>], ticks: u64) -> Result<()> {
    let mut chunks = Vec::new();
    for (t, (track, items)) in tracks.iter().zip(kept).enumerate() {
        let mut from = 0;
        for i in 1..=items.len() {
            if i == items.len() || items[i].dts - items[from].dts >= u64::from(track.scale) {
                let when = rescale(items[from].dts - items[0].dts, track.scale, MOVIE_SCALE);
                chunks.push((when, t, from..i));
                from = i;
            }
        }
    }
    chunks.sort_by_key(|c| (c.0, c.1));

    let mut o = BufWriter::with_capacity(1 << 20, out);
    o.write_all(&boxes::header(tracks)[..FTYP_LEN as usize])?;
    o.write_all(&[0; 16])?;
    let mut pos = FTYP_LEN + 16;
    let mut lanes: Vec<Samples> = tracks.iter().map(|_| Samples::default()).collect();
    for (_, t, range) in chunks {
        let items = &kept[t][range];
        lanes[t].chunks.push((pos, items.len() as u32));
        let mut i = 0;
        while i < items.len() {
            // Samples that follow each other in the input are copied in one go.
            let (at, mut n) = (items[i].at, 0u64);
            while i < items.len() && items[i].at == at + n {
                n += u64::from(items[i].size);
                let s = &items[i];
                lanes[t].push(Sample { size: s.size, dur: s.dur, key: s.key });
                i += 1;
            }
            if at >= NEW {
                let at = (at - NEW) as usize;
                o.write_all(&new[at..at + n as usize])?;
                pos += n;
                continue;
            }
            f.seek(SeekFrom::Start(at))?;
            if io::copy(&mut (&mut *f).take(n), &mut o)? != n {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            pos += n;
        }
    }
    let samples: Vec<&Samples> = lanes.iter().collect();
    o.write_all(&boxes::final_moov(tracks, &samples, ticks))?;
    let mut out = o.into_inner().map_err(io::IntoInnerError::into_error)?;
    out.seek(SeekFrom::Start(FTYP_LEN))?;
    out.write_all(&boxes::mdat_header(pos - FTYP_LEN))?;
    out.sync_all()?;
    Ok(())
}
