//! The microphone: how it is opened, and its live level on the dock while it is on and nothing records.

use super::with_app;
use opr_engine::{
    Result,
    audio::AudioInput,
    platform,
    voice::{Leveled, SharedVoice},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

const INTERVAL: Duration = Duration::from_millis(50);
/// How much of the level is kept per interval; a quick rise and a slow fall read well.
const FALL: f32 = 0.8;

/// What is known about the voice at each microphone. The meter learns it, so a recording starts with the right volume.
static VOICES: Mutex<BTreeMap<String, SharedVoice>> = Mutex::new(BTreeMap::new());

/// Opens a microphone; `even` brings the voice at it to one level.
pub fn open(device: &str, even: bool, reduce_echo: bool) -> Result<Box<dyn AudioInput>> {
    let input = platform::open_microphone(device, reduce_echo)?;
    if !even {
        return Ok(input);
    }
    let voice = VOICES.lock().unwrap_or_else(PoisonError::into_inner).entry(device.to_owned()).or_default().clone();
    Ok(Box::new(Leveled::new(input, voice)))
}

/// The level after one more reading: a quick rise and a slow fall. The square root lifts quiet speech into view.
pub fn smooth(level: f32, peak: f32) -> f32 {
    peak.sqrt().min(1.0).max(level * FALL)
}

/// Dropping it ends the thread that listens.
pub struct Meter {
    /// Also held by the thread for as long as it listens.
    stop: Arc<AtomicBool>,
    device: String,
    even: bool,
}

impl Meter {
    pub fn start(device: String, even: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let id = device.clone();
        thread::spawn(move || {
            // A microphone that is gone is replaced by the default one, as the recording does.
            let Ok(mut input) = open(&device, even, false).or_else(|_| open("", even, false)) else {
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
        Self { stop, device: id, even }
    }

    /// Whether this meter still listens to `device`; one whose microphone failed has to be started again.
    pub fn listens_to(&self, device: &str, even: bool) -> bool {
        self.device == device && self.even == even && Arc::strong_count(&self.stop) > 1
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_meter_is_kept_for_the_same_microphone() {
        let stop = Arc::new(AtomicBool::new(false));
        let listening = stop.clone(); // stands for the thread; no microphone is opened
        let meter = Meter { stop, device: "a".into(), even: true };
        assert!(meter.listens_to("a", true), "the microphone would be opened again");
        assert!(!meter.listens_to("b", true) && !meter.listens_to("a", false));
        drop(listening);
        assert!(!meter.listens_to("a", true), "a meter whose thread ended");
    }
}
