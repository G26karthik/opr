//! Shell integration for the systems that have no dedicated implementation yet.

use crate::{Error, Result};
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

pub fn copy_file(_: &Path) -> Result<()> {
    Err(Error::Unsupported("copying a file to the clipboard".into()))
}

pub fn float_window(_: u64) -> Result<()> {
    Ok(())
}

pub fn set_capturable(_: u64, _: bool) -> Result<()> {
    Ok(())
}

/// No claim is made: starting twice is possible on these systems.
pub fn single_instance(_: &str) -> bool {
    true
}

pub fn check_media() -> Result<()> {
    Ok(())
}
