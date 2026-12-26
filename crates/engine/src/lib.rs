//! Recording engine. Platform-independent logic lives in the top-level modules;
//! everything that talks to an operating system lives in `platform`.
//!
//! Data flow (see docs/ARCHITECTURE.md):
//!
//! ```text
//! screen ─┐
//! camera ─┴► video thread: VideoPath (compose + encode) ─┐
//! mic ────┐                                              ├► writer thread: mp4
//! system ─┴► audio thread: mixer + AAC ──────────────────┘
//! ```

// A build with synthetic devices cannot reach the code for the real ones (platform/test_devices.rs).
#![cfg_attr(feature = "test-devices", allow(dead_code, unused_imports))]

pub mod audio;
pub mod camera;
mod color;
pub mod error;
pub mod frame;
pub mod mp4;
pub mod platform;
pub mod pointer;
pub mod preview;
mod replay;
pub use replay::Clip;
// Only the Windows and NVENC (Linux) encoders keep long-term references so far.
#[cfg(any(windows, target_os = "linux", test))]
mod refs;
mod scale;
pub mod schedule;
pub mod session;
pub mod soft;
pub mod timeline;
pub mod video;
pub mod voice;
pub mod zoom;

pub use error::{Error, Result};

/// What tests of several modules need.
#[cfg(test)]
mod testing {
    use std::process::Command;

    /// A media tool that tests decode with (`ffmpeg`, `ffprobe`), if one is installed.
    pub fn tool(name: &str) -> Option<String> {
        [format!("C:/ffmpeg/bin/{name}.exe"), name.into()]
            .into_iter()
            .find(|t| Command::new(t).arg("-version").output().is_ok())
    }
}
