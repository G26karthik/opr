//! AV1 temporal units to MP4 samples, and the `av1C` box (AV1 Codec ISO Media File Format Binding).

use crate::{Error, Result};

const SEQUENCE_HEADER: u8 = 1;
const TEMPORAL_DELIMITER: u8 = 2;
const PADDING: u8 = 15;

fn bad(why: &'static str) -> Error {
    Error::platform("mp4", why)
}

/// Value and length of the LEB128 number at the start of `b`.
fn leb128(b: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0u64;
    for (i, &byte) in b.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, i + 1));
        }
    }
    None
}

/// Splits a temporal unit of low-overhead OBUs into its sequence header (the whole OBU; empty if there is
/// none) and the sample. The sample is the unit without temporal delimiters and padding, which the MP4
/// mapping leaves out.
pub fn convert(unit: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let (mut header, mut sample) = (Vec::new(), Vec::with_capacity(unit.len()));
    let mut rest = unit;
    while let Some(&first) = rest.first() {
        // Without a size field an OBU reaches to the end of the data, which no encoder here produces.
        if first & 0x80 != 0 || first & 2 == 0 {
            return Err(bad("the AV1 data is not in low-overhead format"));
        }
        let start = 1 + usize::from(first >> 2 & 1);
        let (size, n) = leb128(rest.get(start..).unwrap_or_default()).ok_or(bad("the AV1 data is damaged"))?;
        let end =
            (start + n).checked_add(size).filter(|&end| end <= rest.len()).ok_or(bad("the AV1 data is damaged"))?;
        let obu = &rest[..end];
        rest = &rest[end..];
        match first >> 3 & 15 {
            TEMPORAL_DELIMITER | PADDING => {}
            kind => {
                if kind == SEQUENCE_HEADER {
                    header = obu.to_vec();
                }
                sample.extend_from_slice(obu);
            }
        }
    }
    if sample.is_empty() {
        return Err(bad("temporal unit without picture data"));
    }
    Ok((header, sample))
}

/// Reads the first bits of a sequence header OBU payload.
struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn get(&mut self, n: usize) -> Option<u64> {
        let mut v = 0;
        for _ in 0..n {
            let byte = *self.0.get(self.1 / 8)?;
            v = v << 1 | u64::from(byte >> (7 - self.1 % 8) & 1);
            self.1 += 1;
        }
        Some(v)
    }
}

/// The body of an `av1C` box for a sequence header OBU. The encoders here produce 8 bit 4:2:0 (profile 0)
/// from NV12, so the colour configuration is not read, only checked through the profile.
/// shortcut: the box states 8 bit 4:2:0 without reading it, so upgrade it when an encoder offers 10 bit.
pub fn av1c(header: &[u8]) -> Result<Vec<u8>> {
    let unreadable = || bad("the first key frame carries no readable AV1 sequence header");
    let first = *header.first().ok_or_else(unreadable)?;
    let start = 1 + usize::from(first >> 2 & 1);
    let (_, n) = leb128(header.get(start..).ok_or_else(unreadable)?).ok_or_else(unreadable)?;
    let mut r = Bits(header.get(start + n..).ok_or_else(unreadable)?, 0);
    let mut level_and_tier = || -> Option<(u64, u64)> {
        let profile = r.get(3)?;
        let (_still, reduced) = (r.get(1)?, r.get(1)?);
        if profile != 0 {
            return None;
        }
        if reduced == 1 {
            return Some((r.get(5)?, 0));
        }
        if r.get(1)? == 1 {
            // timing_info: tick and scale, then the number of ticks per picture when it is constant.
            r.get(64)?;
            if r.get(1)? == 1 {
                let zeros = (0..32).take_while(|_| r.get(1) == Some(0)).count();
                r.get(zeros)?;
            }
            if r.get(1)? == 1 {
                // decoder_model_info
                r.get(5 + 32 + 5 + 5)?;
            }
        }
        r.get(1)?; // initial_display_delay_present_flag
        r.get(5)?; // operating_points_cnt_minus_1; the first operating point is the one that counts
        r.get(12)?;
        let level = r.get(5)?;
        Some((level, if level > 7 { r.get(1)? } else { 0 }))
    };
    let (level, tier) = level_and_tier().ok_or_else(unreadable)?;
    // Marker and version, profile 0 and level, tier and 4:2:0 8 bit, no initial presentation delay.
    let mut o = vec![0x81, level as u8, (tier as u8) << 7 | 0b1100, 0];
    o.extend_from_slice(header);
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sequence header OBU the AMD encoder puts in front of every key frame (non-minimal LEB128 size).
    const HEADER: [u8; 27] = [
        0x0a, 0x98, 0x00, 0x04, 0, 0, 0, 0x04, 0, 0, 0, 0x7b, 0, 0, 0x09, 0x55, 0x77, 0xf8, 0x73, 0xd0, 0x02, 0x7d,
        0x10, 0x10, 0x1f, 0xf0, 0x40,
    ];

    #[test]
    fn drops_delimiters_and_padding_but_keeps_the_header_in_the_sample() {
        let frame = [0x32, 3, 7, 8, 9];
        let unit = [&[0x12, 0][..], &HEADER, &[0x7a, 1, 0], &frame].concat();
        let (header, sample) = convert(&unit).unwrap();
        assert_eq!(header, HEADER);
        assert_eq!(sample, [&HEADER[..], &frame].concat());
        let (none, delta) = convert(&[0x12, 0, 0x32, 1, 5]).unwrap();
        assert!(none.is_empty());
        assert_eq!(delta, [0x32, 1, 5]);
    }

    #[test]
    fn refuses_data_that_is_not_low_overhead_obus() {
        assert!(convert(&[0x30, 1, 5]).is_err(), "no size field");
        assert!(convert(&[0x32, 9, 5]).is_err(), "truncated");
        assert!(convert(&[0xb2, 1, 5]).is_err(), "forbidden bit");
        assert!(convert(&[0x12, 0]).is_err(), "no picture");
    }

    #[test]
    fn av1c_wraps_the_header() {
        let c = av1c(&HEADER).unwrap();
        assert_eq!(c[0], 0x81);
        assert_eq!(&c[2..4], &[0x0c, 0], "8 bit 4:2:0");
        assert_eq!(&c[4..], &HEADER);
        assert!(av1c(&[]).is_err());
        assert!(av1c(&HEADER[..5]).is_err());
    }
}
