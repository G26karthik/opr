//! Reads H.264 back through VideoToolbox, to show a finished recording and to cut it.

use super::encoder::copy_plane;
use crate::{
    Error, Result,
    frame::Nv12,
    mp4::{Each, avc},
};
use block2::RcBlock;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionCreateFromH264ParameterSets,
    kCMBlockBufferAssureMemoryNowFlag,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession};
use std::{
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Mutex, PoisonError},
};

fn failed(why: impl std::fmt::Display) -> Error {
    Error::platform("Decoding video", why)
}

/// What a call with an out pointer made: a retained object, unless `status` is an error.
fn made<T>(status: i32, raw: *mut T) -> Result<NonNull<T>> {
    NonNull::new(raw).filter(|_| status == 0).ok_or_else(|| failed(format!("error {status}")))
}

/// Decodes Annex B access units, the first a key frame with its parameter sets, to the pictures of one stream, all of
/// `size`, bit for bit what the standard says.
pub(crate) fn pictures(stream: &[Vec<u8>], size: (u32, u32), each: Each) -> Result<()> {
    let sets = avc::convert(stream.first().map_or(&[], |unit| unit), &mut Vec::new())?;
    let (Some(sps), Some(pps)) = (sets.sps.first(), sets.pps.first()) else { return Err(failed("no parameter sets")) };
    let (mut format, mut session) = (ptr::null(), ptr::null_mut());
    let pixels = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
    // SAFETY: the parameter sets, their pointers and lengths outlive the first call; both calls return a retained
    // object on success; no callback is registered, because every frame brings its own handler.
    let (format, session) = unsafe {
        let mut starts = [NonNull::from(&sps[0]), NonNull::from(&pps[0])];
        let mut lengths = [sps.len(), pps.len()];
        let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
            None,
            2,
            NonNull::from(&mut starts[0]),
            NonNull::from(&mut lengths[0]),
            4,
            NonNull::from(&mut format),
        );
        let format: CFRetained<CMFormatDescription> = CFRetained::from_raw(made(status, format.cast_mut())?);
        let wanted = CFDictionary::from_slices(&[kCVPixelBufferPixelFormatTypeKey], &[&*pixels]);
        let out = NonNull::from(&mut session);
        let status = VTDecompressionSession::create(None, &format, None, Some(wanted.as_opaque()), ptr::null(), out);
        (format, CFRetained::from_raw(made(status, session)?))
    };

    let shown = Arc::new(Mutex::new(None));
    let handler = {
        let shown = shown.clone();
        RcBlock::new(move |status: i32, _: VTDecodeInfoFlags, image: *mut CVImageBuffer, _: CMTime, _: CMTime| {
            // SAFETY: null or valid for the call.
            let image = unsafe { image.as_ref() }.filter(|_| status == 0).ok_or_else(|| failed(status));
            *shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(image.and_then(|image| read(image, size)));
        })
    };
    for (i, unit) in stream.iter().enumerate() {
        let mut sample = Vec::new();
        avc::convert(unit, &mut sample)?;
        let sample = sample_buffer(&sample, &format)?;
        // SAFETY: everything passed is valid for the call. Without the flag for asynchronous work the picture has been
        // handed to the handler when it returns.
        let status = unsafe {
            session.decode_frame_with_output_handler(
                &sample,
                VTDecodeFrameFlags::empty(),
                ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            )
        };
        let picture = shown.lock().unwrap_or_else(PoisonError::into_inner).take();
        each(i, &picture.ok_or_else(|| failed(format!("no picture came out, error {status}")))??)?;
    }
    Ok(())
}

fn sample_buffer(sample: &[u8], format: &CMFormatDescription) -> Result<CFRetained<CMSampleBuffer>> {
    let bytes = NonNull::from(sample.first().ok_or_else(|| failed("an empty frame"))?);
    let (len, mut block, mut buffer) = (sample.len(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: the block allocates `len` bytes, which are copied from `sample`; both objects are returned retained.
    unsafe {
        let status = CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            len,
            None,
            ptr::null(),
            0,
            len,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        let block = CFRetained::from_raw(made(status, block)?);
        let status = CMBlockBuffer::replace_data_bytes(bytes.cast(), &block, 0, len);
        if status != 0 {
            return Err(failed(status));
        }
        let out = NonNull::from(&mut buffer);
        let status = CMSampleBuffer::create_ready(None, Some(&block), Some(format), 1, 0, ptr::null(), 1, &len, out);
        Ok(CFRetained::from_raw(made(status, buffer)?))
    }
}

fn read(image: &CVImageBuffer, size: (u32, u32)) -> Result<Nv12> {
    let mut picture = Nv12::new(size.0, size.1);
    let (w, h) = (size.0 as usize, size.1 as usize);
    if (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image)) != (w, h) {
        return Err(failed("a picture has another size"));
    }
    let (luma, chroma) = picture.planes_mut();
    // SAFETY: the buffer is locked while its planes are read; each plane holds its rows of `stride` bytes, the last one
    // at least `w` long, and the slices are not used after the unlock.
    unsafe {
        if CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return Err(failed("pixel buffer lock"));
        }
        let whole = [(luma, h), (chroma, h / 2)].into_iter().enumerate().all(|(i, (to, rows))| {
            let from = CVPixelBufferGetBaseAddressOfPlane(image, i).cast::<u8>();
            let stride = CVPixelBufferGetBytesPerRowOfPlane(image, i);
            if from.is_null() || stride < w {
                return false;
            }
            copy_plane((to, w), (slice::from_raw_parts(from, (rows - 1) * stride + w), stride), w, rows);
            true
        });
        CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly);
        whole.then_some(picture).ok_or_else(|| failed("pixel buffer without planes"))
    }
}
