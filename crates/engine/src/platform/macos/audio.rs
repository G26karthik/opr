//! Microphones through AVFoundation, and system audio through ScreenCaptureKit, as 48 kHz stereo f32.

use super::{
    Unchecked,
    camera::{find, list},
    capture::{Capture, Media},
    nanos, now,
    sck::{self, Stream},
};
use crate::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE},
    platform::{Device, macos_logic::interleave_stereo},
    timeline::SECOND,
};
use objc2::AllocAnyThread;
use objc2_av_foundation::AVCaptureDevice;
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime};
use objc2_foundation::NSArray;
use objc2_screen_capture_kit::{SCContentFilter, SCStreamConfiguration, SCStreamOutputType};
use std::{
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Mutex, PoisonError},
};

/// Audio that the reader has not collected yet is dropped beyond this many sample frames.
const MAX_BUFFERED: usize = 10 * RATE as usize;

pub fn microphones() -> Result<Vec<Device>> {
    Ok(list(Media::Microphone))
}

/// An empty `id` is the default microphone, which the capture then follows.
pub fn open_microphone(id: &str, _reduce_echo: bool) -> Result<Box<dyn AudioInput>> {
    let device = find(Media::Microphone, id, "microphone")?;
    // SAFETY: plain property read.
    let follows = id.is_empty().then(|| unsafe { device.uniqueID() }.to_string());
    let blocks = Arc::new(Blocks::default());
    let sink = blocks.clone();
    let capture =
        Capture::start(device, Media::Microphone, "microphone", move |sample, start| sink.push_sample(sample, start))?;
    Ok(Box::new(Microphone { blocks, capture: Unchecked(capture), follows, next_check: 0 }))
}

struct Microphone {
    blocks: Arc<Blocks>,
    capture: Unchecked<Capture>,
    /// The default device this capture was opened on, if it has to follow the default.
    follows: Option<String>,
    next_check: i64,
}

impl Microphone {
    /// Plugging in headphones changes the default device without stopping the old one, so the
    /// capture would go on recording the wrong microphone. Reports it as lost instead.
    fn check(&mut self) -> Result<()> {
        let lost = Error::DeviceLost("microphone");
        // SAFETY: plain property reads.
        if !unsafe { self.capture.0.device.isConnected() } {
            return Err(lost);
        }
        let now = now();
        if let Some(opened) = &self.follows
            && now >= self.next_check
        {
            self.next_check = now + SECOND;
            let default = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(Media::Microphone.av()) };
            if default.is_none_or(|d| unsafe { d.uniqueID() }.to_string() != *opened) {
                return Err(lost);
            }
        }
        Ok(())
    }
}

impl AudioInput for Microphone {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        self.check()?;
        for (start, samples) in self.blocks.take()? {
            lend(start, &samples);
        }
        Ok(())
    }
}

/// Everything the default output plays, minus our own sound. Needs the screen recording permission.
pub fn open_system_audio() -> Result<Box<dyn AudioInput>> {
    if !crate::platform::guard::devices() {
        return Err(Error::DeviceLost("audio device"));
    }
    let content = sck::content()?;
    // SAFETY: plain ScreenCaptureKit calls on objects that stay alive through them.
    let (filter, config) = unsafe {
        let display = content.displays().firstObject().ok_or(Error::DeviceLost("audio device"))?;
        let filter =
            SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new());
        let config = SCStreamConfiguration::new();
        config.setCapturesAudio(true);
        config.setExcludesCurrentProcessAudio(true);
        config.setSampleRate(RATE as isize);
        config.setChannelCount(CHANNELS as isize);
        // A stream carries video whether wanted or not, so it is made as cheap as it gets.
        config.setWidth(2);
        config.setHeight(2);
        config.setMinimumFrameInterval(CMTime::new(1, 1));
        config.setShowsCursor(false);
        (filter, config)
    };
    let blocks = Arc::new(Blocks::default());
    let sink = blocks.clone();
    let stream = Stream::start(
        &filter,
        &config,
        &[(SCStreamOutputType::Screen, "opr.system.video"), (SCStreamOutputType::Audio, "opr.system.audio")],
        || Error::DeviceLost("audio device"),
        move |sample, kind| {
            if kind == SCStreamOutputType::Audio {
                // SAFETY: plain read of the sample buffer.
                // ScreenCaptureKit stamps its samples with the host clock.
                sink.push_sample(sample, nanos(unsafe { sample.presentation_time_stamp() }));
            }
        },
    )?;
    Ok(Box::new(SystemAudio { blocks, stream }))
}

struct SystemAudio {
    blocks: Arc<Blocks>,
    stream: Stream,
}

impl AudioInput for SystemAudio {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        if let Some(e) = self.stream.failure() {
            return Err(e);
        }
        for (start, samples) in self.blocks.take()? {
            lend(start, &samples);
        }
        Ok(())
    }
}

/// Blocks from the capture queue, waiting for the reader.
#[derive(Default)]
struct Blocks(Mutex<Queue>);

#[derive(Default)]
struct Queue {
    blocks: Vec<(i64, Vec<f32>)>,
    frames: usize,
    error: Option<String>,
}

impl Blocks {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push_sample(&self, sample: &CMSampleBuffer, start: i64) {
        // SAFETY: the sample buffer is valid for this call.
        let samples = unsafe { stereo(sample) };
        let mut queue = self.lock();
        match samples {
            Ok(samples) => {
                queue.frames += samples.len() / CHANNELS;
                queue.blocks.push((start, samples));
                while queue.frames > MAX_BUFFERED && queue.blocks.len() > 1 {
                    queue.frames -= queue.blocks.remove(0).1.len() / CHANNELS;
                }
            }
            Err(e) => queue.error = Some(e),
        }
    }

    fn take(&self) -> Result<Vec<(i64, Vec<f32>)>> {
        let mut queue = self.lock();
        if let Some(e) = queue.error.take() {
            return Err(Error::platform("Reading audio", e));
        }
        queue.frames = 0;
        Ok(std::mem::take(&mut queue.blocks))
    }
}

/// The audio of a sample buffer as interleaved stereo f32. Only 32-bit float at 48 kHz is accepted,
/// which is what both sources are asked for; resampling would be the caller's business.
unsafe fn stereo(sample: &CMSampleBuffer) -> std::result::Result<Vec<f32>, String> {
    // SAFETY: the caller guarantees the buffer; the audio buffer list is read through a raw pointer
    // that keeps the provenance of the whole allocation, and the block buffer that owns the samples
    // is retained until the end of this function.
    unsafe {
        let format = sample.format_description().ok_or("no format description")?;
        let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref().ok_or("no audio format")?;
        if asbd.mSampleRate != RATE as f64
            || asbd.mBitsPerChannel != 32
            || asbd.mFormatFlags & kAudioFormatFlagIsFloat == 0
        {
            return Err(format!("unexpected audio format: {} Hz, {} bits", asbd.mSampleRate, asbd.mBitsPerChannel));
        }
        // Room for 15 buffers; the list is 8 bytes of header and 16 per buffer, and 8-aligned.
        let mut storage = [0_u64; 32];
        let list = storage.as_mut_ptr().cast::<AudioBufferList>();
        let (mut size, mut block) = (0, ptr::null_mut());
        // Core Media refuses any size but the exact one, so it is asked for that first.
        let status = sample.audio_buffer_list_with_retained_block_buffer(
            &mut size,
            ptr::null_mut(),
            0,
            None,
            None,
            0,
            ptr::null_mut(),
        );
        if status != 0 || size > size_of_val(&storage) {
            return Err(format!("audio buffer list of {size} bytes: error {status}"));
        }
        // Flag 1: the buffers are 16-byte aligned, so reading them as f32 is sound.
        let status =
            sample.audio_buffer_list_with_retained_block_buffer(ptr::null_mut(), list, size, None, None, 1, &mut block);
        let _block = NonNull::new(block).map(|b| CFRetained::from_raw(b));
        if status != 0 {
            return Err(format!("audio buffer list: error {status}"));
        }
        let first = ptr::addr_of!((*list).mBuffers).cast::<AudioBuffer>();
        let buffers: Vec<(usize, &[f32])> = (0..(*list).mNumberBuffers as usize)
            .map(|i| &*first.add(i))
            .filter(|b| !b.mData.is_null())
            .map(|b| {
                (b.mNumberChannels as usize, slice::from_raw_parts(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4))
            })
            .collect();
        let mut out = Vec::new();
        interleave_stereo(&buffers, &mut out);
        Ok(out)
    }
}
