//! The in-memory sample table of one track, about 4 bytes per sample.

#[derive(Clone, Copy)]
pub struct Sample {
    pub size: u32,
    pub dur: u32,
    pub key: bool,
}

#[derive(Default)]
pub struct Samples {
    pub sizes: Vec<u32>,
    /// Run-length coded durations: (sample count, duration).
    pub runs: Vec<(u32, u32)>,
    /// 1-based numbers of the key samples.
    pub sync: Vec<u32>,
    /// (file offset, sample count) of every run of samples that sits together in one fragment.
    pub chunks: Vec<(u64, u32)>,
    /// Sum of all durations.
    pub ticks: u64,
}

impl Samples {
    pub fn push(&mut self, s: Sample) {
        self.sizes.push(s.size);
        if s.key {
            self.sync.push(self.sizes.len() as u32);
        }
        match self.runs.last_mut() {
            Some((n, dur)) if *dur == s.dur => *n += 1,
            _ => self.runs.push((1, s.dur)),
        }
        self.ticks += u64::from(s.dur);
    }

    /// Chunk table in stsc form: (first chunk, samples per chunk), one entry per change.
    pub fn chunk_runs(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (i, &(_, n)) in self.chunks.iter().enumerate() {
            if out.last().map(|r| r.1) != Some(n) {
                out.push((i as u32 + 1, n));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_run_length_tables() {
        let mut s = Samples::default();
        for (size, dur, key) in [(10, 5, true), (11, 5, false), (12, 6, false), (13, 6, true)] {
            s.push(Sample { size, dur, key });
        }
        s.chunks = vec![(100, 2), (200, 2), (300, 1)];
        assert_eq!(s.runs, [(2, 5), (2, 6)]);
        assert_eq!(s.sync, [1, 4]);
        assert_eq!((s.ticks, s.sizes.len()), (22, 4));
        assert_eq!(s.chunk_runs(), [(1, 2), (3, 1)]);
    }
}
