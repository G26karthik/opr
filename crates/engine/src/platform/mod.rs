//! Operating-system adapters. Every target provides the same functions, so the rest of the
//! engine and the application contain no platform conditionals.
//!
//! ```text
//! now() -> i64                                             monotonic host clock, nanoseconds; stamps audio blocks too
//! uptime() -> i64                                          the same, counting the time the computer slept
//! displays() -> Result<Vec<Display>>                       primary first
//! windows() -> Result<Vec<Window>>                         visible, titled, not our own
//! cameras() -> Result<Vec<Device>>
//! microphones() -> Result<Vec<Device>>                     default first
//! source_rect(&Source) -> Option<Rect>                      where the source is now, physical pixels; None when minimised, gone or not known
//! pointer() -> Option<(i32, i32, u8)>                      pointer on the desktop in physical pixels and the buttons held (bit 0 left, bit 1 right); None on Wayland
//! screenshot(display: &str) -> Result<Image>               opaque, physical pixels; backs the region selector
//! window_picture(id: u64) -> Result<Image>                 opaque; the window alone, for the picker and the preview
//! window_icon(id: u64) -> Option<Image>                    premultiplied; None without one, and on macOS
//! open_video(&VideoRequest) -> Result<Box<dyn VideoPath>>  best working path: GPU first, CPU-only last
//! open_camera(id: &str) -> Result<Arc<dyn Camera>>         empty id: default camera; reopened when the device returns
//! Preview::open(camera, layout, area, changed) -> Result<Preview>   floating camera bubble the user drags and resizes;
//!                                                          `area` is polled for the recorded region, `changed` gets each new layout;
//!                                                          on macOS opened and `set_layout` on the main thread (the UI thread), dropped on any
//! open_microphone(id: &str, reduce_echo: bool) -> Result<Box<dyn AudioInput>> empty id: default microphone, followed when it changes;
//!                                                          reduce_echo: echo cancellation of speaker sound, Windows only (ignored elsewhere)
//! open_system_audio() -> Result<Box<dyn AudioInput>>
//! aac_encoder(Quality) -> Result<Box<dyn AacEncoder>>      AAC-LC, 48 kHz stereo (Linux: Opus, from the system libopus)
//! prioritize_thread()                                      best effort: this thread handles live media
//! keep_awake() -> Awake                                    no sleep and no dark display until it is dropped
//! on_quit(f)                                               `f` runs when the system ends the application without returning from its event loop
//! free_space(&Path) -> Option<u64>                         bytes left on the volume
//! open(&Path) / reveal(&Path)                              the default program / the file in a file manager
//! copy_file(&[PathBuf]) -> Result<()>                      the files themselves on the clipboard
//! float_window(native handle) -> Result<()>                tool window: not recorded, not in the taskbar, never active
//! set_capturable(native handle, bool) -> Result<()>        whether screen capture may contain this window
//! can_hide_windows() -> bool                               false: nothing keeps our windows out of the recording, so the application
//!                                                          keeps them away from the recorded area (X11, Wayland)
//! av1_available() -> bool                                  a hardware AV1 encoder exists on the adapter that records (Windows only); the AV1 output is offered then
//! check_media() -> Result<()>                              the system libraries the media path loads on demand exist
//! single_instance(window title) -> bool                    false if the application runs already, after bringing its window to the front
//! ```

use crate::{frame::Rect, video::VideoCodec};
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
/// NVENC, which Linux uses as one of its encoders and Windows for an NVIDIA chip without the display.
#[cfg(windows)]
#[path = "linux/nvenc.rs"]
mod nvenc;

/// Linux loads its H.264 encoder (Cisco's OpenH264) at run time and downloads it when the user agrees; the
/// other systems have an encoder of their own, and nothing is asked.
#[cfg(target_os = "linux")]
pub mod h264lib;
#[cfg(target_os = "linux")]
mod openh264;
#[cfg(target_os = "linux")]
pub(crate) use openh264::pictures;
#[cfg(all(target_os = "linux", test))]
pub(crate) use openh264::software_encoder;
#[cfg(not(target_os = "linux"))]
pub mod h264lib {
    use crate::{Error, Result};
    pub const NOTICE: &str = "";
    pub const LICENSE: &str = "";
    pub fn applies() -> bool {
        false
    }
    pub fn enabled() -> bool {
        false
    }
    pub fn set_enabled(_: bool) -> Result<()> {
        Ok(())
    }
    pub fn ready() -> bool {
        true
    }
    pub fn download() -> Result<()> {
        Err(Error::Unsupported("nothing to download here".into()))
    }
}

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

impl Display {
    /// Wayland: the system's dialog chooses what is recorded, so there is no geometry (size zero)
    /// and neither windows nor areas can be offered.
    pub fn chosen_by_system(&self) -> bool {
        self.rect.w == 0
    }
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
    /// A fixed low quantiser at the source's size (up to 4096 pixels in H.264, 8192 in AV1). No bitrate cap and no quality
    /// drop in heavy motion; unchanged frames are still not encoded. Lossy, not lossless.
    Maximum,
    /// A fixed quantiser from a compression strength in percent, see [`Quality::custom_qp`]; no caps either.
    Custom(u8),
}

impl Quality {
    /// The quantiser of Maximum, and of Custom at 0 %: the finest step the Windows quality table was measured at.
    pub const FINEST_QP: u8 = 16;
    /// The quantiser of Custom at 100 %: the coarsest step that table was measured at is 41, this stays under it.
    pub const COARSEST_QP: u8 = 40;

    /// Quantiser for a compression strength, linear from 0 % (`FINEST_QP`, 16) to 100 % (`COARSEST_QP`, 40):
    /// `16 + round(strength * 24 / 100)`. Every 6 steps double the quantiser step. A higher strength
    /// usually gives a smaller file at the cost of detail, but the size also depends on the content:
    /// no size is promised.
    pub fn custom_qp(strength: u8) -> u8 {
        Self::FINEST_QP
            + ((u32::from(strength.min(100)) * u32::from(Self::COARSEST_QP - Self::FINEST_QP) + 50) / 100) as u8
    }

    /// The fixed quantiser of the presets that do not adapt to motion.
    pub fn fixed_qp(self) -> Option<u8> {
        match self {
            Quality::Maximum => Some(Self::FINEST_QP),
            Quality::Custom(strength) => Some(Self::custom_qp(strength)),
            _ => None,
        }
    }
}

/// How large the picture is recorded. A choice larger than the source records at the source's size:
/// nothing is ever enlarged. Above 4096 pixels on the long side (8192 in AV1) the encoders stop, so the
/// picture is reduced to fit, keeping its shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    /// Follows the quality.
    #[default]
    Automatic,
    Native,
    P2160,
    P1440,
    P1080,
    P720,
}

#[derive(Clone, Debug)]
pub struct VideoRequest {
    pub source: Source,
    pub quality: Quality,
    pub resolution: Resolution,
    pub fps: u32,
    pub cursor: bool,
    /// Skips the GPU, for diagnosis and for drivers that misbehave.
    pub software: bool,
    /// AV1 needs a hardware encoder; without one the recording is H.264 and the path says so.
    pub codec: VideoCodec,
}

/// The NAL unit types of an Annex B stream, in order.
#[cfg(any(windows, target_os = "linux"))]
fn nal_types(data: &[u8]) -> Vec<u8> {
    data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 31).collect()
}

/// Encodes one blank key frame and says whether it came out as the one packet the MP4 writer needs
/// (SPS, PPS, IDR slice), so a driver that opens but emits something else falls back instead of
/// corrupting a recording. The caller resets the encoder's own state.
#[cfg(any(windows, target_os = "linux"))]
fn blank_key_frame_is_valid(encoder: &mut impl crate::video::Nv12Encoder, w: u32, h: u32) -> crate::Result<bool> {
    let mut packets = Vec::new();
    let hint = crate::video::FrameHint { key: true, qp: 26, camera: 0 };
    encoder.encode(&crate::frame::Nv12::new(w, h), -1, hint, &mut |p| {
        packets.push(p);
        Ok(())
    })?;
    Ok(packets.len() == 1
        && packets[0].key
        && nal_types(&packets[0].data).iter().filter(|&&t| t == 7 || t == 8 || t == 5).count() == 3)
}

/// The nearest directory of `path` that exists: the output file is not there yet.
fn existing_dir(path: &std::path::Path) -> &std::path::Path {
    path.ancestors().find(|p| p.exists()).unwrap_or(std::path::Path::new("."))
}

/// The setting for a quantiser, between points measured at (quantiser, setting); flat beyond the first and the last.
#[cfg(any(windows, target_os = "macos", test))]
fn setting_for(table: &[(u8, f32)], qp: u8) -> f32 {
    let at = table.partition_point(|p| p.0 <= qp);
    match (at.checked_sub(1).map(|i| table[i]), table.get(at)) {
        (Some((q0, v0)), Some(&(q1, v1))) => v0 + f32::from(qp - q0) / f32::from(q1 - q0) * (v1 - v0),
        (Some((_, v)), None) | (None, Some(&(_, v))) => v,
        (None, None) => unreachable!("a table is not empty"),
    }
}

/// `source` on the desktop, given how the system finds displays and windows.
fn locate(
    source: &Source,
    display: impl Fn(&str) -> Option<Rect>,
    window: impl Fn(u64) -> Option<Rect>,
) -> Option<Rect> {
    match source {
        Source::Display(id) => display(id),
        Source::Region(id, r) => display(id).map(|d| Rect { x: d.x + r.x, y: d.y + r.y, ..*r }),
        Source::Window(id) => window(*id),
    }
}

// At the end of the file, so that a release built without the feature keeps its line numbers.
#[cfg(feature = "test-devices")]
mod test_devices;
#[cfg(feature = "test-devices")]
pub use test_devices::{cameras, microphones, open_camera, open_microphone, open_system_audio, screenshot};

/// The tests may open the real camera, microphone, system sound and display only where they are nobody's, on a CI machine, or
/// when told to with `OPR_TEST_DEVICES=1`. On macOS the only such test is ignored.
#[cfg(all(test, not(target_os = "macos")))]
pub(crate) fn real_devices() -> bool {
    ["GITHUB_ACTIONS", "OPR_TEST_DEVICES"].iter().any(|v| std::env::var_os(v).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_advances_in_nanoseconds() {
        let (a, b) = (now(), {
            std::thread::sleep(std::time::Duration::from_millis(50));
            now()
        });
        assert!((50_000_000..500_000_000).contains(&(b - a)), "{}", b - a);
    }

    #[test]
    fn free_space_of_a_missing_file_is_that_of_its_directory() {
        let path = std::env::temp_dir().join("opr-missing-dir").join("a.mp4");
        assert_eq!(existing_dir(&path), std::env::temp_dir());
        assert!(free_space(&path).is_some_and(|n| n > 0));
    }

    #[test]
    fn regions_are_placed_on_their_display_and_windows_are_asked_for() {
        let display = |id: &str| (id == "a").then_some(Rect { x: 100, y: 50, w: 800, h: 600 });
        let window = |id: u64| (id == 7).then_some(Rect { x: 1, y: 2, w: 3, h: 4 });
        let region = Rect { x: 10, y: 20, w: 30, h: 40 };
        assert_eq!(
            locate(&Source::Region("a".into(), region), display, window),
            Some(Rect { x: 110, y: 70, ..region })
        );
        assert_eq!(locate(&Source::Window(7), display, window), window(7));
        assert_eq!(locate(&Source::Display("b".into()), display, window), None);
    }
}
