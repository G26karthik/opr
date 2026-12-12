//! The camera overlay: layout, shape masks and rendering into a [`Layer`].
//!
//! The same rendered sprite feeds the recording and the floating preview, so what the user sees
//! is what is recorded. Moving or resizing only changes the next sprite; nothing restarts.

use crate::{
    Result,
    frame::{FrameView, Layer},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Ellipse,
    /// Corner radius as a fraction of the shorter side, 0.0..=0.5.
    Rect {
        radius: f32,
    },
    /// A closed freehand outline; points are in the unit square.
    Outline(Vec<(f32, f32)>),
    /// SVG source; the area it paints is where the camera shows.
    Svg(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Border {
    /// Fraction of the overlay height.
    pub width: f32,
    pub rgb: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraLayout {
    pub visible: bool,
    /// Centre, as fractions of the output width and height.
    pub center: (f32, f32),
    /// Height as a fraction of the output height.
    pub size: f32,
    /// Width divided by height.
    pub aspect: f32,
    pub shape: Shape,
    /// 1.0 shows the largest part of the camera picture that fits `aspect`.
    pub zoom: f32,
    /// Moves the visible part within the camera picture, -1.0..=1.0 per axis.
    pub pan: (f32, f32),
    pub mirror: bool,
    pub border: Option<Border>,
    /// A PNG drawn over the camera. Its transparent outside also clips the camera, and the
    /// camera shows through its enclosed transparent areas.
    pub frame: Option<PathBuf>,
}

impl Default for CameraLayout {
    fn default() -> Self {
        Self {
            visible: true,
            center: (0.89, 0.81),
            size: 0.28,
            aspect: 1.0,
            shape: Shape::Ellipse,
            zoom: 1.0,
            pan: (0.0, 0.0),
            mirror: true,
            border: None,
            frame: None,
        }
    }
}

/// Renders camera pictures for one output size. Masks are cached until the layout changes.
pub struct CameraRenderer {}

impl CameraRenderer {
    pub fn new(_output: (u32, u32)) -> Self {
        todo!()
    }

    /// Validates and adopts a layout. On error (bad SVG or PNG) the previous layout stays.
    pub fn set_layout(&mut self, _layout: &CameraLayout) -> Result<()> {
        todo!()
    }

    /// `None` while the camera is hidden.
    pub fn render(&mut self, _camera: &FrameView) -> Option<Layer> {
        todo!()
    }
}
