//! AAC-LC through the Media Foundation encoder that ships with Windows.

use super::init_com;
use crate::{
    Error, Result,
    audio::{AAC_FRAME, AacEncoder, CHANNELS, RATE},
};
use std::mem::ManuallyDrop;
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
};

const BITRATE: u32 = 160_000;
/// Bytes of the HEAACWAVEINFO header that precede the AudioSpecificConfig in MF_MT_USER_DATA.
const USER_DATA_HEADER: usize = 12;
/// Decoder output samples that precede the first input sample: the leading silent frame, which the
/// test confirms against an ffmpeg decode.
const PRIMING: u32 = AAC_FRAME as u32;

pub fn aac_encoder() -> Result<Box<dyn AacEncoder>> {
    init_com();
    // On Windows N editions the codec is missing until the Media Feature Pack is installed.
    let missing = |e: windows::core::Error| {
        Error::Unsupported(format!("the Windows AAC encoder is missing (install the Media Feature Pack): {e}"))
    };
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(missing)?;
    let startup = Startup;
    let mft: IMFTransform = unsafe { CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER) }.map_err(missing)?;
    let fail = |e| Error::platform("Starting the AAC encoder", e);

    let output = unsafe { MFCreateMediaType() }.map_err(fail)?;
    unsafe {
        set_audio(&output, MFAudioFormat_AAC, BITRATE / 8, 1)?;
        output.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).map_err(fail)?; // raw, no ADTS header
        output.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29).map_err(fail)?;
        mft.SetOutputType(0, &output, 0).map_err(fail)?;
        // The encoder takes 16-bit integers only.
        let input = MFCreateMediaType().map_err(fail)?;
        set_audio(&input, MFAudioFormat_PCM, RATE * CHANNELS as u32 * 2, CHANNELS as u32 * 2)?;
        mft.SetInputType(0, &input, 0).map_err(fail)?;
    }
    let config = unsafe {
        let current = mft.GetOutputCurrentType(0).map_err(fail)?;
        let mut data = vec![0; current.GetBlobSize(&MF_MT_USER_DATA).map_err(fail)? as usize];
        current.GetBlob(&MF_MT_USER_DATA, &mut data, None).map_err(fail)?;
        data.split_off(USER_DATA_HEADER.min(data.len()))
    };
    let info = unsafe { mft.GetOutputStreamInfo(0) }.map_err(fail)?;
    unsafe {
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(fail)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(fail)?;
    }
    let mut aac = Aac { mft, config, out_size: info.cbSize, frames: 0, pending: Vec::new(), _startup: startup };
    // The encoder drops the AAC frame that straddles the start of the stream, which would damage the
    // first block of real audio, so the stream starts with one frame of silence instead.
    let mut pending = Vec::new();
    aac.encode(&[0.0; AAC_FRAME * CHANNELS], &mut pending)?;
    aac.pending = pending;
    Ok(Box::new(aac))
}

fn set_audio(t: &IMFMediaType, subtype: windows::core::GUID, bytes_per_second: u32, align: u32) -> Result<()> {
    let set = || -> windows::core::Result<()> {
        unsafe {
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_second)?;
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)
        }
    };
    set().map_err(|e| Error::platform("Starting the AAC encoder", e))
}

struct Startup;

impl Drop for Startup {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

struct Aac {
    mft: IMFTransform,
    config: Vec<u8>,
    /// Size of the output buffers the encoder wants from us.
    out_size: u32,
    /// Input frames so far; the encoder insists on timestamps.
    frames: i64,
    /// Packets of the leading silence, handed out with the first real block.
    pending: Vec<Vec<u8>>,
    _startup: Startup,
}

impl Aac {
    /// Moves every finished packet to `out`.
    fn collect(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        let fail = |e| Error::platform("Encoding audio", e);
        loop {
            let buffer = unsafe { MFCreateMemoryBuffer(self.out_size) }.map_err(fail)?;
            let sample = unsafe { MFCreateSample() }.map_err(fail)?;
            unsafe { sample.AddBuffer(&buffer) }.map_err(fail)?;
            let mut data = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(Some(sample)), ..Default::default() }];
            let mut status = 0;
            let result = unsafe { self.mft.ProcessOutput(0, &mut data, &mut status) };
            let [MFT_OUTPUT_DATA_BUFFER { pSample, .. }] = data;
            // Taken back in every case: an unused sample would leak.
            let sample = ManuallyDrop::into_inner(pSample);
            match result {
                Ok(()) => {
                    let sample = sample.expect("the encoder returns the sample it was given");
                    out.push(read_sample(&sample).map_err(fail)?);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(fail(e)),
            }
        }
    }
}

fn read_sample(sample: &IMFSample) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let packet = std::slice::from_raw_parts(data, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(packet)
    }
}

impl AacEncoder for Aac {
    fn config(&self) -> (Vec<u8>, u32) {
        (self.config.clone(), PRIMING)
    }

    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        let fail = |e| Error::platform("Encoding audio", e);
        debug_assert_eq!(pcm.len(), AAC_FRAME * CHANNELS);
        let bytes = pcm.len() as u32 * 2;
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(bytes).map_err(fail)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None).map_err(fail)?;
            let ints = std::slice::from_raw_parts_mut(data.cast::<i16>(), pcm.len());
            for (int, &x) in ints.iter_mut().zip(pcm) {
                *int = (x.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            }
            buffer.Unlock().map_err(fail)?;
            buffer.SetCurrentLength(bytes).map_err(fail)?;
            let sample = MFCreateSample().map_err(fail)?;
            sample.AddBuffer(&buffer).map_err(fail)?;
            sample.SetSampleTime(self.frames * 10_000_000 / RATE as i64).map_err(fail)?;
            sample
        };
        unsafe { self.mft.ProcessInput(0, &sample, 0) }.map_err(fail)?;
        self.frames += AAC_FRAME as i64;
        out.append(&mut self.pending);
        self.collect(out)
    }

    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }
            .map_err(|e| Error::platform("Encoding audio", e))?;
        self.collect(out)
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
        let Some(ffmpeg) = ["C:/ffmpeg/bin/ffmpeg.exe", "ffmpeg"]
            .into_iter()
            .find(|f| Command::new(f).arg("-version").output().is_ok())
        else {
            eprintln!("skipped: no ffmpeg to decode with");
            return;
        };
        let mut encoder = aac_encoder().expect("Windows 11 ships the AAC encoder");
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
            Command::new(ffmpeg).args(["-v", "error", "-i"]).arg(&path).args(["-f", "f32le", "-"]).output().unwrap();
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
