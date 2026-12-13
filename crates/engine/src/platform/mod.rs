//! Operating-system adapters. Every target provides the same functions, so the rest of the
//! engine and the application contain no platform conditionals.
//!
//! ```text
//! now() -> i64                                             monotonic host clock, nanoseconds; stamps audio blocks too
//! displays() -> Result<Vec<Display>>                       primary first
//! windows() -> Result<Vec<Window>>                         visible, titled, not our own
//! cameras() -> Result<Vec<Device>>
//! microphones() -> Result<Vec<Device>>                     default first
//! source_rect(&Source) -> Option<Rect>                      where the source is now, physical pixels; None when minimised or gone
//! screenshot(display: &str) -> Result<Image>               opaque, physical pixels; backs the region selector
//! open_video(&VideoRequest) -> Result<Box<dyn VideoPath>>  best working path: GPU first, CPU-only last
//! open_camera(id: &str) -> Result<Arc<dyn Camera>>         empty id: default camera; reopens itself when the device returns
//! Preview::open(camera, layout, area, changed) -> Result<Preview>   floating camera bubble the user drags and resizes;
//!                                                          `area` is polled for the recorded region, `changed` gets each new layout
//! open_microphone(id: &str) -> Result<Box<dyn AudioInput>> empty id: default microphone, followed when it changes
//! open_system_audio() -> Result<Box<dyn AudioInput>>
//! aac_encoder(Quality) -> Result<Box<dyn AacEncoder>>      AAC-LC, 48 kHz stereo
//! prioritize_thread()                                      best effort: this thread handles live media
//! free_space(&Path) -> Option<u64>                         bytes left on the volume
//! open(&Path) / reveal(&Path)                              the default program / the file in a file manager
//! copy_file(&Path) -> Result<()>                           the file itself on the clipboard
//! float_window(native handle) -> Result<()>                tool window: not recorded, not in the taskbar, never active
//! set_capturable(native handle, bool) -> Result<()>        whether screen capture may contain this window
//! check_media() -> Result<()>                              the system libraries the media path loads on demand exist
//! single_instance(window title) -> bool                    false if the application runs already, after bringing its window to the front
//! ```

use crate::frame::Rect;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(not(windows))]
mod portable;
#[cfg(not(windows))]
pub use portable::*;
/// Compiled on every host, so that its tests run without a Mac.
#[cfg(any(target_os = "macos", test))]
#[path = "macos/logic.rs"]
mod macos_logic;

#[cfg(target_os = "linux")]
mod openh264;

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
