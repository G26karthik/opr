//! Audio contracts and the mixer. Everything is 48 kHz interleaved stereo f32.

use crate::Result;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Sample frames per AAC packet.
pub const AAC_FRAME: usize = 1024;

/// A running microphone or system-audio capture.
pub trait AudioInput: Send {
    /// Lends every block captured since the last call with the host time of its first sample.
    /// Never blocks. No blocks is normal: system audio delivers nothing while nothing plays.
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()>;
}

pub trait AacEncoder {
    /// AudioSpecificConfig and encoder delay in samples.
    fn config(&self) -> (Vec<u8>, u32);
    /// Takes exactly `AAC_FRAME` sample frames; emits zero or more raw AAC packets.
    fn encode(&mut self, pcm: &[f32], out: &mut Vec<Vec<u8>>) -> Result<()>;
    fn finish(&mut self, out: &mut Vec<Vec<u8>>) -> Result<()>;
}

/// Places the blocks of several sources on the media timeline and sums them.
///
/// The media clock rules: gaps become silence, and a device clock that runs fast or slow is
/// corrected continuously by stretching blocks by at most one sample, so drift never builds up.
pub struct Mixer {}

impl Mixer {
    pub fn new(_sources: usize) -> Self {
        todo!()
    }

    /// `media_time` is the nanosecond position of the first sample of `block`.
    pub fn push(&mut self, _source: usize, _media_time: i64, _block: &[f32]) {
        todo!()
    }

    /// Linear gain per source; 0.0 mutes.
    pub fn set_gain(&mut self, _source: usize, _gain: f32) {
        todo!()
    }

    /// Fills `out` with the next samples if they all lie before `until` (nanoseconds of media
    /// time), else returns false. The caller keeps `until` behind the clock by the latency it
    /// grants late blocks.
    pub fn pull(&mut self, _until: i64, _out: &mut [f32]) -> bool {
        todo!()
    }
}
