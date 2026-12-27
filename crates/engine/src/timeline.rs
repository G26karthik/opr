//! Maps host time (the OS monotonic clock, nanoseconds) to media time, leaving pauses out.

/// All streams of a session share one timeline, so a pause cuts audio and video at the same
/// instant even when their samples arrive late.
#[derive(Debug, Clone)]
pub struct Timeline {
    /// (host start, media start) of every running span, oldest first.
    spans: Vec<(i64, i64)>,
    /// Host time at which the matching span ended; one shorter than `spans` while running.
    ends: Vec<i64>,
    /// Latest host time passed to `advance`.
    seen: i64,
    /// Latest time of the clock that counts sleep.
    seen_uptime: i64,
}

/// Host and media times are nanoseconds.
pub const SECOND: i64 = 1_000_000_000;
const MAX_JUMP: i64 = 5 * SECOND;

impl Timeline {
    /// `uptime` is `platform::uptime()` at `host`.
    pub fn start(host: i64, uptime: i64) -> Self {
        Self { spans: vec![(host, 0)], ends: Vec::new(), seen: host, seen_uptime: uptime }
    }

    pub fn is_paused(&self) -> bool {
        self.ends.len() == self.spans.len()
    }

    pub fn pause(&mut self, host: i64) {
        if !self.is_paused() {
            let start = self.spans[self.spans.len() - 1].0;
            self.ends.push(host.max(start));
        }
    }

    pub fn resume(&mut self, host: i64) {
        if self.is_paused() {
            let media = self.duration(host);
            self.spans.push((host.max(self.ends[self.ends.len() - 1]), media));
        }
    }

    /// Every thread calls this with the current time, on both clocks, before using the timeline. A jump of
    /// `uptime` means the
    /// computer slept (or the process was frozen); the recording is then paused from before the gap, until it is
    /// resumed. True if this call did that.
    pub fn advance(&mut self, now: i64, uptime: i64) -> bool {
        let slept = uptime - self.seen_uptime > MAX_JUMP && !self.is_paused();
        if slept {
            self.pause(self.seen);
        }
        self.seen = self.seen.max(now);
        self.seen_uptime = self.seen_uptime.max(uptime);
        slept
    }

    /// Media time of a host instant, or `None` if it falls before the start or inside a pause.
    pub fn media_time(&self, host: i64) -> Option<i64> {
        let i = self.spans.iter().rposition(|&(start, _)| host >= start)?;
        match self.ends.get(i) {
            Some(&end) if host >= end => None,
            _ => Some(self.spans[i].1 + host - self.spans[i].0),
        }
    }

    /// How many pauses there have been, so that one that passed between two looks is noticed.
    pub fn pauses(&self) -> usize {
        self.ends.len()
    }

    /// Total recorded media time at host time `now`.
    pub fn duration(&self, now: i64) -> i64 {
        let (start, media) = self.spans[self.spans.len() - 1];
        let end = if self.is_paused() { self.ends[self.ends.len() - 1] } else { now.max(start) };
        media + end - start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_sleep_becomes_a_pause() {
        let s = 1_000_000_000;
        let mut t = Timeline::start(0, 0);
        t.advance(4 * s, 4 * s);
        t.advance(3000 * s, 3000 * s);
        t.advance(3001 * s, 3001 * s);
        assert!(t.is_paused(), "waking up does not resume by itself");
        assert_eq!(t.duration(3001 * s), 4 * s);
        assert_eq!(t.media_time(1000 * s), None);
        assert_eq!(t.media_time(3001 * s), None);
        t.resume(3001 * s);
        assert_eq!(t.duration(3002 * s), 5 * s);
    }

    /// Linux and macOS: the host clock stands still while the computer sleeps.
    #[test]
    fn a_sleep_that_the_host_clock_does_not_count_becomes_a_pause() {
        let s = SECOND;
        let mut t = Timeline::start(0, 100 * s);
        assert!(!t.advance(4 * s, 104 * s), "a clock that began earlier is no sleep");
        assert!(t.advance(4 * s + 1, 3000 * s));
        assert!(t.is_paused());
        assert_eq!(t.duration(5 * s), 4 * s);
        t.resume(5 * s);
        assert!(!t.advance(6 * s, 3002 * s));
    }

    #[test]
    fn pauses_are_cut_out_even_for_late_samples() {
        let mut t = Timeline::start(100, 100);
        assert_eq!(t.media_time(99), None);
        assert_eq!(t.media_time(150), Some(50));
        t.pause(200);
        t.pause(250); // repeated pause is a no-op
        assert!(t.is_paused());
        assert_eq!(t.duration(900), 100);
        assert_eq!(t.media_time(199), Some(99));
        assert_eq!(t.media_time(200), None);
        t.resume(1000);
        t.resume(1100);
        assert_eq!(t.media_time(999), None);
        assert_eq!(t.media_time(1000), Some(100));
        assert_eq!(t.media_time(1010), Some(110));
        assert_eq!(t.media_time(199), Some(99));
        assert_eq!(t.duration(1010), 110);
    }
}
