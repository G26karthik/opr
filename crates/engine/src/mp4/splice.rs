//! Lets a cut start at any H.264 frame without an encoder and without a loss.
//!
//! A frame between two key frames only says how it differs from an earlier picture, so what is left of a recording
//! after a cut lacks the picture it builds on. Every decoder reconstructs the same pixels from the same stream, bit
//! for bit. So those pixels are decoded once and stored exactly (`exact`), in a new key frame that takes the place of
//! everything before the cut. The later frames then decode to exactly what they were before. Their compressed pictures
//! are copied; only their headers are written again, because frame numbers count from the last key frame and because a
//! kept picture may have another name now.
//!
//! Exactly is not a matter of taste: with a picture that was only close (62 dB, coded anew at quantiser 4), the frames
//! after it drifted away while it moved, to 39 dB within eight seconds.
//!
//! What the encoders here never produce (CAVLC, fields, B frames, several references) is refused; the caller
//! then starts at the next key frame.

use super::exact;
use super::slice::{HEADER, Header, Marks, Stream, nals, sized};
use super::sps::{self, escape, unescape};
use crate::{Result, frame::Nv12};

/// A picture at `.0` in the stream, handed over whole: with the rows and columns that cropping hides.
pub(crate) type Each<'a> = &'a mut dyn FnMut(usize, &Nv12) -> Result<()>;
/// Decodes Annex B access units, the first a key frame with its parameter sets, to pictures of a size.
pub(crate) type Decode<'a> = &'a dyn Fn(&[Vec<u8>], (u32, u32), Each) -> Result<()>;

/// The samples `cut..` of `samples` (from one key frame up to the next) as they have to be stored when nothing
/// before `cut` is. None when this stream is not one that can be cut here.
pub(super) fn splice(avcc: &[u8], samples: &[Vec<u8>], cut: usize, decode: Decode) -> Result<Option<Vec<Vec<u8>>>> {
    let Some(stream) = Stream::new(avcc) else { return Ok(None) };
    let Some(plan) = stream.plan(samples, cut) else { return Ok(None) };
    let mut out: Vec<Vec<u8>> = samples[cut..]
        .iter()
        .zip(&plan)
        .map(|(s, frame)| match frame {
            Frame::Copied(headers) => stream.copy(s, headers),
            Frame::Exact(..) => vec![], // once it is decoded
        })
        .collect();
    let last = cut + plan.iter().rposition(|p| matches!(p, Frame::Exact(..))).unwrap_or(0);
    let units: Vec<_> = samples[..=last].iter().enumerate().map(|(i, s)| stream.annexb(s, i == 0)).collect();
    let mut seen = 0;
    decode(&units, stream.coding.pixels(), &mut |i, picture| {
        seen = i + 1;
        if let Some(at) = i.checked_sub(cut)
            && let Frame::Exact(header, nal) = &plan[at]
        {
            out[at] = sized(&[stream.exact(picture, header, *nal)]);
        }
        Ok(())
    })?;
    Ok((seen == units.len()).then_some(out))
}

/// The last of `samples` (from a key frame on) as a decoder shows it. None for a stream that cannot be read here.
pub(super) fn last_picture(avcc: &[u8], samples: &[Vec<u8>], decode: Decode) -> Result<Option<Nv12>> {
    let Some(stream) = Stream::new(avcc) else { return Ok(None) };
    let units: Vec<_> = samples.iter().enumerate().map(|(i, s)| stream.annexb(s, i == 0)).collect();
    let mut last = None;
    decode(&units, stream.coding.pixels(), &mut |i, picture| {
        if i + 1 == units.len() {
            last = Some(Nv12 { data: picture.data.clone(), ..*picture });
        }
        Ok(())
    })?;
    Ok(last)
}

/// What becomes of a frame.
enum Frame {
    /// Its picture is stored whole, under this header and NAL unit type byte.
    Exact(Header, u8),
    /// Its slices are copied under these headers.
    Copied(Vec<Header>),
}

/// The name of a kept picture: its frame number, or its long-term index.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Name {
    Short(u32),
    Long(u32),
}

/// The decoded picture buffer of a decoder: which frames can be referred to, and how (H.264 8.2.4 and 8.2.5).
struct Kept {
    pictures: Vec<(usize, Name)>,
    room: usize,
    /// Frame numbers count up to this one and start again.
    wrap: u32,
}

impl Kept {
    fn find(&self, name: Name) -> Option<usize> {
        self.pictures.iter().find(|p| p.1 == name).map(|p| p.0)
    }

    fn name(&self, frame: usize) -> Option<Name> {
        self.pictures.iter().find(|p| p.0 == frame).map(|p| p.1)
    }

    /// How long ago a frame number was, seen from `now`.
    fn age(&self, number: u32, now: u32) -> u32 {
        (now + self.wrap - number) % self.wrap
    }

    /// The reference a P slice starts with when its header does not change the order: the newest frame.
    fn usual(&self, now: u32) -> Option<usize> {
        let short = |p: &&(usize, Name)| if let Name::Short(n) = p.1 { Some(self.age(n, now)) } else { None };
        let long = |p: &&(usize, Name)| if let Name::Long(n) = p.1 { n } else { u32::MAX };
        let newest = self.pictures.iter().filter(|p| short(p).is_some()).min_by_key(short);
        newest.or_else(|| self.pictures.iter().min_by_key(long)).map(|p| p.0)
    }

    /// The picture a P slice refers to.
    fn target(&self, h: &Header) -> Option<usize> {
        match h.moves.first() {
            None => self.usual(h.number),
            Some(&(0, back)) => self.find(Name::Short((h.number + self.wrap - (back + 1) % self.wrap) % self.wrap)),
            Some(&(1, on)) => self.find(Name::Short((h.number + on + 1) % self.wrap)),
            Some(&(2, long)) => self.find(Name::Long(long)),
            Some(_) => None,
        }
    }

    fn drop_name(&mut self, name: Name) {
        self.pictures.retain(|p| p.1 != name);
    }

    /// The orders with which `frame` brings this buffer to what the `other` one keeps, as far as it has it.
    fn follow(&self, other: &Self, frame: usize, now: u32) -> Option<Marks> {
        let (mut orders, mut longs) = (vec![], vec![]);
        for &(old, name) in &self.pictures {
            match (name, other.name(old)) {
                (Name::Short(n), None) => orders.push((1, self.age(n, now).checked_sub(1)?, 0)),
                (Name::Long(n), None) => orders.push((2, n, 0)),
                // Its number would come around again.
                (Name::Short(n), Some(Name::Long(to))) => longs.push((3, self.age(n, now).checked_sub(1)?, to)),
                _ => {}
            }
        }
        if let Some(Name::Long(n)) = other.name(frame) {
            longs.push((6, n, 0));
        }
        if !longs.is_empty() {
            orders.push((4, self.room as u32, 0)); // how many long-term names there may be
        }
        orders.append(&mut longs);
        Some(if orders.is_empty() { Marks::Oldest } else { Marks::Orders(orders) })
    }

    /// Carries out the marks of `frame`. None for what a decoder would call an error.
    fn mark(&mut self, frame: usize, h: &Header) -> Option<()> {
        let mut name = Name::Short(h.number);
        match &h.marks {
            Marks::Key { long } => {
                self.pictures.clear();
                name = if *long { Name::Long(0) } else { name };
            }
            Marks::Oldest => {
                if self.pictures.len() >= self.room {
                    let age = |n: Name| if let Name::Short(n) = n { Some(self.age(n, h.number)) } else { None };
                    let oldest = self.pictures.iter().filter(|p| age(p.1).is_some()).max_by_key(|p| age(p.1))?.1;
                    self.drop_name(oldest);
                }
            }
            Marks::Orders(orders) => {
                for &(order, a, b) in orders {
                    let short = Name::Short((h.number + self.wrap - (a + 1) % self.wrap) % self.wrap);
                    match order {
                        1 => self.drop_name(short),
                        2 => self.drop_name(Name::Long(a)),
                        3 => {
                            self.drop_name(Name::Long(b));
                            self.pictures.iter_mut().find(|p| p.1 == short)?.1 = Name::Long(b);
                        }
                        4 => self.pictures.retain(|p| !matches!(p.1, Name::Long(n) if n >= a)),
                        6 => {
                            self.drop_name(Name::Long(a));
                            name = Name::Long(a);
                        }
                        _ => return None,
                    }
                }
            }
        }
        let free = self.find(name).is_none();
        self.pictures.push((frame, name));
        (free && self.pictures.len() <= self.room).then_some(())
    }
}

impl Stream {
    /// A stored sample as an Annex B access unit; the first one brings the parameter sets, which ask for the
    /// whole picture: later frames may refer to what cropping hides.
    fn annexb(&self, sample: &[u8], first: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(sample.len() + 128);
        let whole = first.then(|| sps::uncropped(&self.sps));
        let sets = whole.iter().map(|s| &s[..]).chain(first.then_some(&self.pps[..]));
        let stated = self.stated(sample);
        for nal in sets.chain(nals(stated.as_deref().unwrap_or(sample))) {
            out.extend([0, 0, 0, 1]);
            out.extend(nal);
        }
        out
    }

    /// Follows what a decoder keeps, once for the whole stream and once for the one that starts at `cut`, and
    /// gives every frame from there on a header with which it finds the same picture.
    fn plan(&self, samples: &[Vec<u8>], cut: usize) -> Option<Vec<Frame>> {
        let kept = || Kept { pictures: Vec::new(), room: self.coding.refs, wrap: 1 << self.coding.number_bits };
        let (mut old, mut new) = (kept(), kept());
        let mut plan = Vec::with_capacity(samples.len() - cut);
        let (mut number, mut order) = (0, 0);
        for (i, sample) in samples.iter().enumerate() {
            let mut slices = Vec::new();
            let mut nal = 0;
            for unit in nals(sample).filter(|n| matches!(n[0] & 31, 1..=5)) {
                if !matches!(unit[0] & 31, 1 | 5) || (nal != 0 && nal != unit[0]) {
                    return None; // data partitions
                }
                nal = unit[0];
                slices.push(self.header(nal, &unescape(&unit[1..unit.len().min(HEADER)]))?.0);
            }
            let first = slices.first()?.clone();
            let is_kept = nal >> 5 & 3 != 0;
            if first.idr.is_some() != (i == 0) {
                return None;
            }
            let target = if first.inter() { Some(old.target(&first)?) } else { None };
            if slices.iter().any(|s| s.inter() && old.target(s) != target) {
                return None;
            }
            if is_kept {
                old.mark(i, &first)?;
            }
            if i < cut {
                continue;
            }
            if i == cut {
                // Frame numbers count the kept frames since the key frame, which this one becomes.
                number = first.number + old.wrap - u32::from(!is_kept);
                order = first.order;
                let marks = Marks::Key { long: old.name(i) == Some(Name::Long(0)) };
                let h = Header { kind: 7, idr: Some(0), marks, deblock: (1, 0, 0), ..Header::default() };
                new.mark(i, &h)?;
                plan.push(Frame::Exact(h, 0x65));
                continue;
            }
            let now = (first.number + old.wrap - number % old.wrap) % old.wrap;
            let back = |n: u32| new.age(n, now).checked_sub(1);
            let known = target.map(|t| new.name(t));
            let moves = match known.flatten() {
                Some(_) if new.usual(now) == target => vec![],
                Some(Name::Short(n)) => vec![(0, back(n)?)],
                Some(Name::Long(n)) => vec![(2, n)],
                None => vec![],
            };
            let marks = if is_kept { new.follow(&old, i, now)? } else { Marks::Oldest };
            for s in &mut slices {
                (s.number, s.marks) = (now, marks.clone());
                s.order = self.coding.order_bits.map_or(0, |bits| s.order.wrapping_sub(order) & ((1 << bits) - 1));
                s.moves = if s.inter() { moves.clone() } else { vec![] };
            }
            if is_kept {
                new.mark(i, &slices[0])?;
            }
            plan.push(if known == Some(None) {
                // It builds on a picture from before the cut: its own picture is stored whole as well.
                let own = slices.swap_remove(0);
                Frame::Exact(Header { first: 0, kind: 7, moves: vec![], qp: 0, deblock: (1, 0, 0), ..own }, nal)
            } else {
                Frame::Copied(slices)
            });
        }
        Some(plan)
    }

    /// A NAL unit that decodes to exactly `picture`.
    fn exact(&self, picture: &Nv12, h: &Header, nal: u8) -> Vec<u8> {
        let finest = Header { qp: -26 - self.qp, ..h.clone() };
        let w = self.write(&finest, nal >> 5 & 3 != 0);
        [&[nal], &escape(&exact::slice(w, picture, self.large))[..]].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::super::slice::tests::{nal, stream};
    use super::*;
    use crate::{platform, video::Nv12Encoder};

    /// Frames as an encoder with long-term references makes them, and the frame that each one refers to.
    fn frames(s: &Stream, n: usize, mut dice: impl FnMut(u32) -> u32) -> (Vec<Vec<u8>>, Vec<Option<usize>>) {
        let mut kept = Kept { pictures: vec![], room: s.coding.refs, wrap: 1 << s.coding.number_bits };
        let (mut samples, mut targets, mut number) = (vec![], vec![], 0);
        for i in 0..n {
            let key = i == 0;
            let passing = !key && dice(6) == 0; // no later frame may refer to it
            let mut h = Header { kind: if key { 7 } else { 5 }, number: number % kept.wrap, ..Header::default() };
            h.order = i as u32 * 2 % (1 << s.coding.order_bits.unwrap_or(4));
            h.deblock.0 = 1;
            if key {
                (h.idr, h.marks) = (Some(0), Marks::Key { long: dice(2) == 0 });
            } else {
                match kept.pictures[dice(kept.pictures.len() as u32) as usize].1 {
                    _ if dice(3) > 0 => {}
                    Name::Long(n) => h.moves = vec![(2, n)],
                    Name::Short(n) => h.moves = vec![(0, kept.age(n, h.number) - 1)],
                }
                let longs = kept.pictures.iter().filter(|p| matches!(p.1, Name::Long(_))).count();
                if !passing && dice(4) == 0 && longs < 2 {
                    let mut orders = vec![(4, 2, 0)];
                    if kept.pictures.len() == kept.room {
                        let oldest = kept.pictures.iter().find_map(|p| match p.1 {
                            Name::Short(n) => Some(kept.age(n, h.number) - 1),
                            Name::Long(_) => None,
                        });
                        orders.push((1, oldest.unwrap(), 0));
                    }
                    orders.push((6, dice(2), 0));
                    h.marks = Marks::Orders(orders);
                }
            }
            targets.push(if key { None } else { kept.target(&h) });
            assert!(key || targets[i].is_some());
            let kind = if key { 0x65 } else { if passing { 0x01 } else { 0x41 } };
            samples.push(sized(&[nal(s, &h, kind, &[i as u8, 0, 0, 1, 0x80])]));
            if !passing {
                kept.mark(i, &h).unwrap();
                number += 1;
            }
        }
        (samples, targets)
    }

    #[test]
    fn every_frame_after_a_cut_still_finds_its_picture() {
        let mut seed = 7u32;
        let mut dice = |sides: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % sides
        };
        let mut whole = 0;
        for round in 0..300 {
            let s = stream([None, Some(5)][round % 2]);
            let (samples, targets) = frames(&s, 40, &mut dice);
            let cut = 1 + dice(38) as usize;
            let plan = s.plan(&samples, cut).expect("a stream that can be cut");
            // What a decoder makes of the new stream alone.
            let mut kept = Kept { pictures: vec![], room: s.coding.refs, wrap: 16 };
            for (i, frame) in (cut..).zip(&plan) {
                let h = match frame {
                    Frame::Exact(h, kind) => {
                        assert!((i == cut) == h.idr.is_some());
                        assert!(
                            i == cut
                                || targets[i].unwrap() < cut
                                || !kept.pictures.iter().any(|p| Some(p.0) == targets[i])
                        );
                        whole += 1;
                        let (read, _) = s.header(*kind, &unescape(&nal(&s, h, *kind, &[])[1..])).unwrap();
                        (read, *kind)
                    }
                    Frame::Copied(headers) => {
                        let copy = s.copy(&samples[i], headers);
                        let unit = nals(&copy).next().unwrap();
                        let rbsp = unescape(&unit[1..]);
                        let (h, data) = s.header(unit[0], &rbsp).unwrap();
                        assert_eq!(rbsp[data..], [i as u8, 0, 0, 1, 0x80], "the picture data is untouched");
                        assert_eq!(kept.target(&h), targets[i], "frame {i} of a cut at {cut}");
                        assert_eq!(h.order, s.coding.order_bits.map_or(0, |_| (i - cut) as u32 * 2 % 32));
                        (h, unit[0])
                    }
                };
                if h.1 >> 5 != 0 {
                    kept.mark(i, &h.0).expect("no order about a picture that is not there");
                }
            }
        }
        assert!(whole > 330, "some frames refer to pictures from before the cut: {whole}");
    }

    #[test]
    fn other_streams_are_left_alone() {
        assert!(Stream::new(&[]).is_none());
        assert!(Stream::new(&[1, 100, 0, 40, 0xff, 0xe1, 0, 2, 0x67, 100, 1, 0, 1, 0x68]).is_none());
        let s = stream(None);
        // Two references, and an order that starts the numbers again.
        let two = [0x41, 0b1111_0000, 0b1010_1000];
        assert!(s.plan(&[sized(&[two.to_vec()])], 0).is_none());
    }

    /// A recording of this computer's encoder with one key frame, cut where no key frame is: every picture after the
    /// cut is the very same, and nothing from before it is in the file.
    #[test]
    fn a_cut_between_key_frames_starts_there_and_changes_no_picture() {
        // The encoder this computer prefers, and the one of a computer without a graphics chip.
        #[cfg(target_os = "macos")]
        let encoders = [platform::camera_encoder];
        #[cfg(not(target_os = "macos"))]
        let encoders = [platform::camera_encoder, platform::software_encoder];
        for encoder in encoders {
            cut_and_compare(encoder((320, 240), 30).unwrap(), (320, 240));
            cut_and_compare(encoder((1280, 720), 30).unwrap(), (1280, 720));
        }
    }

    fn cut_and_compare(mut encoder: Box<dyn Nv12Encoder>, (w, h): (u32, u32)) {
        use crate::{
            mp4::{Mp4Writer, VideoTrack, avc, trim},
            video::{FrameHint, VideoPacket},
        };
        use std::{fs, process::Command};
        const FRAME: i64 = 33_333_333;
        let path = |name| std::env::temp_dir().join(format!("opr-splice-{name}-{}.mp4", std::process::id()));
        let (src, out) = (path("src"), path("out"));
        let _ = (fs::remove_file(&src), fs::remove_file(&out));
        let mut writer = Mp4Writer::create(&src, VideoTrack { w, h, codec: Default::default() }, vec![]).unwrap();
        println!("{} at {w} x {h}", encoder.name());
        let mut samples = vec![];
        let mut sink = |p: VideoPacket| {
            let mut sample = vec![];
            avc::convert(&p.data, &mut sample)?;
            samples.push(sample);
            writer.video(&p)
        };
        for n in 0..60u32 {
            let mut picture = Nv12::new(w, h);
            for (i, v) in picture.data.iter_mut().enumerate() {
                let (x, y) = (i as u32 % w, i as u32 / w);
                // Plain, moving and, in one corner, noise that takes the most room.
                *v = match (x / 40 + y / 40) % 2 {
                    _ if x < 64 && y < 64 => {
                        (x * 7919 + y * 104_729 + n * 31).wrapping_mul(2_654_435_761).to_be_bytes()[0]
                    }
                    0 => 90,
                    _ => 40 + ((x + 2 * y + 5 * n) / 3 % 150) as u8,
                };
            }
            let hint = FrameHint { key: n == 0, qp: 26, camera: 0 };
            encoder.encode(&picture, i64::from(n) * FRAME, hint, &mut sink).unwrap();
        }
        encoder.finish(&mut sink).unwrap();
        writer.finish(60 * FRAME).unwrap();
        let at = 25 * FRAME + FRAME / 2;
        let (start, _) = trim(&src, &out, at, i64::MAX / 2).unwrap();
        assert!((start - at).abs() < 20_000, "starts at {start} ns, not {at}");
        let shown = |path, at| crate::mp4::still(path, at).unwrap();
        let first = super::super::trim::sources(&mut fs::File::open(&out).unwrap()).unwrap()[0].items[0].size;
        assert!(first < w * h / 2, "{first} bytes for {w}x{h}, a third of the pixels");
        for later in [0, 1, 9, 30] {
            assert!(shown(&src, at + later * FRAME) == shown(&out, later * FRAME), "{later} frames on");
        }
        assert!(shown(&src, at) != shown(&src, 0));
        assert!((crate::mp4::length(&out).unwrap() - (60 * FRAME - at)).abs() < 50_000);
        let file = fs::read(&out).unwrap();
        assert!(samples[..=25].iter().all(|s| !file.windows(s.len()).any(|w| w == s)), "nothing from before the cut");
        if let Some(ffmpeg) = crate::testing::tool("ffmpeg") {
            let pictures = |path| {
                let args = ["-fps_mode", "passthrough", "-f", "framemd5", "-"];
                let out = Command::new(&ffmpeg).args(["-v", "error", "-i"]).arg(path).args(args).output().unwrap();
                assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
                let text = String::from_utf8(out.stdout).unwrap();
                let sums =
                    text.lines().filter(|l| !l.starts_with('#')).map(|l| l.rsplit(',').next().unwrap().to_owned());
                sums.collect::<Vec<_>>()
            };
            let (before, after) = (pictures(&src), pictures(&out));
            assert_eq!((before.len(), after.len()), (60, 35));
            assert!(before[25..] == after);
        }
        let _ = (fs::remove_file(src), fs::remove_file(out));
    }
}
