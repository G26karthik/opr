//! Software H.264 through Cisco's OpenH264, loaded at run time (see `h264lib`): the encoder of last resort
//! for machines whose hardware encoder is missing or misbehaves.

use super::h264lib;
use crate::{
    Error, Result,
    frame::Nv12,
    mp4::Each,
    video::{FrameHint, Nv12Encoder, PacketSink, VideoPacket},
};
use ::openh264::{
    Timestamp,
    decoder::{DecodedYUV, Decoder, DecoderConfig, Flush},
    encoder::{Complexity, Encoder, EncoderConfig, FrameRate, FrameType, Profile, RateControlMode, UsageType},
    formats::YUVSource,
};
use openh264_sys2::{ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, SEncParamExt, SM_FIXEDSLCNUM_SLICE};

/// OpenH264 only runs threads on separate slices of one picture. Two slices cost about 1% in size.
const SLICES: u32 = 2;

pub struct OpenH264 {
    encoder: Encoder,
    /// Chroma planes of the picture being encoded; OpenH264 wants them separate.
    u: Vec<u8>,
    v: Vec<u8>,
    qp: u8,
}

impl OpenH264 {
    pub fn new(w: u32, h: u32, fps: u32) -> Result<Self> {
        // Constant QP: the scheduler chooses the quantiser of every frame.
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Off)
            .complexity(Complexity::Low)
            .profile(Profile::High)
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .skip_frames(false)
            // Both are unsupported for screen content and only produce a warning.
            .adaptive_quantization(false)
            .background_detection(false);
        let mut encoder = Encoder::with_api_config(h264lib::load()?, config).map_err(fail)?;
        // The encoder initialises itself with the first picture and refuses parameter changes before
        // that, so a blank picture of the final size goes in first; its packet is dropped.
        let blank = Nv12::new(w, h);
        let grey = vec![128; (w * h / 4) as usize];
        encoder.encode(&Planes { frame: &blank, u: &grey, v: &grey }).map_err(fail)?;
        let mut this = Self { encoder, u: Vec::new(), v: Vec::new(), qp: 26 };
        this.adjust(|p| {
            p.sSpatialLayers[0].iDLayerQp = 26;
            // CABAC: 12 to 28 % smaller at the same quality and processor time, and what an exact cut needs.
            p.iEntropyCodingModeFlag = 1;
            p.iMultipleThreadIdc = SLICES as u16;
            p.sSpatialLayers[0].sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
            p.sSpatialLayers[0].sSliceArgument.uiSliceNum = SLICES;
        })?;
        Ok(this)
    }

    /// Applies `edit` to the running encoder's parameters; changing the QP needs no restart.
    fn adjust(&mut self, edit: impl FnOnce(&mut SEncParamExt)) -> Result<()> {
        let mut params = SEncParamExt::default();
        let option = ENCODER_OPTION_SVC_ENCODE_PARAM_EXT;
        // SAFETY: the option takes a pointer to an SEncParamExt, which it fills when reading and
        // copies when writing; the encoder is initialised by the first picture, see `new`.
        let (got, set) = unsafe {
            let api = self.encoder.raw_api();
            let got = api.get_option(option, (&raw mut params).cast());
            edit(&mut params);
            (got, api.set_option(option, (&raw mut params).cast()))
        };
        if got != 0 || set != 0 {
            return Err(Error::platform("Configuring the H.264 encoder", format!("OpenH264 returned {got}, {set}")));
        }
        Ok(())
    }
}

fn fail(e: ::openh264::Error) -> Error {
    Error::platform("Encoding video", e)
}

/// The encoder of a computer without another one, for tests on a computer that has one.
#[cfg(test)]
pub(crate) fn software_encoder((w, h): (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    Ok(Box::new(OpenH264::new(w, h, fps)?))
}

/// An NV12 picture seen as I420: the luma plane is shared, the chroma planes are split.
struct Planes<'a> {
    frame: &'a Nv12,
    u: &'a [u8],
    v: &'a [u8],
}

impl YUVSource for Planes<'_> {
    fn dimensions(&self) -> (usize, usize) {
        (self.frame.w as usize, self.frame.h as usize)
    }

    fn strides(&self) -> (usize, usize, usize) {
        let w = self.frame.w as usize;
        (w, w / 2, w / 2)
    }

    fn y(&self) -> &[u8] {
        &self.frame.data[..(self.frame.w * self.frame.h) as usize]
    }

    fn u(&self) -> &[u8] {
        self.u
    }

    fn v(&self) -> &[u8] {
        self.v
    }
}

impl Nv12Encoder for OpenH264 {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let luma = (frame.w * frame.h) as usize;
        self.u.clear();
        self.v.clear();
        for pair in frame.data[luma..].as_chunks::<2>().0 {
            self.u.push(pair[0]);
            self.v.push(pair[1]);
        }
        if hint.qp != self.qp {
            self.adjust(|p| p.sSpatialLayers[0].iDLayerQp = hint.qp.into())?;
            self.qp = hint.qp;
        }
        if hint.key {
            self.encoder.force_intra_frame();
        }
        let stamp = Timestamp::from_millis((pts / 1_000_000) as u64);
        let bits = self.encoder.encode_at(&Planes { frame, u: &self.u, v: &self.v }, stamp).map_err(fail)?;
        let key = bits.frame_type() == FrameType::IDR;
        let mut data = Vec::new();
        bits.write_vec(&mut data);
        if data.is_empty() {
            return Ok(());
        }
        sink(VideoPacket { pts, key, data })
    }

    /// Nothing is buffered: there are no B-frames and no lookahead.
    fn finish(&mut self, _sink: PacketSink) -> Result<()> {
        Ok(())
    }

    fn name(&self) -> String {
        "OpenH264".into()
    }
}

/// Decodes Annex B access units, the first a key frame with its parameter sets, to the pictures of one stream, all of
/// `size`, bit for bit what the standard says.
pub(crate) fn pictures(stream: &[Vec<u8>], (w, h): (u32, u32), each: Each) -> Result<()> {
    let err = |e: ::openh264::Error| Error::platform("Decoding video", e);
    // It hands pictures out in order when it is ready, and the rest at the end.
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    let mut decoder = Decoder::with_api_config(h264lib::load()?, config).map_err(err)?;
    let (mut picture, mut count) = (Nv12::new(w, h), 0);
    let mut show = |yuv: &DecodedYUV| {
        if yuv.dimensions() != (w as usize, h as usize) {
            return Err(Error::platform("Decoding video", "a picture has another size"));
        }
        let (luma, chroma) = picture.planes_mut();
        let (w, (ys, us, vs)) = (w as usize, yuv.strides());
        for (to, from) in luma.chunks_exact_mut(w).zip(yuv.y().chunks(ys)) {
            to.copy_from_slice(&from[..w]);
        }
        for (to, (u, v)) in chroma.chunks_exact_mut(w).zip(yuv.u().chunks(us).zip(yuv.v().chunks(vs))) {
            for (to, (u, v)) in to.as_chunks_mut::<2>().0.iter_mut().zip(u.iter().zip(v)) {
                *to = [*u, *v];
            }
        }
        count += 1;
        each(count - 1, &picture)
    };
    for unit in stream {
        if let Some(yuv) = decoder.decode(unit).map_err(err)? {
            show(&yuv)?;
        }
    }
    decoder.flush_remaining().map_err(err)?.iter().try_for_each(show)
}

#[cfg(test)]
mod tests {
    use super::{super::linux::nal_types, *};
    use std::process::Command;

    /// A fixed texture with a noisy square that moves, so that the QP shows in the size and the
    /// encoder sees no scene change.
    fn picture(w: u32, h: u32, step: u32) -> Nv12 {
        let mut frame = Nv12::new(w, h);
        let mut state = 0x9E37_79B9_u32;
        let mut noise = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8 / 2 + 40
        };
        let luma = &mut frame.data[..(w * h) as usize];
        luma.fill_with(|| noise() / 4);
        let x = (step * 24 % (w - 64)) as usize;
        for row in luma.chunks_mut(w as usize).skip(64).take(64) {
            row[x..x + 64].fill_with(&mut noise);
        }
        frame
    }

    /// The slice QPs of an Annex B stream as ffmpeg's trace_headers reports them.
    fn slice_qps(ffmpeg: &str, stream: &[u8]) -> Vec<i32> {
        let path = std::env::temp_dir().join("opr-openh264-qp.h264");
        std::fs::write(&path, stream).unwrap();
        let out = Command::new(ffmpeg)
            .args(["-v", "trace", "-i"])
            .arg(&path)
            .args(["-c", "copy", "-bsf:v", "trace_headers", "-f", "null", "-"])
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        let value = |line: &str| line.rsplit('=').next().and_then(|v| v.trim().parse::<i32>().ok());
        let mut init = None;
        let mut qps = Vec::new();
        for line in log.lines() {
            if line.contains("pic_init_qp_minus26") {
                init = value(line);
            } else if line.contains("slice_qp_delta") {
                qps.push(26 + init.unwrap() + value(line).unwrap());
            }
        }
        qps
    }

    #[test]
    fn keys_carry_parameter_sets_and_every_frame_gets_its_quantiser() {
        let (w, h) = (320, 192);
        let mut encoder = OpenH264::new(w, h, 30).unwrap();
        let hints = [(true, 26), (false, 26), (false, 40), (false, 40), (false, 16), (true, 30), (false, 22)];
        let mut packets = Vec::new();
        for (i, &(key, qp)) in hints.iter().enumerate() {
            let pts = i as i64 * 33_333_333;
            encoder
                .encode(&picture(w, h, i as u32), pts, FrameHint { key, qp, camera: 0 }, &mut |p| {
                    packets.push(p);
                    Ok(())
                })
                .unwrap();
        }
        encoder.finish(&mut |_| unreachable!()).unwrap();

        assert_eq!(packets.len(), hints.len());
        for (i, (p, &(key, _))) in packets.iter().zip(&hints).enumerate() {
            assert_eq!(p.pts, i as i64 * 33_333_333);
            assert_eq!(p.key, key, "frame {i}");
            let nals = nal_types(&p.data);
            assert_eq!(nals.contains(&7) && nals.contains(&8), key, "frame {i}: {nals:?}");
            assert_eq!(nals.contains(&5), key);
        }
        let sizes: Vec<usize> = packets.iter().map(|p| p.data.len()).collect();
        assert!(sizes[4] > 2 * sizes[3], "QP 16 should cost far more than QP 40: {sizes:?}");

        let Some(ffmpeg) = crate::testing::tool("ffmpeg") else {
            return eprintln!("skipped: no ffmpeg to read the slice headers with");
        };
        let stream: Vec<u8> = packets.iter().flat_map(|p| p.data.clone()).collect();
        let want: Vec<i32> = hints.iter().flat_map(|h| [h.1 as i32; SLICES as usize]).collect();
        assert_eq!(slice_qps(&ffmpeg, &stream), want);
    }
}
