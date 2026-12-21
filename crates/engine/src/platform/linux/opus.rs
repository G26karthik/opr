//! Opus through the system's libopus, loaded when recording starts: OPR carries no audio encoder of
//! its own on Linux. Without the library the recording has no sound (the session says so).

use crate::{
    Error, Result,
    audio::{AacEncoder, CHANNELS, Codec, OPUS_FRAME, RATE, opus_config},
};
use std::ffi::{c_int, c_void};

const APPLICATION_AUDIO: c_int = 2049;
const SET_BITRATE: c_int = 4002;
const GET_LOOKAHEAD: c_int = 4027;
/// Longest packet we accept from one call; Opus packets of 20 ms stay far below it.
const MAX_PACKET: usize = 1500;

fn unsupported(why: impl std::fmt::Display) -> Error {
    Error::Unsupported(format!("Opus: {why}"))
}

type Create = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
type EncodeFloat = unsafe extern "C" fn(*mut c_void, *const f32, c_int, *mut u8, i32) -> i32;
type Ctl = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void);

/// # Safety
/// `T` must be the C type of symbol `name` (NUL-terminated) and the library must outlive the copy.
unsafe fn sym<T: Copy>(lib: &libloading::Library, name: &'static [u8]) -> Result<T> {
    // SAFETY: the caller promises the type.
    unsafe { lib.get::<T>(name) }
        .map(|s| *s)
        .map_err(|_| unsupported(format!("no {}", String::from_utf8_lossy(&name[..name.len() - 1]))))
}

fn library() -> Result<libloading::Library> {
    // SAFETY: libopus has no load-time side effects.
    unsafe { libloading::Library::new("libopus.so.0") }.map_err(|_| unsupported("no libopus.so.0"))
}

pub fn aac_encoder(bitrate: u32) -> Result<Box<dyn AacEncoder>> {
    let lib = library()?;
    // SAFETY: the signatures are those of opus.h; the library is kept in the struct.
    unsafe {
        let create: Create = sym(&lib, b"opus_encoder_create\0")?;
        let encode: EncodeFloat = sym(&lib, b"opus_encode_float\0")?;
        let ctl: Ctl = sym(&lib, b"opus_encoder_ctl\0")?;
        let destroy: Destroy = sym(&lib, b"opus_encoder_destroy\0")?;
        let mut err = 0;
        let enc = create(RATE as i32, CHANNELS as c_int, APPLICATION_AUDIO, &mut err);
        if enc.is_null() || err != 0 {
            return Err(Error::platform("Starting the Opus encoder", format!("libopus error {err}")));
        }
        let mut this = Opus { _lib: lib, enc, encode, destroy, lookahead: 0, finished: false };
        let mut lookahead: c_int = 0;
        let set = ctl(enc, SET_BITRATE, bitrate as c_int);
        let get = ctl(enc, GET_LOOKAHEAD, &mut lookahead as *mut c_int);
        if set != 0 || get != 0 || lookahead < 0 {
            return Err(Error::platform("Starting the Opus encoder", format!("libopus error {set} {get}")));
        }
        this.lookahead = lookahead as u32;
        Ok(Box::new(this))
    }
}

struct Opus {
    enc: *mut c_void,
    encode: EncodeFloat,
    destroy: Destroy,
    /// Encoder delay in samples at 48 kHz, which is also the pre-skip.
    lookahead: u32,
    finished: bool,
    /// Last field: the code above must not run after the library is unloaded.
    _lib: libloading::Library,
}

// SAFETY: the encoder state is only touched through `&mut self`, from one thread at a time.
unsafe impl Send for Opus {}

impl Opus {
    fn packet(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        if pcm.len() != OPUS_FRAME * CHANNELS {
            return Err(Error::platform("Encoding audio", format!("{} samples, Opus takes 20 ms blocks", pcm.len())));
        }
        let mut buf = vec![0u8; MAX_PACKET];
        // SAFETY: `pcm` holds OPUS_FRAME frames, `buf` MAX_PACKET bytes, `enc` is a live encoder.
        let n =
            unsafe { (self.encode)(self.enc, pcm.as_ptr(), OPUS_FRAME as c_int, buf.as_mut_ptr(), MAX_PACKET as i32) };
        if n < 0 {
            return Err(Error::platform("Encoding audio", format!("libopus error {n}")));
        }
        buf.truncate(n as usize);
        out.push(buf);
        Ok(())
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: `enc` came from opus_encoder_create and is destroyed once.
        unsafe { (self.destroy)(self.enc) }
    }
}

impl AacEncoder for Opus {
    fn codec(&self) -> Codec {
        Codec::Opus
    }

    fn config(&self) -> (Vec<u8>, u32) {
        (opus_config(CHANNELS as u8, self.lookahead as u16, RATE), self.lookahead)
    }

    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()> {
        if self.finished {
            return Err(Error::platform("Encoding audio", "the encoder is finished"));
        }
        self.packet(pcm, out)
    }

    /// One block of silence pushes the last real samples out of the encoder's delay.
    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()> {
        if !std::mem::replace(&mut self.finished, true) {
            self.packet(&[0.0; OPUS_FRAME * CHANNELS], out)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of the wrong size is an error the session reports, not a panic that ends the audio thread.
    #[test]
    fn a_block_of_the_wrong_size_is_an_error() {
        let Ok(mut encoder) = aac_encoder(128_000) else {
            eprintln!("skipped: no libopus");
            return;
        };
        let mut out = Vec::new();
        assert!(encoder.encode(&[0.0; 10], &mut out).is_err());
        assert!(out.is_empty());
    }

    #[test]
    fn sound_survives_the_encoder() {
        let Ok(encoder) = aac_encoder(128_000) else {
            eprintln!("skipped: no libopus");
            return;
        };
        crate::audio::tests::check_decoded(encoder, |packets| {
            let lib = library().unwrap();
            // SAFETY: signatures from opus.h; `lib` outlives the calls.
            unsafe {
                let create: unsafe extern "C" fn(i32, c_int, *mut c_int) -> *mut c_void =
                    sym(&lib, b"opus_decoder_create\0").unwrap();
                let decode: unsafe extern "C" fn(*mut c_void, *const u8, i32, *mut f32, c_int, c_int) -> c_int =
                    sym(&lib, b"opus_decode_float\0").unwrap();
                let destroy: Destroy = sym(&lib, b"opus_decoder_destroy\0").unwrap();
                let mut err = 0;
                let dec = create(RATE as i32, CHANNELS as c_int, &mut err);
                assert!(!dec.is_null() && err == 0, "decoder {err}");
                let mut left = Vec::new();
                let mut pcm = vec![0f32; OPUS_FRAME * CHANNELS];
                for p in packets {
                    let n = decode(dec, p.as_ptr(), p.len() as i32, pcm.as_mut_ptr(), OPUS_FRAME as c_int, 0);
                    assert_eq!(n, OPUS_FRAME as c_int);
                    left.extend(pcm.chunks(CHANNELS).map(|f| f[0]));
                }
                destroy(dec);
                left
            }
        });
    }
}
