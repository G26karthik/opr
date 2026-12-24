//! Shell integration and the fallbacks of the systems that cannot keep a window out of the recording.

use crate::Result;
#[cfg(target_os = "linux")]
use crate::{Error, camera::CameraLayout, frame::Rect, video::Camera};
#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::{path::Path, process::Command};

const OPENER: &str = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };

pub fn open(path: &Path) -> Result<()> {
    Command::new(OPENER).arg(path).spawn()?;
    Ok(())
}

pub fn reveal(path: &Path) -> Result<()> {
    if cfg!(target_os = "macos") {
        Command::new(OPENER).arg("-R").arg(path).spawn()?;
        Ok(())
    } else {
        open(path.parent().unwrap_or(path))
    }
}

pub fn free_space(path: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(super::existing_dir(path)).ok()?;
    Some(s.f_bavail * s.f_frsize)
}

#[cfg(target_os = "linux")]
pub fn float_window(_: u64) -> Result<()> {
    Ok(())
}

pub fn set_capturable(_: u64, _: bool) -> Result<()> {
    Ok(())
}

/// Always the first: the application holds a lock file in its configuration folder instead.
pub fn single_instance(_: &str) -> bool {
    true
}

/// ScreenCaptureKit leaves out the application's own windows; X11 and Wayland cannot.
pub fn can_hide_windows() -> bool {
    cfg!(target_os = "macos")
}

/// Only the Windows GPU path encodes AV1.
pub fn av1_available() -> bool {
    false
}

pub fn check_media() -> Result<()> {
    Ok(())
}

/// Only Windows' encoders were seen to hang in their release.
pub(crate) fn let_go<T: 'static>(held: T) {
    drop(held);
}

/// There is no floating camera bubble on X11 and Wayland: it would be recorded twice. The camera is
/// still recorded, and the stage shows where.
#[cfg(target_os = "linux")]
pub enum Preview {}

#[cfg(target_os = "linux")]
impl Preview {
    pub fn open(
        _: Arc<dyn Camera>,
        _: CameraLayout,
        _: Box<dyn Fn() -> Option<Rect> + Send>,
        _: Box<dyn Fn(CameraLayout) + Send>,
    ) -> Result<Self> {
        Err(Error::Unsupported("a floating camera preview".into()))
    }

    pub fn set_layout(&self, _: CameraLayout) {}
}
