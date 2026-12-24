//! Reads the pictures and the sound of a finished recording back, through Media Foundation's source
//! reader and the decoders that ship with Windows.

use super::{super::MediaFoundation, device::fail};
use crate::{Error, Result, audio, frame::Nv12};
use std::path::Path;
use windows::{
    Win32::Media::MediaFoundation::*,
    core::{HSTRING, Interface},
};

struct Reader {
    reader: IMFSourceReader,
    stream: u32,
    _startup: MediaFoundation,
}

/// The decoder's threads. Each keeps pictures of its own: with its default, one per CPU thread (16 here), it held
/// 200 MB at 1080p, with 4 about 90 MB, and still decoded faster than a smaller copy encodes.
const DECODER_THREADS: u32 = 4;

impl Reader {
    /// Decodes stream `stream` of `path` into `wanted`.
    fn open(path: &Path, stream: i32, wanted: impl FnOnce(&IMFMediaType) -> windows::core::Result<()>) -> Result<Self> {
        let err = fail("Reading the recording");
        let startup = MediaFoundation::start(MFSTARTUP_LITE).map_err(&err)?;
        let stream = stream as u32;
        let reader = unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).map_err(&err)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(&err)?;
            reader.SetStreamSelection(stream, true).map_err(&err)?;
            let t = MFCreateMediaType().map_err(&err)?;
            wanted(&t).map_err(&err)?;
            reader.SetCurrentMediaType(stream, None, &t).map_err(&err)?;
            reader
        };
        Ok(Self { reader, stream, _startup: startup })
    }

    /// The next decoded sample; None at the end.
    fn next(&mut self) -> Result<Option<IMFSample>> {
        let err = fail("Reading the recording");
        loop {
            let (mut flags, mut sample) = (0, None);
            unsafe { self.reader.ReadSample(self.stream, 0, None, Some(&mut flags), None, Some(&mut sample)) }
                .map_err(&err)?;
            if sample.is_some() {
                return Ok(sample);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

/// The pictures of a recording, one per frame of the file, in order.
pub struct Frames(Reader);

impl Frames {
    pub fn open(path: &Path) -> Result<Self> {
        let reader = Reader::open(path, MF_SOURCE_READER_FIRST_VIDEO_STREAM.0, |t| unsafe {
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
        })?;
        // Best effort: a decoder that does not know the setting only takes more memory.
        if let Ok(all) = reader.reader.cast::<IMFSourceReaderEx>() {
            let (mut category, mut decoder) = (Default::default(), None);
            unsafe {
                if all.GetTransformForStream(reader.stream, 0, Some(&mut category), &mut decoder).is_ok()
                    && let Some(Ok(settings)) = decoder.map(|d| d.GetAttributes())
                {
                    let _ = settings.SetUINT32(&CODECAPI_AVDecNumWorkerThreads, DECODER_THREADS);
                }
            }
        }
        Ok(Self(reader))
    }

    /// Copies the next picture into `into`, which has the size of the video track (the decoder pads to
    /// whole macroblocks). False at the end.
    pub fn next(&mut self, into: &mut Nv12) -> Result<bool> {
        let err = fail("Reading the recording");
        let Some(sample) = self.0.next()? else { return Ok(false) };
        unsafe {
            let coded = self.0.reader.GetCurrentMediaType(self.0.stream).map_err(&err)?;
            let coded = coded.GetUINT64(&MF_MT_FRAME_SIZE).map_err(&err)?;
            let (cw, ch) = ((coded >> 32) as usize, coded as u32 as usize);
            let (w, h) = (into.w as usize, into.h as usize);
            if cw < w || ch < h {
                return Err(Error::platform("Reading the recording", "its picture changes size"));
            }
            let buffer: IMF2DBuffer = sample.GetBufferByIndex(0).and_then(|b| b.cast()).map_err(&err)?;
            let (mut data, mut pitch) = (std::ptr::null_mut(), 0);
            buffer.Lock2D(&mut data, &mut pitch).map_err(&err)?;
            let pitch = usize::try_from(pitch).ok().filter(|&p| p >= w);
            if let Some(pitch) = pitch {
                let (luma, chroma) = into.planes_mut();
                // SAFETY: a locked NV12 buffer holds `ch` rows of luma, then `ch / 2` of chroma, `pitch` apart.
                let copy = |to: &mut [u8], first: usize| {
                    for (y, row) in to.chunks_exact_mut(w).enumerate() {
                        row.copy_from_slice(std::slice::from_raw_parts(data.add((first + y) * pitch), w));
                    }
                };
                copy(luma, 0);
                copy(chroma, ch);
            }
            buffer.Unlock2D().map_err(&err)?;
            pitch.ok_or_else(|| Error::platform("Reading the recording", "the decoder's picture is upside down"))?;
        }
        Ok(true)
    }
}

/// The first (mixed) sound track as 48 kHz stereo.
pub struct Sound(Reader);

impl Sound {
    pub fn open(path: &Path) -> Result<Self> {
        Reader::open(path, MF_SOURCE_READER_FIRST_AUDIO_STREAM.0, |t| unsafe {
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, audio::RATE)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, audio::CHANNELS as u32)
        })
        .map(Self)
    }

    /// Appends the next block of interleaved samples to `out`. False at the end.
    pub fn next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        let err = fail("Reading the recording");
        let Some(sample) = self.0.next()? else { return Ok(false) };
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().map_err(&err)?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len)).map_err(&err)?;
            let bytes = std::slice::from_raw_parts(data, len as usize);
            out.extend(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)));
            buffer.Unlock().map_err(&err)?;
        }
        Ok(true)
    }
}
