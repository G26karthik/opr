//! Colour description in the SPS VUI. Players that read only the bitstream guess BT.601 for small pictures,
//! so every SPS this engine writes says BT.709, limited range, whatever encoder made it. One rewrite here
//! covers every encoder, including those whose API cannot set it, and the SPS is stored only in the avcC.

/// The SPS with a VUI colour description of BT.709 limited range, every other bit as it was. The SPS is
/// returned unchanged when it already says so, or when it cannot be parsed (nothing safe to patch).
pub fn bt709(sps: &[u8]) -> Vec<u8> {
    patch(sps).unwrap_or_else(|| sps.to_vec())
}

const BT709: [u32; 3] = [1, 1, 1];
/// Video format 5 is "unspecified".
const UNSPECIFIED: u32 = 5;

/// Where the colour fields sit in the RBSP of an SPS; positions are bit offsets.
struct Layout {
    rbsp: Vec<u8>,
    /// The payload ends here: the rbsp_stop_one_bit sits at this position.
    end: usize,
    /// vui_parameters_present_flag.
    vui_at: usize,
    /// video_signal_type_present_flag to the end of the colour description, if the SPS has a VUI.
    signal: Option<Signal>,
    /// frame_cropping_flag.
    crop_at: usize,
    coding: Option<Coding>,
}

/// What is needed to read and write slice headers.
#[derive(Clone, Copy, Debug)]
pub(super) struct Coding {
    /// Bits of a frame number.
    pub number_bits: usize,
    /// Bits of the display order; None when it is the order in the stream.
    pub order_bits: Option<usize>,
    /// Pictures a decoder keeps to refer to.
    pub refs: usize,
    /// Size in blocks of 16x16 pixels.
    pub blocks: (u32, u32),
}

impl Coding {
    /// The size of the whole coded picture.
    pub fn pixels(&self) -> (u32, u32) {
        (self.blocks.0 * 16, self.blocks.1 * 16)
    }
}

/// None for what no encoder here produces: fields, other than 4:2:0 with 8 bits, pictures out of order.
pub(super) fn coding(sps: &[u8]) -> Option<Coding> {
    layout(sps)?.coding
}

/// The SPS without its cropping, so that a decoder shows the rows and columns it hides.
pub(super) fn uncropped(sps: &[u8]) -> Vec<u8> {
    let Some(l) = layout(sps) else { return sps.to_vec() };
    let mut w = BitWriter::default();
    w.copy(&l.rbsp, 0, l.crop_at);
    w.put(0, 1);
    w.copy(&l.rbsp, l.vui_at, l.end);
    [&sps[..1], &escape(&w.finish())].concat()
}

struct Signal {
    at: usize,
    end: usize,
    format: u32,
    full_range: bool,
    colour: Option<[u32; 3]>,
}

fn patch(sps: &[u8]) -> Option<Vec<u8>> {
    let l = layout(sps)?;
    let mut w = BitWriter::default();
    match &l.signal {
        Some(s) if !s.full_range && s.colour == Some(BT709) => return None,
        Some(s) => {
            w.copy(&l.rbsp, 0, s.at);
            signal(&mut w, s.format);
            w.copy(&l.rbsp, s.end, l.end);
        }
        None => {
            w.copy(&l.rbsp, 0, l.vui_at);
            w.put(1, 1); // vui_parameters_present_flag
            w.put(0, 2); // no aspect ratio, no overscan
            signal(&mut w, UNSPECIFIED);
            // No chroma location, timing, HRD or pic_struct, no bitstream restriction.
            w.put(0, 6);
        }
    }
    let mut out = vec![sps[0]];
    out.extend(escape(&w.finish()));
    Some(out)
}

fn signal(w: &mut BitWriter, format: u32) {
    w.put(1, 1);
    w.put(format, 3);
    w.put(0, 1); // limited range
    w.put(1, 1);
    for v in BT709 {
        w.put(v, 8);
    }
}

#[cfg(test)]
pub(crate) fn colour(sps: &[u8]) -> Option<(bool, [u32; 3])> {
    let s = layout(sps)?.signal?;
    Some((s.full_range, s.colour?))
}

fn layout(sps: &[u8]) -> Option<Layout> {
    let rbsp = unescape(sps.get(1..)?);
    let last = rbsp.iter().rposition(|&b| b != 0)?;
    let end = last * 8 + 7 - rbsp[last].trailing_zeros() as usize;
    let mut r = Bits { data: &rbsp, end, pos: 0 };
    let mut plain = true;
    let profile = r.u(8)?;
    r.u(16)?; // constraint flags, level_idc
    r.ue()?; // seq_parameter_set_id
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        let chroma = r.ue()?;
        if chroma == 3 {
            r.u(1)?;
        }
        plain = (chroma, r.ue()?, r.ue()?, r.u(1)?) == (1, 0, 0, 0);
        if r.u(1)? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if r.u(1)? == 1 {
                    let (mut last, mut next) = (8, 8);
                    for _ in 0..if i < 6 { 16 } else { 64 } {
                        if next != 0 {
                            next = (last + r.se()? + 256).rem_euclid(256);
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    let number_bits = r.ue()? as usize + 4;
    let mut order_bits = None;
    match r.ue()? {
        0 => order_bits = Some(r.ue()? as usize + 4),
        1 => {
            plain = false;
            r.u(1)?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()? {
                r.se()?;
            }
        }
        _ => {}
    }
    let refs = r.ue()?.max(1) as usize;
    r.u(1)?;
    let blocks = (r.ue()?.checked_add(1)?, r.ue()?.checked_add(1)?);
    if r.u(1)? == 0 {
        plain = false;
        r.u(1)?; // mb_adaptive_frame_field_flag
    }
    r.u(1)?; // direct_8x8_inference_flag
    let small = number_bits <= 16 && order_bits.is_none_or(|b| b <= 16) && refs <= 16 && blocks.0.max(blocks.1) <= 1024;
    let coding = (plain && small).then_some(Coding { number_bits, order_bits, refs, blocks });
    let crop_at = r.pos;
    if r.u(1)? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    let vui_at = r.pos;
    let mut layout = Layout { rbsp: Vec::new(), end, vui_at, signal: None, crop_at, coding };
    if r.u(1)? == 1 {
        if r.u(1)? == 1 && r.u(8)? == 255 {
            r.u(32)?; // Extended_SAR
        }
        if r.u(1)? == 1 {
            r.u(1)?;
        }
        let at = r.pos;
        let mut s = Signal { at, end: 0, format: UNSPECIFIED, full_range: false, colour: None };
        if r.u(1)? == 1 {
            s.format = r.u(3)?;
            s.full_range = r.u(1)? == 1;
            if r.u(1)? == 1 {
                s.colour = Some([r.u(8)?, r.u(8)?, r.u(8)?]);
            }
        }
        s.end = r.pos;
        layout.signal = Some(s);
    }
    layout.rbsp = rbsp;
    Some(layout)
}

pub(super) struct Bits<'a> {
    data: &'a [u8],
    end: usize,
    pub pos: usize,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, end: data.len() * 8, pos: 0 }
    }

    pub fn u(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            if self.pos >= self.end {
                return None;
            }
            v = v << 1 | u32::from(self.data[self.pos / 8] >> (7 - self.pos % 8) & 1);
            self.pos += 1;
        }
        Some(v)
    }

    pub fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.u(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + u64::from(self.u(zeros)?)) as u32)
    }

    pub fn se(&mut self) -> Option<i32> {
        let k = i64::from(self.ue()?);
        Some(if k % 2 == 1 { (k + 1) / 2 } else { -(k / 2) } as i32)
    }
}

#[derive(Clone, Default)]
pub(super) struct BitWriter {
    pub bytes: Vec<u8>,
    pub bits: usize,
}

impl BitWriter {
    pub fn ue(&mut self, v: u32) {
        let n = u64::from(v) + 1;
        let len = 64 - n.leading_zeros() as usize;
        self.put(0, len - 1);
        self.put((n >> 1) as u32, len - 1);
        self.put(n as u32 & 1, 1);
    }

    pub fn se(&mut self, v: i32) {
        self.ue(if v > 0 { v as u32 * 2 - 1 } else { v.unsigned_abs() * 2 });
    }

    pub fn put(&mut self, value: u32, n: usize) {
        for i in (0..n).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= ((value >> i & 1) as u8) << (7 - self.bits % 8);
            self.bits += 1;
        }
    }

    pub fn copy(&mut self, data: &[u8], from: usize, to: usize) {
        for p in from..to {
            self.put(u32::from(data[p / 8] >> (7 - p % 8) & 1), 1);
        }
    }

    /// Adds the rbsp_stop_one_bit; the rest of the last byte stays zero.
    fn finish(mut self) -> Vec<u8> {
        self.put(1, 1);
        self.bytes
    }
}

/// Removes the emulation prevention bytes (00 00 03 -> 00 00).
pub(super) fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// Inserts them again (00 00 0x -> 00 00 03 0x for x up to 3).
pub(super) fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + 2);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ue(w: &mut BitWriter, v: u32) {
        w.ue(v);
    }

    /// What the VUI carries besides the colour: aspect ratio, overscan, chroma location, timing and a
    /// bitstream restriction, so that the bits after the colour description have to move intact.
    fn full_vui(w: &mut BitWriter, signal: Option<(u32, u32, Option<[u32; 3]>)>) {
        w.put(1, 1);
        w.put(1, 1);
        w.put(255, 8);
        w.put(4, 16);
        w.put(3, 16);
        w.put(1, 1);
        w.put(1, 1);
        match signal {
            None => w.put(0, 1),
            Some((format, full, colour)) => {
                w.put(1, 1);
                w.put(format, 3);
                w.put(full, 1);
                w.put(colour.is_some().into(), 1);
                for v in colour.into_iter().flatten() {
                    w.put(v, 8);
                }
            }
        }
        w.put(1, 1);
        ue(w, 1);
        ue(w, 1);
        w.put(1, 1);
        w.put(1, 32);
        w.put(60, 32);
        w.put(1, 1);
        w.put(0, 3); // no HRD, no pic_struct
        w.put(1, 1);
        w.put(1, 1);
        for v in [0, 0, 10, 10, 0, 1] {
            ue(w, v);
        }
    }

    /// A High profile SPS, with scaling lists (one explicit, one "use default") when asked.
    fn sps(scaling: bool, vui: impl FnOnce(&mut BitWriter)) -> Vec<u8> {
        let mut w = BitWriter::default();
        w.put(100, 8);
        w.put(0, 8);
        w.put(41, 8);
        ue(&mut w, 0);
        ue(&mut w, 1);
        ue(&mut w, 0);
        ue(&mut w, 0);
        w.put(0, 1);
        w.put(scaling.into(), 1);
        if scaling {
            w.put(1, 1);
            ue(&mut w, 3); // se +2: the first of 16 entries becomes 10
            for _ in 1..16 {
                w.put(1, 1); // se 0
            }
            w.put(1, 1);
            ue(&mut w, 16); // se -8: next scale 0, "use default", ends the list
            w.put(0, 6);
        }
        ue(&mut w, 0);
        ue(&mut w, 2);
        ue(&mut w, 1);
        w.put(0, 1);
        ue(&mut w, 119);
        ue(&mut w, 67);
        w.put(1, 1);
        w.put(1, 1);
        w.put(1, 1); // frame cropping
        for v in [0, 0, 0, 4] {
            ue(&mut w, v);
        }
        vui(&mut w);
        let mut out = vec![0x67];
        out.extend(escape(&w.finish()));
        out
    }

    const WANTED: Option<(bool, [u32; 3])> = Some((false, BT709));

    #[test]
    fn adds_a_vui_to_an_sps_without_one() {
        for scaling in [false, true] {
            let plain = sps(scaling, |w| w.put(0, 1));
            assert_eq!(colour(&plain), None);
            let patched = bt709(&plain);
            assert_eq!(colour(&patched), WANTED);
            // Everything before the VUI is untouched: the patched SPS starts with the same bits.
            let (a, b) = (layout(&plain).unwrap(), layout(&patched).unwrap());
            assert_eq!(a.vui_at, b.vui_at);
            assert_eq!(a.rbsp[..a.vui_at / 8], b.rbsp[..a.vui_at / 8]);
            assert_eq!(patched, bt709(&patched));
        }
    }

    #[test]
    fn replaces_or_inserts_the_colour_and_keeps_the_rest_of_the_vui() {
        let with = |s| sps(true, |w| full_vui(w, s));
        let want = with(Some((5, 0, Some(BT709))));
        assert_eq!(bt709(&with(None)), want);
        assert_eq!(bt709(&with(Some((5, 0, None)))), want);
        assert_eq!(bt709(&with(Some((5, 1, Some([6, 6, 6]))))), want);
        assert_eq!(bt709(&with(Some((5, 1, Some(BT709))))), want);
        // The video format is the encoder's to state.
        assert_eq!(bt709(&with(Some((2, 0, None)))), with(Some((2, 0, Some(BT709)))));
        assert_eq!(bt709(&want), want);
        assert_eq!(colour(&want), WANTED);
    }

    #[test]
    fn keeps_emulation_prevention_valid() {
        // An x264 1080p SPS whose VUI holds 00 00 03 sequences.
        let real = [
            0x67, 0x64, 0x00, 0x28, 0xac, 0xd9, 0x40, 0x78, 0x02, 0x27, 0xe5, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04,
            0x00, 0x00, 0x03, 0x00, 0xf0, 0x3c, 0x60, 0xc6, 0x58,
        ];
        let patched = bt709(&real);
        assert_eq!(colour(&patched), WANTED);
        assert!(!patched.windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] < 3));
    }

    #[test]
    fn leaves_what_it_cannot_parse_alone() {
        for junk in [&[0x67][..], &[0x67, 100, 0], &[0x67, 0, 0, 0, 0, 0, 0]] {
            assert_eq!(bt709(junk), junk);
        }
    }
}
