//! Reads and writes the headers of H.264 slices, whose compressed pictures stay as they are.
//!
//! What the encoders here never produce (CAVLC, fields, B frames, several references) is refused.

use super::sps::{self, BitWriter, Bits, Coding, escape, unescape};

/// No slice header here is longer, in bytes with those that prevent a start code.
pub(super) const HEADER: usize = 256;

pub(super) struct Stream {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub coding: Coding,
    pub pps_id: u32,
    /// Whether slices state the order of a second field (they never have one here).
    pub bottom: bool,
    /// Whether P slices have to state that they use one reference, because the default is another number.
    pub state_refs: bool,
    /// Whether slices state what the deblocking filter does. If not, it runs, which changes nothing at quantiser 0.
    pub deblocking: bool,
    /// pic_init_qp_minus26
    pub qp: i32,
    /// Whether blocks say which transform they use (transform_8x8_mode_flag).
    pub large: bool,
}

/// A slice header, without what these streams never have.
#[derive(Clone, Debug, Default)]
pub(super) struct Header {
    pub first: u32,
    /// 0 for P, 2 for I (5 and 7 when all slices of the picture are the same).
    pub kind: u32,
    pub number: u32,
    pub idr: Option<u32>,
    pub order: u32,
    pub bottom: i32,
    /// Changes to the list of references: only the first names the picture in use.
    pub moves: Vec<(u32, u32)>,
    pub marks: Marks,
    pub cabac: u32,
    pub qp: i32,
    pub deblock: (u32, i32, i32),
}

/// What happens to the kept pictures after a frame.
#[derive(Clone, Debug, Default)]
pub(super) enum Marks {
    /// The oldest one goes when there is no room.
    #[default]
    Oldest,
    Key {
        long: bool,
    },
    /// memory_management_control_operation and its operands.
    Orders(Vec<(u32, u32, u32)>),
}

impl Header {
    pub fn inter(&self) -> bool {
        self.kind.is_multiple_of(5)
    }
}

impl Stream {
    /// From the body of an `avcC` box with one SPS and one PPS.
    pub fn new(avcc: &[u8]) -> Option<Self> {
        let set = |at: usize| {
            let n = usize::from(u16::from_be_bytes(avcc.get(at..at + 2)?.try_into().ok()?));
            Some((avcc.get(at + 2..at + 2 + n)?, at + 2 + n))
        };
        if avcc.get(4)? & 3 != 3 || avcc.get(5)? & 31 != 1 {
            return None;
        }
        let (sps, next) = set(6)?;
        if *avcc.get(next)? != 1 {
            return None;
        }
        let (pps, _) = set(next + 1)?;
        let coding = sps::coding(sps)?;
        let rbsp = unescape(pps.get(1..)?);
        let mut r = Bits::new(&rbsp);
        let pps_id = r.ue()?;
        r.ue()?; // seq_parameter_set_id, there is only one
        let cabac = r.u(1)? == 1;
        let bottom = r.u(1)? == 1;
        let groups = r.ue()?;
        let refs = r.ue()?;
        r.ue()?;
        let weighted = r.u(3)? >> 2 == 1; // with weighted_bipred_idc, which is for B slices
        let qp = r.se()?;
        r.se()?;
        let blue = r.se()?;
        let deblocking = r.u(1)? == 1;
        r.u(1)?; // constrained_intra_pred_flag
        let redundant = r.u(1)? == 1;
        let last = rbsp.iter().rposition(|&b| b != 0)?;
        let (mut large, mut red) = (false, blue);
        if r.pos < last * 8 + 7 - rbsp[last].trailing_zeros() as usize {
            large = r.u(1)? == 1;
            if r.u(1)? == 1 {
                return None; // scaling matrices
            }
            red = r.se()?;
        }
        let usual = cabac && groups == 0 && !weighted && !redundant;
        // A colour that is coarser than the brightness could not be stored exactly (`exact`).
        (usual && blue.max(red) <= 0).then_some(Self {
            sps: sps.to_vec(),
            pps: pps.to_vec(),
            coding,
            pps_id,
            bottom,
            state_refs: refs != 0,
            deblocking,
            qp,
            large,
        })
    }

    /// The sample with what the standard wants said before a picture gets a long-term name: how many there may be.
    /// NVIDIA's encoder leaves it out. Most players do not mind, but OpenH264 stops decoding there. None when there is
    /// nothing to add.
    pub fn stated(&self, sample: &[u8]) -> Option<Vec<u8>> {
        let mut found = false;
        let headers: Vec<Header> = nals(sample)
            .filter(|n| matches!(n[0] & 31, 1 | 5))
            .map(|n| {
                let (mut h, _) = self.header(n[0], &unescape(&n[1..n.len().min(HEADER)]))?;
                if let Marks::Orders(orders) = &mut h.marks
                    && !orders.iter().any(|o| o.0 == 4)
                    && let Some(at) = orders.iter().position(|o| matches!(o.0, 3 | 6))
                {
                    orders.insert(at, (4, self.coding.refs as u32, 0));
                    found = true;
                }
                Some(h)
            })
            .collect::<Option<_>>()?;
        found.then(|| self.copy(sample, &headers))
    }

    /// The header of a slice and where its CABAC data starts in `rbsp`, the NAL unit without its first byte.
    pub fn header(&self, nal: u8, rbsp: &[u8]) -> Option<(Header, usize)> {
        let (idr, kept) = (nal & 31 == 5, nal >> 5 & 3 != 0);
        let mut r = Bits::new(rbsp);
        let mut h = Header { first: r.ue()?, kind: r.ue()?, ..Header::default() };
        if !matches!(h.kind % 5, 0 | 2) || r.ue()? != self.pps_id {
            return None;
        }
        h.number = r.u(self.coding.number_bits)?;
        h.idr = if idr { Some(r.ue()?) } else { None };
        if let Some(bits) = self.coding.order_bits {
            h.order = r.u(bits)?;
            h.bottom = if self.bottom { r.se()? } else { 0 };
        }
        if h.inter() {
            let refs = if r.u(1)? == 1 { r.ue()? } else { self.state_refs.into() };
            if refs != 0 {
                return None;
            }
            if r.u(1)? == 1 {
                loop {
                    match r.ue()? {
                        3 => break,
                        op if h.moves.len() < 32 => h.moves.push((op, r.ue()?)),
                        _ => return None,
                    }
                }
            }
        }
        if kept && idr {
            r.u(1)?; // no_output_of_prior_pics_flag
            h.marks = Marks::Key { long: r.u(1)? == 1 };
        } else if kept && r.u(1)? == 1 {
            let mut orders = Vec::new();
            loop {
                match r.ue()? {
                    0 => break,
                    3 => orders.push((3, r.ue()?, r.ue()?)),
                    order @ (1 | 2 | 4 | 6) if orders.len() < 64 => orders.push((order, r.ue()?, 0)),
                    _ => return None,
                }
            }
            h.marks = Marks::Orders(orders);
        }
        if h.inter() {
            h.cabac = r.ue()?;
        }
        h.qp = r.se()?;
        if self.deblocking {
            h.deblock.0 = r.ue()?;
            if h.deblock.0 != 1 {
                (h.deblock.1, h.deblock.2) = (r.se()?, r.se()?);
            }
        }
        Some((h, r.pos.div_ceil(8)))
    }

    /// The header as bits, up to where the CABAC data starts.
    pub fn write(&self, h: &Header, kept: bool) -> BitWriter {
        let mut w = BitWriter::default();
        w.ue(h.first);
        w.ue(h.kind);
        w.ue(self.pps_id);
        w.put(h.number, self.coding.number_bits);
        if let Some(id) = h.idr {
            w.ue(id);
        }
        if let Some(bits) = self.coding.order_bits {
            w.put(h.order, bits);
            if self.bottom {
                w.se(h.bottom);
            }
        }
        if h.inter() {
            w.put(self.state_refs.into(), 1);
            if self.state_refs {
                w.ue(0);
            }
            w.put((!h.moves.is_empty()).into(), 1);
            if !h.moves.is_empty() {
                for &(op, n) in &h.moves {
                    w.ue(op);
                    w.ue(n);
                }
                w.ue(3);
            }
        }
        match &h.marks {
            _ if !kept => {}
            Marks::Oldest => w.put(0, 1),
            Marks::Key { long } => w.put((*long).into(), 2),
            Marks::Orders(orders) => {
                w.put(1, 1);
                for &(order, a, b) in orders {
                    w.ue(order);
                    w.ue(a);
                    if order == 3 {
                        w.ue(b);
                    }
                }
                w.ue(0);
            }
        }
        if h.inter() {
            w.ue(h.cabac);
        }
        w.se(h.qp);
        if self.deblocking {
            w.ue(h.deblock.0);
            if h.deblock.0 != 1 {
                w.se(h.deblock.1);
                w.se(h.deblock.2);
            }
        }
        while !w.bits.is_multiple_of(8) {
            w.put(1, 1); // cabac_alignment_one_bit
        }
        w
    }

    /// A sample with the headers of its slices replaced.
    pub fn copy(&self, sample: &[u8], headers: &[Header]) -> Vec<u8> {
        let mut headers = headers.iter();
        let units: Vec<Vec<u8>> = nals(sample)
            .map(|nal| {
                if !matches!(nal[0] & 31, 1 | 5) {
                    return nal.to_vec();
                }
                let rbsp = unescape(&nal[1..]);
                let (_, data) = self.header(nal[0], &rbsp).expect("read once already");
                let mut w = self.write(headers.next().expect("one for each slice"), nal[0] >> 5 & 3 != 0);
                w.bytes.extend_from_slice(&rbsp[data..]);
                [&nal[..1], &escape(&w.bytes)].concat()
            })
            .collect();
        sized(&units)
    }
}

/// The NAL units of a sample with 4-byte lengths.
pub(super) fn nals(mut sample: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (n, rest) = sample.split_first_chunk::<4>()?;
        let (nal, rest) = rest.split_at_checked(u32::from_be_bytes(*n) as usize)?;
        sample = rest;
        Some(nal)
    })
    .filter(|n| !n.is_empty())
}

pub(super) fn sized(units: &[Vec<u8>]) -> Vec<u8> {
    units.iter().flat_map(|u| (u.len() as u32).to_be_bytes().into_iter().chain(u.iter().copied())).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn stream(order_bits: Option<usize>) -> Stream {
        let coding = Coding { number_bits: 4, order_bits, refs: 4, blocks: (4, 3) };
        Stream {
            sps: vec![],
            pps: vec![],
            coding,
            pps_id: 0,
            bottom: false,
            state_refs: false,
            deblocking: true,
            qp: 0,
            large: false,
        }
    }

    pub fn nal(s: &Stream, h: &Header, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut w = s.write(h, kind >> 5 != 0);
        w.bytes.extend_from_slice(data);
        [&[kind], &escape(&w.bytes)[..]].concat()
    }

    #[test]
    fn a_long_term_picture_is_announced() {
        let s = stream(None);
        let mark = |orders| Header { kind: 5, number: 5, marks: Marks::Orders(orders), ..Header::default() };
        let sample = |orders| sized(&[nal(&s, &mark(orders), 0x61, &[9, 0, 0, 3, 0x80])]);
        // What NVIDIA's encoder writes, and what the standard wants (H.264 7.4.3.3).
        let stated = s.stated(&sample(vec![(1, 2, 0), (6, 0, 0)])).expect("something to add");
        assert_eq!(stated, sample(vec![(1, 2, 0), (4, 4, 0), (6, 0, 0)]));
        for right in [vec![(1, 2, 0)], vec![(4, 2, 0), (6, 1, 0)]] {
            assert_eq!(s.stated(&sample(right)), None);
        }
        assert_eq!(s.stated(&sized(&[nal(&s, &Header { kind: 5, ..Header::default() }, 0x61, &[1, 0x80])])), None);
    }
}
