//! The pointer during a recording: drives click zoom, and the opt-in log `<recording>.pointer.csv`
//! beside the recording. The log keeps the unzoomed position: in pixels of the whole output picture.
//!
//! Plain CSV, one row per change, header `t_ms,event,x,y`:
//! - `t_ms` is media time in milliseconds, the clock the video timestamps use. Paused time is not
//!   counted. It continues across the numbered parts (`name (2).mp4`) of one recording.
//! - `size`: the output video size in `x` (width) and `y` (height). It comes first, and again when a
//!   restarted capture changes the size.
//! - `move`: the pointer is at `x`,`y`, in pixels of the output video after crop and scale. A pointer outside
//!   the recorded area gives values below 0 or beyond the size; they are not clamped.
//! - `left_down`, `left_up`, `right_down`, `right_up`: a button changed, at `x`,`y`. A button already held
//!   at the first sample, or changed during a pause, shows as down or up at the first sample after.
//!
//! Nothing is written while the pointer is still. Wayland gives no pointer position to a recorder, so
//! there the file holds the header and the sizes only.

use crate::{
    Result,
    frame::Rect,
    platform::{self, Source},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufWriter, Write},
    path::Path,
    time::{Duration, Instant},
};

pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;

/// A crash loses at most this much of the log (the MP4 writer syncs about every 10 s).
const FLUSH: Duration = Duration::from_secs(3);
/// How often the source position is read again: a window may move, and reading it is not free.
const REFRESH: i64 = 250_000_000;

/// Maps a desktop pixel to the output video: the offset into the captured `rect`, scaled to `size`.
pub fn to_output(x: i32, y: i32, rect: Rect, (w, h): (u32, u32)) -> (i32, i32) {
    let map = |v: i32, origin: i32, from: u32, to: u32| {
        ((v as i64 - origin as i64) * to as i64).div_euclid(from.max(1) as i64) as i32
    };
    (map(x, rect.x, rect.w, w), map(y, rect.y, rect.h, h))
}

/// Writes rows when the pointer or a button changed.
struct Log<W: Write> {
    out: W,
    last: Option<(i32, i32, u8)>,
    flushed: Instant,
}

impl<W: Write> Log<W> {
    fn new(mut out: W) -> io::Result<Self> {
        writeln!(out, "t_ms,event,x,y")?;
        Ok(Self { out, last: None, flushed: Instant::now() })
    }

    fn row(&mut self, t_ms: i64, event: &str, x: i32, y: i32) -> io::Result<()> {
        writeln!(self.out, "{t_ms},{event},{x},{y}")
    }

    fn sample(&mut self, t_ms: i64, (x, y): (i32, i32), buttons: u8) -> io::Result<()> {
        let last = self.last.replace((x, y, buttons));
        let before = last.map_or(0, |l| l.2);
        if last.is_none_or(|l| (l.0, l.1) != (x, y)) {
            self.row(t_ms, "move", x, y)?;
        }
        for (bit, down, up) in [(LEFT, "left_down", "left_up"), (RIGHT, "right_down", "right_up")] {
            match (before & bit != 0, buttons & bit != 0) {
                (false, true) => self.row(t_ms, down, x, y)?,
                (true, false) => self.row(t_ms, up, x, y)?,
                _ => {}
            }
        }
        if self.flushed.elapsed() >= FLUSH {
            self.flushed = Instant::now();
            self.out.flush()?;
        }
        Ok(())
    }
}

/// Reads the pointer of one recording, maps it onto the captured source and logs it if asked.
pub struct Pointer {
    log: Option<Log<BufWriter<File>>>,
    source: Source,
    rect: Option<Rect>,
    refreshed: i64,
}

impl Pointer {
    /// Logs to `log` when given.
    pub fn create(log: Option<&Path>, source: Source) -> Result<Self> {
        let log = log
            .map(|path| Log::new(BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?)))
            .transpose()?;
        Ok(Self { log, source, rect: None, refreshed: i64::MIN })
    }

    /// Writes to the log; a failed write ends the log, not the pointer.
    fn write(&mut self, f: impl FnOnce(&mut Log<BufWriter<File>>) -> io::Result<()>) -> Result<()> {
        match self.log.as_mut().map(f) {
            Some(Err(e)) => {
                self.log = None;
                Err(e.into())
            }
            _ => Ok(()),
        }
    }

    /// The output video has this size from `t_ms` on.
    pub fn size(&mut self, t_ms: i64, (w, h): (u32, u32)) -> Result<()> {
        self.write(|log| log.row(t_ms, "size", w as i32, h as i32))
    }

    /// Reads the pointer now and logs it; `size` is the output size. The position in output pixels and
    /// the buttons, when known; an error is the log's, after which the log stops.
    pub fn sample(&mut self, t_ms: i64, size: (u32, u32)) -> Result<Option<(i32, i32, u8)>> {
        let Some((x, y, buttons)) = platform::pointer() else { return Ok(None) };
        let now = platform::now();
        if now.saturating_sub(self.refreshed) >= REFRESH {
            self.rect = platform::source_rect(&self.source);
            self.refreshed = now;
        }
        let Some(rect) = self.rect else { return Ok(None) };
        let (x, y) = to_output(x, y, rect, size);
        self.write(|log| log.sample(t_ms, (x, y), buttons))?;
        Ok(Some((x, y, buttons)))
    }

    pub fn finish(self) -> Result<()> {
        Ok(self.log.map_or(Ok(()), |mut log| log.out.flush())?)
    }
}

/// Writes the part of a log between two times (media time, ms) to `dst`, counted from `from_ms`. The size
/// and the pointer position in force at `from_ms` come first, and a button held at the cut shows as down there.
pub fn trim(src: &Path, dst: &Path, from_ms: i64, to_ms: i64) -> io::Result<()> {
    let text = std::fs::read_to_string(src)?;
    let mut out = BufWriter::new(File::create_new(dst)?); // never overwrites
    writeln!(out, "t_ms,event,x,y")?;
    // The size and the pointer position in force at the cut come first.
    let (mut size, mut at, mut held, mut head) = (None, None, [false; 2], true);
    let start = |out: &mut BufWriter<File>, size: Option<&str>, at: Option<&str>, held: [bool; 2]| -> io::Result<()> {
        if let Some(size) = size {
            writeln!(out, "0,{size}")?;
        }
        if let Some(at) = at {
            writeln!(out, "0,move,{at}")?;
            for (button, _) in ["left", "right"].iter().zip(held).filter(|(_, down)| *down) {
                writeln!(out, "0,{button}_down,{at}")?;
            }
        }
        Ok(())
    };
    for line in text.lines().skip(1) {
        let Some((t, rest)) = line.split_once(',') else { continue };
        let Ok(t) = t.parse::<i64>() else { continue };
        if t < from_ms {
            match rest.split_once(',') {
                Some(("size", _)) => size = Some(rest),
                Some((event, xy)) => {
                    at = Some(xy);
                    if let Some((button, change)) = event.split_once('_') {
                        held[usize::from(button == "right")] = change == "down";
                    }
                }
                None => {}
            }
        } else if t <= to_ms {
            if std::mem::take(&mut head) {
                start(&mut out, size, at, held)?;
            }
            writeln!(out, "{},{rest}", t - from_ms)?;
        }
    }
    if head {
        start(&mut out, size, at, held)?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_log_starts_at_zero_with_the_size() {
        let dir = std::env::temp_dir().join(format!("opr-pointer-trim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.pointer.csv"), dir.join("b.pointer.csv"));
        std::fs::write(
            &src,
            "t_ms,event,x,y\n0,size,640,360\n10,move,1,1\n1500,move,5,6\n2500,left_down,5,6\n9000,move,9,9\n",
        )
        .unwrap();
        trim(&src, &dst, 1000, 3000).unwrap();
        let cut = std::fs::read_to_string(&dst).unwrap();
        assert_eq!(cut, "t_ms,event,x,y\n0,size,640,360\n0,move,1,1\n500,move,5,6\n1500,left_down,5,6\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_button_held_at_the_cut_starts_down() {
        let dir = std::env::temp_dir().join(format!("opr-pointer-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.pointer.csv"), dir.join("b.pointer.csv"));
        std::fs::write(
            &src,
            "t_ms,event,x,y\n0,size,640,360\n10,move,1,1\n500,left_down,2,2\n600,left_up,3,3\n1000,left_down,5,5\n1500,right_down,6,6\n3000,left_up,7,7\n3500,right_up,8,8\n",
        )
        .unwrap();
        trim(&src, &dst, 2000, 5000).unwrap();
        let cut = std::fs::read_to_string(&dst).unwrap();
        assert_eq!(
            cut,
            "t_ms,event,x,y\n0,size,640,360\n0,move,6,6\n0,left_down,6,6\n0,right_down,6,6\n1000,left_up,7,7\n1500,right_up,8,8\n"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn crop_and_scale_reach_the_output_pixels() {
        let rect = Rect { x: 100, y: 50, w: 800, h: 600 };
        assert_eq!(to_output(100, 50, rect, (400, 300)), (0, 0));
        assert_eq!(to_output(500, 350, rect, (400, 300)), (200, 150));
        assert_eq!(to_output(900, 650, rect, (400, 300)), (400, 300));
        // Outside the area: not clamped, and rounded down.
        assert_eq!(to_output(99, 40, rect, (400, 300)), (-1, -5));
        assert_eq!(to_output(1000, 650, rect, (400, 300)), (450, 300));
        // A display left of the main one has negative desktop coordinates.
        let left = Rect { x: -1920, y: 0, w: 1920, h: 1080 };
        assert_eq!(to_output(-960, 540, left, (1920, 1080)), (960, 540));
    }

    #[test]
    fn a_still_pointer_writes_nothing() {
        let mut log = Log::new(Vec::new()).unwrap();
        for t in 0..50 {
            log.sample(t * 4, (10, 20), 0).unwrap();
        }
        assert_eq!(String::from_utf8(log.out).unwrap(), "t_ms,event,x,y\n0,move,10,20\n");
    }

    #[test]
    fn moves_and_buttons_are_rows() {
        let mut log = Log::new(Vec::new()).unwrap();
        log.sample(0, (1, 2), 0).unwrap();
        log.sample(10, (1, 2), LEFT).unwrap();
        log.sample(20, (3, 4), LEFT).unwrap();
        log.sample(30, (3, 4), LEFT | RIGHT).unwrap();
        log.sample(40, (3, 4), 0).unwrap();
        let expected = "t_ms,event,x,y\n0,move,1,2\n10,left_down,1,2\n20,move,3,4\n30,right_down,3,4\n\
                        40,left_up,3,4\n40,right_up,3,4\n";
        assert_eq!(String::from_utf8(log.out).unwrap(), expected);
    }
}
