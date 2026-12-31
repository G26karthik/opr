//! Which graphics chip encodes: the one that shows the picture, then the others, then the processor (the
//! caller's last resort). An encoder that fails twice in quick succession is left out for a while, so that a
//! recording whose driver keeps stalling moves on instead of going back to it every time.

use crate::{Error, Result};
use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

pub(super) const NVIDIA: u32 = 0x10DE;
/// An encoder that fails again having worked for less than this is left out...
const PROBATION: Duration = Duration::from_secs(30);
/// ...for this long, which is also how long a failure is remembered.
const FORGET: Duration = Duration::from_secs(5 * 60);

/// A graphics adapter as the choice sees it.
#[derive(Clone, Debug)]
pub(super) struct Adapter {
    pub luid: u64,
    pub vendor: u32,
    pub model: u32,
    /// Windows' own software adapter: no driver, or a remote session.
    pub software: bool,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Api {
    MediaFoundation,
    /// NVIDIA's own interface, for where Media Foundation does not reach the chip: on a laptop whose display
    /// another chip drives, NVIDIA's transform answers 0x8000FFFF (docs/dev/research/hw-accel-audit.md).
    Nvenc,
}

/// One way to encode in hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub luid: u64,
    pub api: Api,
}

/// The hardware ways to encode, best first, for a picture shown by the adapter `display`.
pub(super) fn routes(adapters: &[Adapter], display: u64) -> Vec<Route> {
    let shows = adapters.iter().find(|a| a.luid == display);
    let others = adapters.iter().filter(|a| a.luid != display);
    let (mut list, mut seen) = (Vec::new(), Vec::new());
    for a in shows.into_iter().chain(others).filter(|a| !a.software) {
        // One chip can be listed again, for virtual displays; what failed on it fails there too.
        // shortcut: two identical cards count as one; upgrade when such a computer shows up.
        if seen.contains(&(a.vendor, a.model)) {
            continue;
        }
        seen.push((a.vendor, a.model));
        let nvidia = a.vendor == NVIDIA;
        // NVIDIA's transform only works where its chip shows the picture.
        if a.luid == display || !nvidia {
            list.push(Route { luid: a.luid, api: Api::MediaFoundation });
        }
        if nvidia {
            list.push(Route { luid: a.luid, api: Api::Nvenc });
        }
    }
    list
}

/// What failed lately: the route, when, and whether it is left out.
#[derive(Clone, Default)]
pub(super) struct Failures(Vec<(Route, Instant, bool)>);

impl Failures {
    /// The path on `route` failed after working for `lived`.
    pub fn note(&mut self, route: Route, lived: Duration, now: Instant) {
        self.0.retain(|f| now.duration_since(f.1) < FORGET);
        let again = self.0.iter().any(|f| f.0 == route);
        self.0.retain(|f| f.0 != route);
        self.0.push((route, now, again && lived < PROBATION));
    }

    /// `route` did not open. That counts only after a failure while it ran, so that a picture an encoder
    /// refuses to start with does not cost it the next recording.
    pub fn unopened(&mut self, route: Route, now: Instant) {
        for f in self.0.iter_mut().filter(|f| f.0 == route && now.duration_since(f.1) < FORGET) {
            (f.1, f.2) = (now, true);
        }
    }

    pub fn left_out(&self, route: Route, now: Instant) -> bool {
        self.0.iter().any(|f| f.0 == route && f.2 && now.duration_since(f.1) < FORGET)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The failures of this process: they outlive a path, which is opened again after each.
pub(super) static FAILURES: Mutex<Failures> = Mutex::new(Failures(Vec::new()));

/// Opens the first of `routes` that works and is not left out. Returns it, or nothing, with why each one before
/// it was passed over. A closed source or a refused permission ends the search.
pub(super) fn first<T>(
    routes: &[Route],
    adapters: &[Adapter],
    failures: &Mutex<Failures>,
    now: Instant,
    mut open: impl FnMut(Route) -> Result<T>,
) -> Result<(Option<T>, String)> {
    // Never held while something opens, which can take seconds.
    let lock = || failures.lock().unwrap_or_else(PoisonError::into_inner);
    let mut why = Vec::new();
    for &route in routes {
        let name = adapters.iter().find(|a| a.luid == route.luid).map_or("", |a| a.name.as_str());
        let left_out = lock().left_out(route, now);
        if left_out {
            why.push(format!("{name}: failed twice, left out for a few minutes"));
            continue;
        }
        match open(route) {
            Ok(opened) => return Ok((Some(opened), why.join("; "))),
            Err(e @ (Error::SourceClosed | Error::PermissionDenied(_))) => return Err(e),
            Err(e) => {
                lock().unopened(route, now);
                why.push(format!("{name}: {e}"));
            }
        }
    }
    Ok((None, why.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMD: u32 = 0x1002;
    const INTEL: u32 = 0x8086;

    fn adapter(luid: u64, vendor: u32, model: u32) -> Adapter {
        Adapter { luid, vendor, model, software: false, name: format!("chip {luid}") }
    }

    fn mf(luid: u64) -> Route {
        Route { luid, api: Api::MediaFoundation }
    }

    fn nvenc(luid: u64) -> Route {
        Route { luid, api: Api::Nvenc }
    }

    fn basic(luid: u64) -> Adapter {
        Adapter { software: true, ..adapter(luid, 0x1414, 0x8c) }
    }

    #[test]
    fn the_adapter_that_shows_the_picture_comes_first_then_the_others() {
        // A laptop whose integrated chip drives the display, which Windows lists again for virtual displays.
        let hybrid = [adapter(1, AMD, 7), adapter(2, NVIDIA, 9), adapter(3, AMD, 7), basic(4)];
        assert_eq!(routes(&hybrid, 1), [mf(1), nvenc(2)]);
        // The same laptop with its switch set to the NVIDIA chip, or a monitor on a port of that chip.
        assert_eq!(routes(&hybrid, 2), [mf(2), nvenc(2), mf(1)]);
        // Two chips of other makes: a desktop with Intel graphics and an AMD card.
        assert_eq!(routes(&[adapter(1, INTEL, 1), adapter(2, AMD, 2)], 2), [mf(2), mf(1)]);
    }

    #[test]
    fn adapters_that_are_gone_or_cannot_encode_are_passed_by() {
        // The external chip was unplugged since its monitor was seen.
        assert_eq!(routes(&[adapter(1, AMD, 7)], 9), [mf(1)]);
        // A remote session or a missing driver: the display is on Windows' software adapter.
        assert_eq!(routes(&[basic(1), adapter(2, NVIDIA, 9)], 1), [nvenc(2)]);
        assert_eq!(routes(&[basic(1)], 1), []);
        // A virtual display's adapter has no encoder of its own: the chips that have one follow.
        assert_eq!(routes(&[adapter(5, 0x1234, 1), adapter(1, AMD, 7)], 5), [mf(5), mf(1)]);
    }

    #[test]
    fn a_second_quick_failure_leaves_a_route_out_for_a_while() {
        let (mut failures, start) = (Failures::default(), Instant::now());
        let at = |s| start + Duration::from_secs(s);
        let long = Duration::from_secs(600);
        // Stalls after ten minutes of work: the next opening may use it again.
        failures.note(mf(1), long, at(0));
        assert!(!failures.left_out(mf(1), at(1)));
        // It stalls again before its first picture: now it is left out, and only it.
        failures.note(mf(1), Duration::ZERO, at(12));
        assert!(failures.left_out(mf(1), at(13)));
        assert!(!failures.left_out(nvenc(2), at(13)));
        // Not for ever: a later recording tries it again, and its first failure then does not count as a second.
        assert!(!failures.left_out(mf(1), at(12 + 301)));
        failures.note(mf(1), Duration::ZERO, at(400));
        assert!(!failures.left_out(mf(1), at(401)));
        // A second failure after a long stretch of work is a first one again.
        failures.note(mf(1), long, at(500));
        assert!(!failures.left_out(mf(1), at(501)));
    }

    /// The session's part, scripted: it opens a path, the path fails after a while, and it opens again.
    #[test]
    fn a_driver_that_keeps_stalling_is_left_for_the_other_chip_and_then_for_the_processor() {
        let adapters = [adapter(1, AMD, 7), adapter(2, NVIDIA, 9)];
        let list = routes(&adapters, 1);
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let lived = Duration::from_secs;
        // Opens at `second`; the routes in `broken` do not open.
        let open = |failures: &Mutex<Failures>, second, broken: &[Route]| {
            let tried = |r| if broken.contains(&r) { Err(Error::Unsupported("stalled".into())) } else { Ok(r) };
            first(&list, &adapters, failures, at(second), tried).unwrap()
        };
        let failures = Mutex::new(Failures::default());
        let fails = |route, worked, second| failures.lock().unwrap().note(route, lived(worked), at(second));
        assert_eq!(open(&failures, 0, &[]), (Some(mf(1)), String::new()));
        // It stalls after ten minutes: the first reopening uses it again.
        fails(mf(1), 600, 600);
        assert_eq!(open(&failures, 600, &[]).0, Some(mf(1)));
        // Ten seconds later it stalls again: the other chip takes over.
        fails(mf(1), 10, 610);
        let (path, why) = open(&failures, 610, &[]);
        assert_eq!((path, why.as_str()), (Some(nvenc(2)), "chip 1: failed twice, left out for a few minutes"));
        // That one stalls too, once: it may be used again; twice: nothing is left but the processor.
        fails(nvenc(2), 10, 620);
        assert_eq!(open(&failures, 620, &[]).0, Some(nvenc(2)));
        fails(nvenc(2), 5, 625);
        assert_eq!(open(&failures, 625, &[]).0, None);

        // A reopening that fails before its first picture moves on within the same opening.
        let failures = Mutex::new(Failures::default());
        failures.lock().unwrap().note(mf(1), lived(600), at(600));
        let (path, why) = open(&failures, 600, &[mf(1)]);
        assert_eq!(path, Some(nvenc(2)));
        assert!(why.starts_with("chip 1: ") && why.ends_with("stalled"), "{why}");
        assert!(failures.lock().unwrap().left_out(mf(1), at(601)), "no second wait at the next opening");

        // Openings that fail without a failure while running leave nothing out.
        let failures = Mutex::new(Failures::default());
        for second in 0..3 {
            assert_eq!(open(&failures, second, &[mf(1)]).0, Some(nvenc(2)));
        }
        assert!(!failures.lock().unwrap().left_out(mf(1), at(3)));
    }

    #[test]
    fn a_closed_window_ends_the_search_and_counts_against_no_one() {
        let adapters = [adapter(1, AMD, 7), adapter(2, NVIDIA, 9)];
        let failures = Mutex::new(Failures::default());
        failures.lock().unwrap().note(routes(&adapters, 1)[0], Duration::ZERO, Instant::now());
        let closed: Result<(Option<()>, String)> =
            first(&routes(&adapters, 1), &adapters, &failures, Instant::now(), |_| Err(Error::SourceClosed));
        assert!(matches!(closed, Err(Error::SourceClosed)));
        assert!(!failures.lock().unwrap().left_out(routes(&adapters, 1)[0], Instant::now()));
    }
}
