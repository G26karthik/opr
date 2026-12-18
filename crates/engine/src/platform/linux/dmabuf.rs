//! Wayland screen pictures that stay on the GPU: PipeWire DMA-BUF -> VA-API VPP (BGRx to NV12) -> VA-API encode.
//! Anything the GPU path cannot do moves the recording, once, to the memory path (`SoftwarePath`) with the
//! reason in `name()`.

use super::{
    portal::{self, DmaFrame},
    vaapi::VaApi,
};
use crate::{
    Result,
    frame::Layer,
    soft::SoftwarePath,
    video::{Change, FrameHint, Nv12Encoder, PacketSink, VideoPath, merge},
};

// One value per recording, so its size costs nothing.
#[allow(clippy::large_enum_variant)]
enum Mode {
    /// `current` is the newest picture; it holds one compositor buffer until the next one replaces it.
    Gpu {
        capture: portal::Capture,
        encoder: VaApi,
        current: DmaFrame,
        /// Screen damage since the last encoded frame, for the encoder's scene hook like `SoftwarePath`.
        change: Option<Change>,
    },
    Cpu(SoftwarePath<portal::Capture, VaApi>),
    /// Only while `switch` moves the parts from one mode to the other.
    Gone,
}

pub(super) struct DmabufPath {
    mode: Mode,
    size: (u32, u32),
}

/// The GPU path if the first picture converts, else the memory path saying why.
pub(super) fn open(mut capture: portal::Capture, mut encoder: VaApi, w: u32, h: u32) -> Box<dyn VideoPath> {
    let tried = match capture.take_dma() {
        Ok(Some(first)) => {
            // Converting once proves the import and the VPP on this driver before anything is recorded.
            match encoder.convert_dmabuf(&first, FrameHint { key: true, qp: 26 }) {
                Ok(_) => Ok(first),
                Err(e) => Err(format!("the first picture did not convert: {e}")),
            }
        }
        Ok(None) => Err("no DMA-BUF picture arrived".into()),
        Err(e) => Err(e.to_string()),
    };
    match tried {
        Ok(current) => {
            Box::new(DmabufPath { mode: Mode::Gpu { capture, encoder, current, change: None }, size: (w, h) })
        }
        Err(why) => {
            capture.use_shm();
            Box::new(SoftwarePath::new(capture, encoder, w, h).because(format!("DMA-BUF capture not used: {why}")))
        }
    }
}

/// Why this frame must be composed in memory. Camera, cursor highlight and zoom arrive as layers; blending
/// them in VPP is not done.
// shortcut: any overlay moves the recording to the CPU path for good; blend layers in VPP when GPU recordings with overlays matter.
fn cpu_reason(layers: &[Layer]) -> Option<&'static str> {
    (!layers.is_empty()).then_some("overlays are composed in memory")
}

impl DmabufPath {
    fn switch(&mut self, why: String) {
        let Mode::Gpu { mut capture, encoder, current, .. } = std::mem::replace(&mut self.mode, Mode::Gone) else {
            return;
        };
        drop(current);
        capture.use_shm();
        let (w, h) = self.size;
        self.mode =
            Mode::Cpu(SoftwarePath::new(capture, encoder, w, h).because(format!("DMA-BUF capture stopped: {why}")));
    }
}

impl VideoPath for DmabufPath {
    fn update(&mut self) -> Result<Option<Change>> {
        match &mut self.mode {
            Mode::Gpu { capture, current, change, .. } => Ok(capture.take_dma()?.map(|frame| {
                let now = frame.change.unwrap_or(Change::WHOLE);
                *change = merge(*change, Some(now));
                *current = frame; // the old picture drops here and its buffer goes back
                now
            })),
            Mode::Cpu(path) => path.update(),
            Mode::Gone => Ok(None),
        }
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let why = match &mut self.mode {
            Mode::Gpu { encoder, current, change, .. } => match cpu_reason(layers) {
                Some(why) => why.to_string(),
                None => match encoder.convert_dmabuf(current, hint) {
                    Ok(next) => {
                        // No overlays on this path, so no camera rectangle.
                        encoder.scene(change.take(), None);
                        return encoder.encode_converted(next, pts, hint, sink);
                    }
                    Err(e) => format!("conversion failed: {e}"),
                },
            },
            Mode::Cpu(path) => return path.encode(layers, pts, hint, sink),
            Mode::Gone => return Ok(()),
        };
        self.switch(why);
        self.encode(layers, pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        match &mut self.mode {
            Mode::Gpu { encoder, .. } => encoder.finish(sink),
            Mode::Cpu(path) => path.finish(sink),
            Mode::Gone => Ok(()),
        }
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn name(&self) -> String {
        match &self.mode {
            Mode::Gpu { encoder, .. } => format!("Wayland portal, PipeWire DMA-BUF, VA-API VPP, {}", encoder.name()),
            Mode::Cpu(path) => path.name(),
            Mode::Gone => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Image;
    use std::sync::Arc;

    #[test]
    fn only_overlays_send_a_recording_to_the_cpu() {
        let layer = Layer { image: Arc::new(Image { w: 1, h: 1, data: vec![0; 4] }), x: 0, y: 0 };
        assert_eq!(cpu_reason(&[]), None);
        assert!(cpu_reason(&[layer]).is_some());
    }
}
