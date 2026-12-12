//! Crash-tolerant MP4 writing.
//!
//! While recording, the file is a fragmented MP4, so everything up to the last flushed fragment
//! survives a crash. `finish` appends a regular index and turns the fragments into one plain
//! `mdat`, so the result is an ordinary MP4 without rewriting any media ("hybrid MP4").

use crate::{Result, video::VideoPacket};
use std::path::Path;

pub struct VideoTrack {
    pub w: u32,
    pub h: u32,
}

/// AAC-LC, 1024 samples per packet.
pub struct AudioTrack {
    pub rate: u32,
    pub channels: u16,
    /// AudioSpecificConfig.
    pub config: Vec<u8>,
    /// Samples the encoder emits before the first real one; hidden with an edit list.
    pub priming: u32,
}

pub struct Mp4Writer {}

impl Mp4Writer {
    pub fn create(_path: &Path, _video: VideoTrack, _audio: Option<AudioTrack>) -> Result<Self> {
        todo!()
    }

    /// Packets must arrive with strictly increasing pts; the first must be a key frame.
    pub fn video(&mut self, _packet: VideoPacket) -> Result<()> {
        todo!()
    }

    /// One AAC packet. Audio is contiguous from media time 0, so packets need no timestamp.
    pub fn audio(&mut self, _packet: &[u8]) -> Result<()> {
        todo!()
    }

    /// Writes the final index. `duration` (nanoseconds of media time) ends the last video frame.
    pub fn finish(self, _duration: i64) -> Result<()> {
        todo!()
    }
}

/// Finalises a recording that was interrupted. Returns false if the file was already complete.
pub fn recover(_path: &Path) -> Result<bool> {
    todo!()
}
