//! H.264 Annex B access units to MP4 samples.

use crate::{Error, Result};

/// The distinct SPS and PPS NAL units of an access unit, in order of appearance.
#[derive(Default, PartialEq)]
pub struct Params {
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

impl Params {
    pub fn is_empty(&self) -> bool {
        self.sps.is_empty() && self.pps.is_empty()
    }
}

/// Splits an access unit into its parameter sets and the length-prefixed rest, which is appended to `sample`.
/// The sample entry carries the parameter sets, and access unit delimiters carry nothing a player needs.
pub fn convert(annexb: &[u8], sample: &mut Vec<u8>) -> Result<Params> {
    let mut params = Params::default();
    let mark = sample.len();
    sample.reserve(annexb.len());
    for nal in nals(annexb) {
        let patched;
        let nal = if nal[0] & 0x1f == 7 {
            patched = super::sps::bt709(nal);
            &patched[..]
        } else {
            nal
        };
        let list = match nal[0] & 0x1f {
            9 => continue,
            7 => &mut params.sps,
            8 => &mut params.pps,
            _ => {
                sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                sample.extend_from_slice(nal);
                continue;
            }
        };
        if !list.iter().any(|known| known == nal) {
            list.push(nal.to_vec());
        }
    }
    if sample.len() == mark {
        return Err(Error::platform("mp4", "access unit without picture data"));
    }
    Ok(params)
}

/// The NAL units between start codes, without trailing zero bytes (which belong to the next start code).
fn nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        // A byte above 1 at i+2 rules out a start code beginning at i, i+1 and i+2.
        if data[i + 2] > 1 {
            i += 3;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &start) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(data.len(), |next| next - 3);
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            out.push(&data[start..end]);
        }
    }
    out
}

/// The body of an `avcC` box.
pub fn avcc(p: &Params) -> Result<Vec<u8>> {
    let (Some(sps), false) = (p.sps.first().filter(|s| s.len() >= 4), p.pps.is_empty()) else {
        return Err(Error::platform("mp4", "the first key frame carries no SPS and PPS"));
    };
    if p.sps.len() > 31 || p.pps.len() > 255 || p.sps.iter().chain(&p.pps).any(|n| n.len() > usize::from(u16::MAX)) {
        return Err(Error::platform("mp4", "unreasonable parameter sets"));
    }
    let mut o = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe0 | p.sps.len() as u8];
    for n in &p.sps {
        o.extend_from_slice(&(n.len() as u16).to_be_bytes());
        o.extend_from_slice(n);
    }
    o.push(p.pps.len() as u8);
    for n in &p.pps {
        o.extend_from_slice(&(n.len() as u16).to_be_bytes());
        o.extend_from_slice(n);
    }
    // High profiles state the chroma format and bit depth; this engine only produces 4:2:0, 8 bit.
    if matches!(sps[1], 100 | 110 | 122 | 144) {
        o.extend_from_slice(&[0xfc | 1, 0xf8, 0xf8, 0]);
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_annex_b_to_length_prefixed_samples() {
        let sps = [0x67, 100, 0, 31, 0xac];
        let pps = [0x68, 0xee, 0x3c];
        let idr = [0x65, 0x88, 0x84];
        let mut au = vec![0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1];
        au.extend(sps);
        au.extend([0, 0, 1]);
        au.extend(pps);
        au.extend([0, 0, 0, 1]);
        au.extend(idr);
        au.extend([0, 0, 0]); // trailing_zero_8bits
        let mut sample = vec![7];
        let params = convert(&au, &mut sample).unwrap();
        assert_eq!((params.sps, params.pps), (vec![sps.to_vec()], vec![pps.to_vec()]));
        assert_eq!(sample, [7, 0, 0, 0, 3, 0x65, 0x88, 0x84]);
    }

    #[test]
    fn avcc_has_the_extension_for_high_profile_only() {
        let mut p = Params { sps: vec![vec![0x67, 100, 0, 31]], pps: vec![vec![0x68, 1]] };
        let high = avcc(&p).unwrap();
        assert_eq!(&high[..6], [1, 100, 0, 31, 0xff, 0xe1]);
        assert_eq!(high.len(), 6 + 2 + 4 + 1 + 2 + 2 + 4);
        p.sps[0][1] = 66;
        assert_eq!(avcc(&p).unwrap().len(), high.len() - 4);
        assert!(avcc(&Params::default()).is_err());
    }
}
