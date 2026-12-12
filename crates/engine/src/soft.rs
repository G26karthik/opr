//! The CPU-only video path: converts, scales and blends in NV12 without any GPU.

use crate::{
    Result,
    frame::{FrameView, Layer, Nv12},
    video::{CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoPath},
};

/// Keeps the converted screen picture and blends layers into it.
pub struct Canvas {}

impl Canvas {
    pub fn new(_w: u32, _h: u32) -> Self {
        todo!()
    }

    /// Converts the changed parts of `screen`, scaled to fit with black bars if the aspect differs.
    pub fn set_screen(&mut self, _screen: &FrameView) {
        todo!()
    }

    /// The screen with `layers` blended in, in order.
    pub fn compose(&mut self, _layers: &[Layer]) -> &Nv12 {
        todo!()
    }
}

pub struct SoftwarePath<C, E> {
    capture: C,
    encoder: E,
    canvas: Canvas,
}

impl<C: CpuCapture, E: Nv12Encoder> SoftwarePath<C, E> {
    pub fn new(capture: C, encoder: E, w: u32, h: u32) -> Self {
        Self { capture, encoder, canvas: Canvas::new(w, h) }
    }
}

impl<C: CpuCapture, E: Nv12Encoder> VideoPath for SoftwarePath<C, E> {
    fn update(&mut self) -> Result<bool> {
        let canvas = &mut self.canvas;
        self.capture.latest(&mut |frame| canvas.set_screen(&frame))
    }

    fn encode(&mut self, layers: &[Layer], pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        self.encoder.encode(self.canvas.compose(layers), pts, hint, sink)
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn size(&self) -> (u32, u32) {
        todo!()
    }

    fn name(&self) -> String {
        format!("{}, CPU, {}", self.capture.name(), self.encoder.name())
    }
}
