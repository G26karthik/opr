//! AAC-LC through the Media Foundation encoder that ships with Windows.

use super::init_com;
use crate::{
    Error, Result,
    audio::{AAC_FRAME, AacEncoder, CHANNELS, RATE, bitrate},
    platform::Quality,
};
use std::mem::ManuallyDrop;
use windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
};

/// Bytes of the HEAACWAVEINFO header that precede the AudioSpecificConfig in MF_MT_USER_DATA.
const USER_DATA_HEADER: usize = 12;
/// Decoder output samples that precede the first input sample: the leading silent frame, which the
/// test confirms against an ffmpeg decode.
const PRIMING: u32 = AAC_FRAME as u32;

pub fn aac_encoder(quality: Quality) -> Result<Box<dyn AacEncoder>> {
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
        set_audio(&output, MFAudioFormat_AAC, bitrate(quality) / 8, 1)?;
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

    #[test]
    fn sound_survives_the_encoder() {
        crate::audio::tests::check_encoder(aac_encoder(Quality::Automatic).expect("Windows 11 ships the AAC encoder"));
    }
}
