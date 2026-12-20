//! The live microphone level shown on the dock while the microphone is on and nothing records.

use super::with_app;
use opr_engine::platform;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

const INTERVAL: Duration = Duration::from_millis(50);
/// How much of the level is kept per interval; a quick rise and a slow fall read well.
const FALL: f32 = 0.8;

/// The level after one more reading: a quick rise and a slow fall. The square root lifts quiet speech into view.
pub fn smooth(level: f32, peak: f32) -> f32 {
    peak.sqrt().min(1.0).max(level * FALL)
}

/// Dropping it ends the thread that listens.
pub struct Meter(Arc<AtomicBool>);

impl Meter {
    pub fn start(device: String) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        thread::spawn(move || {
            // A microphone that is gone is replaced by the default one, as the recording does.
            let Ok(mut input) =
                platform::open_microphone(&device, false).or_else(|_| platform::open_microphone("", false))
            else {
                return;
            };
            let mut level = 0.0f32;
            while !flag.load(Relaxed) {
                thread::sleep(INTERVAL);
                let mut peak = 0.0f32;
                if input.read(&mut |_, samples| peak = samples.iter().fold(peak, |p, s| p.max(s.abs()))).is_err() {
                    return;
                }
                level = smooth(level, peak);
                let _ = slint::invoke_from_event_loop(move || with_app(|app| app.state().set_level(level)));
            }
            let _ = slint::invoke_from_event_loop(|| with_app(|app| app.state().set_level(0.0)));
        });
        Self(stop)
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}
