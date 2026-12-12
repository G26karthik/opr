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
    app::run()
}
