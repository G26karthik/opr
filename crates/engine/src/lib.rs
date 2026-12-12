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

pub mod audio;
pub mod camera;
mod color;
pub mod error;
pub mod frame;
pub mod mp4;
pub mod platform;
pub mod preview;
mod scale;
pub mod schedule;
pub mod session;
pub mod soft;
pub mod timeline;
pub mod video;

pub use error::{Error, Result};
