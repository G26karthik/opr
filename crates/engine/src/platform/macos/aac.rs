//! AAC-LC through the AudioConverter that ships with macOS.

use crate::{
    Error, Result,
    audio::{AAC_FRAME, AacEncoder, CHANNELS, RATE},
};
use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterGetProperty, AudioConverterNew,
    AudioConverterPrimeInfo, AudioConverterRef, AudioConverterSetProperty, kAudioConverterEncodeBitRate,
    kAudioConverterPrimeInfo,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription, MPEG4ObjectID,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

const BITRATE: u32 = 160_000;
/// The AudioSpecificConfig of AAC-LC at 48 kHz in stereo, the one thing the converter is asked for.
const CONFIG: [u8; 2] = [0x11, 0x90];
/// Larger than any packet at this bitrate.
const PACKET_BYTES: usize = 4096;
/// What the input callback reports when the PCM is used up. Reporting success with no data would
/// tell the converter that the stream ends, and it would flush its tail early.
const OUT_OF_DATA: i32 = 0x6e6f_6d72;

pub fn aac_encoder() -> Result<Box<dyn AacEncoder>> {
    let fail = |what: &str, status: i32| Error::platform("Starting the AAC encoder", format!("{what}: error {status}"));
    let bytes = CHANNELS as u32 * 4;
    let pcm = AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: bytes,
        mFramesPerPacket: 1,
        mBytesPerFrame: bytes,
        mChannelsPerFrame: CHANNELS as u32,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let aac = AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: MPEG4ObjectID::AAC_LC.0 as u32,
        mBytesPerPacket: 0,
        mFramesPerPacket: AAC_FRAME as u32,
        mBytesPerFrame: 0,
        mChannelsPerFrame: CHANNELS as u32,
        mBitsPerChannel: 0,
        mReserved: 0,
    };
    let mut converter: AudioConverterRef = ptr::null_mut();
    // SAFETY: the descriptions and the out pointer are valid for the calls; the property values are
    // read or written with the sizes of their types.
    unsafe {
        let status = AudioConverterNew(NonNull::from(&pcm), NonNull::from(&aac), NonNull::from(&mut converter));
        if status != 0 {
            return Err(fail("create", status));
        }
    }
    // From here on the converter is released by Drop, also on the error paths.
    let mut encoder = Encoder { converter, priming: 0, packet: vec![0; PACKET_BYTES] };
    // SAFETY: as above.
    unsafe {
        let rate = BITRATE;
        let status = AudioConverterSetProperty(
            converter,
            kAudioConverterEncodeBitRate,
            4,
            NonNull::from(&rate).cast::<c_void>(),
        );
        if status != 0 {
            return Err(fail("bit rate", status));
        }
        let mut info = AudioConverterPrimeInfo { leadingFrames: 0, trailingFrames: 0 };
        let mut size = size_of::<AudioConverterPrimeInfo>() as u32;
        let status = AudioConverterGetProperty(
            converter,
            kAudioConverterPrimeInfo,
            NonNull::from(&mut size),
            NonNull::from(&mut info).cast::<c_void>(),
        );
        if status != 0 {
            return Err(fail("priming", status));
        }
        encoder.priming = info.leadingFrames;
    }
    Ok(Box::new(encoder))
}

struct Encoder {
    converter: AudioConverterRef,
    /// Decoder output samples that precede the first input sample.
    priming: u32,
    packet: Vec<u8>,
}

/// What the input callback hands to the converter.
struct Feed<'a> {
    pcm: Option<&'a [f32]>,
    /// The stream ends: report no data as success.
    last: bool,
}

unsafe extern "C-unwind" fn feed(
    _converter: AudioConverterRef,
    frames: NonNull<u32>,
    data: NonNull<AudioBufferList>,
    _descriptions: *mut *mut AudioStreamPacketDescription,
    user: *mut c_void,
) -> i32 {
    // SAFETY: `user` is the Feed that outlives the FillComplexBuffer call this runs inside, and
    // the converter hands over valid pointers.
    unsafe {
        let feed = &mut *user.cast::<Feed>();
        match feed.pcm.take() {
            Some(pcm) => {
                *frames.as_ptr() = (pcm.len() / CHANNELS) as u32;
                let buffer = &mut (*data.as_ptr()).mBuffers[0];
                buffer.mNumberChannels = CHANNELS as u32;
                buffer.mDataByteSize = (pcm.len() * 4) as u32;
                buffer.mData = pcm.as_ptr().cast_mut().cast();
                0
            }
            None => {
                *frames.as_ptr() = 0;
                if feed.last { 0 } else { OUT_OF_DATA }
            }
        }
    }
}

impl Encoder {
    /// Feeds `pcm` (or ends the stream when it is None) and moves every finished packet to `out`.
    fn run(&mut self, pcm: Option<&[f32]>, out: &mut Vec<Vec<u8>>) -> Result<()> {
        let mut feed_state = Feed { pcm, last: pcm.is_none() };
        loop {
            let mut packets = 1_u32;
            let mut buffer = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: CHANNELS as u32,
                    mDataByteSize: self.packet.len() as u32,
                    mData: self.packet.as_mut_ptr().cast(),
                }],
            };
            let mut description =
                AudioStreamPacketDescription { mStartOffset: 0, mVariableFramesInPacket: 0, mDataByteSize: 0 };
            // SAFETY: the converter, the callback state, the buffer and the description are valid for the
            // call, and the output buffer holds `packet.len()` bytes.
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    self.converter,
                    Some(feed),
                    ptr::from_mut(&mut feed_state).cast(),
                    NonNull::from(&mut packets),
                    NonNull::from(&mut buffer),
                    &mut description,
                )
            };
            if packets > 0 {
                let (start, len) = (description.mStartOffset as usize, description.mDataByteSize as usize);
                out.push(
                    self.packet
                        .get(start..start + len)
                        .ok_or_else(|| Error::platform("Encoding audio", "bad packet"))?
                        .to_vec(),
                );
            }
            match status {
                0 if packets > 0 => {}
                0 | OUT_OF_DATA => return Ok(()),
                _ => return Err(Error::platform("Encoding audio", format!("AudioConverter error {status}"))),
            }
        }
    }
}

impl AacEncoder for Encoder {
    fn config(&self) -> (Vec<u8>, u32) {
        (CONFIG.to_vec(), self.priming)
    }

    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        debug_assert_eq!(pcm.len(), AAC_FRAME * CHANNELS);
        self.run(Some(pcm), out)
    }

    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        self.run(None, out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: the converter was created by AudioConverterNew and is released once.
        unsafe { AudioConverterDispose(self.converter) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, process::Command};

    const CHIRP: usize = 4096;
    const BLOCKS: usize = 48;
    /// The first and the last stretch of the stream are where encoders lose samples.
    const AT: [usize; 2] = [0, BLOCKS * AAC_FRAME - CHIRP];

    fn chirp() -> Vec<f32> {
        (0..CHIRP)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                0.5 * (std::f32::consts::TAU * (500.0 * t + 0.5 * 40_000.0 * t * t)).sin()
            })
            .collect()
    }

    /// Wraps raw AAC-LC 48 kHz stereo packets in ADTS so that ffmpeg can decode them.
    fn adts(packets: &[Vec<u8>]) -> Vec<u8> {
        let mut file = Vec::new();
        for p in packets {
            let n = p.len() + 7;
            file.extend([0xFF, 0xF1, 0x4C, 0x80 | (n >> 11) as u8, (n >> 3) as u8, (n << 5) as u8 | 0x1F, 0xFC]);
            file.extend(p);
        }
        file
    }

    /// Encodes a chirp at the start and one at the end, decodes with ffmpeg, and checks that both
    /// come back intact, exactly `priming` samples late.
    #[test]
    fn priming_is_the_delay_ffmpeg_decodes() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return eprintln!("skipped: no ffmpeg to decode with");
        }
        let mut encoder = aac_encoder().expect("macOS ships the AAC encoder");
        let (config, priming) = encoder.config();
        assert_eq!(config, [0x11, 0x90], "AAC-LC, 48 kHz, stereo");

        let reference = chirp();
        let mut signal = vec![0.0; BLOCKS * AAC_FRAME * CHANNELS];
        for at in AT {
            for (i, &x) in reference.iter().enumerate() {
                signal[(at + i) * CHANNELS] = x;
            }
        }
        let mut packets = Vec::new();
        for block in signal.chunks(AAC_FRAME * CHANNELS) {
            encoder.encode(block, &mut packets).unwrap();
        }
        encoder.finish(&mut packets).unwrap();
        assert!(packets.len() > BLOCKS && packets.iter().all(|p| p.len() > 1 && p.len() < 1500), "{}", packets.len());

        let path = std::env::temp_dir().join("opr-aac-priming.aac");
        std::fs::File::create(&path).unwrap().write_all(&adts(&packets)).unwrap();
        let decoded =
            Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&path).args(["-f", "f32le", "-"]).output().unwrap();
        std::fs::remove_file(&path).unwrap();
        let left: Vec<f32> =
            decoded.stdout.as_chunks::<8>().0.iter().map(|f| f32::from_le_bytes([f[0], f[1], f[2], f[3]])).collect();

        let energy: f32 = reference.iter().map(|x| x * x).sum();
        for at in AT {
            let score = |lag: usize| -> f32 { reference.iter().zip(&left[lag..]).map(|(a, b)| a * b).sum() };
            let lag = (at.saturating_sub(100)..at + 3000).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
            assert_eq!(lag - at, priming as usize, "chirp at {at}");
            assert!(score(lag) > 0.99 * energy, "chirp at {at} is damaged: {} of {energy}", score(lag));
        }
    }
}
