//! Operating-system adapters. Every target provides the same functions, so the rest of the
//! engine and the application contain no platform conditionals.
//!
//! | Function | Contract |
//! |---|---|
//! | `now` | Monotonic host clock in nanoseconds, the same clock that stamps audio blocks |
//! | `displays`, `windows`, `cameras`, `microphones` | What can be recorded right now |
//! | `open_video` | The best working video path: GPU with hardware encoder first, CPU-only last |
//! | `open_camera`, `open_microphone`, `open_system_audio` | Running captures |
//! | `aac_encoder` | AAC-LC, 48 kHz stereo |
//! | `free_space` | Bytes available on the volume that holds a path |

use crate::frame::Rect;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    /// Stable while the display stays connected.
    pub id: String,
    pub name: String,
    /// Position on the virtual desktop in physical pixels.
    pub rect: Rect,
    pub scale: f32,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Display(String),
    Window(u64),
    /// Part of a display, in physical pixels relative to its top left corner.
    Region(String, Rect),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[default]
    Automatic,
    Compact,
    High,
}

#[derive(Clone, Debug)]
pub struct VideoRequest {
    pub source: Source,
    pub quality: Quality,
    pub fps: u32,
    pub cursor: bool,
    /// Skips the GPU, for diagnosis and for drivers that misbehave.
    pub software: bool,
}
