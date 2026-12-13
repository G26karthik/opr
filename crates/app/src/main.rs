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

fn main() -> Result<(), slint::PlatformError> {
    // A second start shows the first window instead of a second application.
    if !opr_engine::platform::single_instance("OPR") {
        return Ok(());
    }
    app::run()
}
