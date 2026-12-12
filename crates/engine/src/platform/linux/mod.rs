//! Linux adapters.

mod aac;

pub use aac::aac_encoder;

use std::path::Path;

/// CLOCK_MONOTONIC in nanoseconds, the clock behind `std::time::Instant` and PulseAudio stream times.
pub fn now() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec * 1_000_000_000 + t.tv_nsec as i64
}

pub fn free_space(path: &Path) -> Option<u64> {
    // The output file may not exist yet, so ask about the nearest directory that does.
    let dir = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("."));
    let s = rustix::fs::statvfs(dir).ok()?;
    Some(s.f_bavail * s.f_frsize)
}
