//! OPR, a free screen recorder: Download. Record. Share.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod controller;
mod files;
mod hotkeys;
mod selector;
mod settings;
mod shapes;
#[cfg(test)]
mod shots;

slint::include_modules!();

/// Holds `dir/lock` while this copy runs: `None` when another copy has it. Windows has its own single instance,
/// which also shows the first window; elsewhere two copies would share settings.json and its crash marker.
#[cfg(any(test, not(windows)))]
fn lock_instance(dir: &std::path::Path) -> std::io::Result<Option<std::fs::File>> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::File::create(dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // A second start shows the first window instead of a second application.
    if !opr_engine::platform::single_instance("OPR") {
        return Ok(());
    }
    // Held until the process ends. A folder that cannot be locked does not keep the recorder from starting.
    #[cfg(not(windows))]
    let _lock = match lock_instance(&settings::config_dir()) {
        Ok(None) => {
            eprintln!("OPR is already running.");
            return Ok(());
        }
        lock => lock,
    };
    app::run()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_one_copy_holds_the_config_folder() {
        let dir = std::env::temp_dir().join(format!("opr-instance-{}", std::process::id()));
        let first = super::lock_instance(&dir).unwrap();
        assert!(first.is_some());
        assert!(super::lock_instance(&dir).unwrap().is_none(), "a second copy got in");
        drop(first);
        assert!(super::lock_instance(&dir).unwrap().is_some(), "free again once the first is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
