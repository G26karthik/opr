//! The result view, and repairing a recording that a crash interrupted.

use super::{App, on_ui, with_app};
use crate::{
    Page,
    controller::{Done, Phase},
    files,
    settings::Unfinished,
};
use opr_engine::{
    Error, Result as EngineResult,
    frame::Rect,
    mp4::{self, shrink},
    platform::{self, h264lib},
};
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

/// The smaller copy being made, if one is. One at a time.
#[derive(Default)]
pub(super) struct Shrinking {
    running: AtomicBool,
    cancel: AtomicBool,
    /// Set while something is recorded: the copy gives up its memory and encoder and starts again afterwards.
    pub(super) recording: AtomicBool,
    /// What the copy is made from.
    source: Mutex<PathBuf>,
}

impl Shrinking {
    /// Cancels and waits, at most `limit`, until the job has removed its unfinished file.
    pub(super) fn stop(&self, limit: Duration) {
        self.cancel.store(true, Relaxed);
        let begin = Instant::now();
        while self.running.load(Relaxed) && begin.elapsed() < limit {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The pictures that the cut page asks for while a handle moves. Only the newest question gets an answer.
#[derive(Default)]
pub(super) struct Stills {
    /// The file, the time in it and whether a worker is at it.
    wanted: Mutex<(Option<(PathBuf, i64)>, bool)>,
}

impl Stills {
    fn lock(&self) -> MutexGuard<'_, (Option<(PathBuf, i64)>, bool)> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the result page of a copy says about how it was made to fit.
fn copy_note(mb: i32, made: shrink::Made) -> String {
    let mut note = format!("A copy of at most {mb} MB. The recording itself is unchanged.");
    if made.scaled {
        let (w, h) = made.size;
        note += &format!(" To fit, it is {w} x {h}");
        if made.fps > 0 {
            note += &format!(" with at most {} frames a second", made.fps);
        }
        note += ".";
    }
    if made.recode_audio {
        note += " Its sound is saved at a lower rate.";
    }
    if made.qp > 36 {
        note += " Small text may be hard to read.";
    }
    note
}

fn size_of(files: &[PathBuf]) -> u64 {
    files.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum()
}

/// Whether a result that a worker finished may take the window over. A cut names the recording it was made from.
fn may_show(idle: bool, cut_of: Option<&Path>, shown: Option<&Path>) -> bool {
    idle && cut_of.is_none_or(|src| shown == Some(src))
}

fn file_name(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

impl App {
    pub(super) fn wire_result(self: &Rc<Self>) {
        let st = self.state();
        let app = self.clone();
        st.on_play(move || {
            app.on_file(platform::open);
        });
        let app = self.clone();
        st.on_show_in_folder(move || {
            app.on_file(platform::reveal);
        });
        let app = self.clone();
        st.on_copy_file(move || {
            app.copy();
        });
        let app = self.clone();
        st.on_rename(move |name| app.rename(&name));
        let app = self.clone();
        st.on_trim(move |from, to| app.trim(&from, &to));
        let app = self.clone();
        st.on_cut_at(move |at| app.show_still(at));
        st.on_clock(|s| written(s).into());
        st.on_seconds(|text, empty| typed_seconds(&text, empty));
        let app = self.clone();
        st.on_shrink(move |mb| app.shrink(mb));
        let app = self.clone();
        st.on_cancel_shrink(move || app.shrinking.cancel.store(true, Relaxed));
        let app = self.clone();
        st.on_delete_file(move || app.delete());
        let app = self.clone();
        st.on_new_recording(move || {
            app.result.take();
            app.state().set_still(Default::default());
            app.back_home();
        });
    }

    fn toast(&self, text: &str, bad: bool) {
        let st = self.state();
        st.set_toast(text.into());
        st.set_toast_bad(bad);
    }

    /// Puts every part of the recording on the clipboard, never the pointer log or camera file.
    fn copy(&self) {
        let files = self.result.borrow().as_ref().map(|d| d.files.clone()).unwrap_or_default();
        if files.is_empty() {
            return;
        }
        match platform::copy_file(&files) {
            Ok(()) => {
                self.state().set_copied(true);
                slint::Timer::single_shot(Duration::from_secs(2), || with_app(|app| app.state().set_copied(false)));
                if files.len() > 1 {
                    self.toast(&format!("Copied {} files.", files.len()), false);
                }
            }
            Err(e) => self.toast(&e.to_string(), true),
        }
    }

    fn shown_file(&self) -> Option<PathBuf> {
        self.result.borrow().as_ref()?.files.first().cloned()
    }

    /// Runs a file action on the first file; shows the reason if it fails.
    fn on_file(&self, action: impl FnOnce(&Path) -> EngineResult<()>) -> bool {
        let Some(path) = self.shown_file() else { return false };
        match action(&path) {
            Ok(()) => true,
            Err(e) => {
                self.toast(&e.to_string(), true);
                false
            }
        }
    }

    pub(super) fn show_result(self: &Rc<Self>, done: Done) {
        let st = self.state();
        st.set_copied(false);
        let size = files::size_text(size_of(&done.files));
        st.set_file_name(done.files.first().map(|p| file_name(p)).unwrap_or_default().into());
        st.set_file_info(
            done.duration.map_or(size.clone(), |d| format!("{}, {size}", files::duration_words(d))).into(),
        );
        let mut notes = Vec::new();
        if done.files.len() > 1 {
            notes.push(format!("The recording continues in {} files.", done.files.len()));
        }
        notes.extend(done.notice.clone());
        st.set_result_note(notes.join(" ").into());
        st.set_recovered(done.recovered);
        st.set_trimmable(done.files.len() == 1);
        st.set_cutting(false);
        st.set_still(Default::default());
        st.set_cut_note(Default::default());
        let length = done.files.first().and_then(|f| mp4::length(f).ok()).unwrap_or(0);
        st.set_length(length as f32 / 1e9);
        let targets = match &done.files[..] {
            [file] => shrink::offers(file),
            _ => Vec::new(),
        };
        let targets: Vec<i32> = targets.iter().map(|t| (t / 1_000_000) as i32).collect();
        st.set_smaller(Rc::new(slint::VecModel::from(targets)).into());
        self.toast("", false);
        *self.result.borrow_mut() = Some(done);
        st.set_page(Page::Result);
        self.show_still(0.0);
        self.sync_preview();
        self.show_main();
    }

    /// `may_show` for now. A recording started meanwhile would have the window in its picture.
    fn may_show_late(&self, cut_of: Option<&Path>) -> bool {
        let idle = self.flow.borrow().phase() == Phase::Idle && !self.picking();
        let shown = (self.state().get_page() == Page::Result).then(|| self.shown_file()).flatten();
        may_show(idle, cut_of, shown.as_deref())
    }

    /// Refuses to move or delete the shown files while a copy is read from them.
    fn busy_shrinking(&self) -> bool {
        let source = self.shrinking.source.lock().unwrap_or_else(PoisonError::into_inner);
        let shown = self.result.borrow().as_ref().is_some_and(|d| d.files.contains(&*source));
        let busy = shown && self.shrinking.running.load(Relaxed);
        if busy {
            self.toast("Wait for the smaller copy, or cancel it first.", true);
        }
        busy
    }

    /// Saves a copy of at most `mb` MB next to the recording, which stays as it is.
    fn shrink(&self, mb: i32) {
        let Some(src) = self.shown_file() else { return };
        let job = self.shrinking.clone();
        if job.running.swap(true, Relaxed) {
            return;
        }
        job.cancel.store(false, Relaxed);
        job.source.lock().unwrap_or_else(PoisonError::into_inner).clone_from(&src);
        let length = self.result.borrow().as_ref().and_then(|d| d.duration);
        let folder = src.parent().unwrap_or(Path::new("."));
        let out = files::unused(folder, &format!("{} ({mb} MB)", file_name(&src)), "mp4");
        self.toast("", false);
        self.state().set_shrinking(format!("Making a {mb} MB copy…").into());
        self.saving(thread::spawn(move || {
            let target = u64::try_from(mb).unwrap_or(0) * 1_000_000;
            let (made, cancelled) = loop {
                while job.recording.load(Relaxed) && !job.cancel.load(Relaxed) {
                    thread::sleep(Duration::from_millis(200));
                }
                let (mut shown, mut interrupted) = (0, false);
                let made = shrink::shrink(&src, &out, target, &mut |done| {
                    let percent = (done * 100.0) as u32;
                    if percent != shown {
                        shown = percent;
                        on_ui(move |app| {
                            app.state().set_shrinking(format!("Making a {mb} MB copy\u{2026} {percent} %").into());
                        });
                    }
                    interrupted = job.recording.load(Relaxed);
                    !interrupted && !job.cancel.load(Relaxed)
                });
                let cancelled = job.cancel.load(Relaxed);
                if made.is_ok() || cancelled || !interrupted {
                    break (made, cancelled);
                }
            };
            job.running.store(false, Relaxed);
            on_ui(move |app| {
                app.state().set_shrinking("".into());
                match made {
                    Ok(made) if app.may_show_late(Some(&src)) => {
                        let notice = Some(copy_note(mb, made));
                        let done =
                            Done { files: vec![out], aux: Vec::new(), duration: length, notice, recovered: false };
                        app.show_result(done);
                    }
                    // On disk either way.
                    Ok(_) => {}
                    Err(_) if cancelled => {}
                    Err(e) => app.toast(&format!("The smaller copy could not be made - {e}"), true),
                }
            });
        }));
    }

    fn rename(&self, name: &str) {
        if self.busy_shrinking() {
            return;
        }
        let Some((files, aux)) = self.result.borrow().as_ref().map(|d| (d.files.clone(), d.aux.clone())) else {
            return;
        };
        let old: Vec<PathBuf> = files.iter().chain(aux.iter().filter(|a| a.exists())).cloned().collect();
        match files::rename(&files, &aux, name) {
            Ok((files, aux)) => {
                let new: Vec<PathBuf> = files.iter().chain(&aux).cloned().collect();
                if !self.settings.borrow().markers().is_empty() {
                    self.update(|s| s.renamed(&old, &new));
                    self.flush();
                }
                self.state().set_file_name(files.first().map(|p| file_name(p)).unwrap_or_default().into());
                if let Some(done) = &mut *self.result.borrow_mut() {
                    (done.files, done.aux) = (files, aux);
                }
                self.toast("", false);
            }
            Err(why) => self.toast(&why, true),
        }
    }

    /// Shows what the recording shows at `at` seconds. Without a decoder for it the stage stays as it is.
    fn show_still(&self, at: f32) {
        let Some(src) = self.shown_file() else { return };
        let job = self.stills.clone();
        let mut wanted = job.lock();
        wanted.0 = Some((src, (f64::from(at) * 1e9) as i64));
        if std::mem::replace(&mut wanted.1, true) {
            return;
        }
        drop(wanted);
        thread::spawn(move || {
            loop {
                let mut wanted = job.lock();
                let Some((src, at)) = wanted.0.take() else {
                    wanted.1 = false;
                    return;
                };
                drop(wanted);
                let picture = mp4::still(&src, at).map(|image| {
                    let whole = Rect { x: 0, y: 0, w: image.w, h: image.h };
                    super::stage::shrink(&image, whole, (800, 450))
                });
                on_ui(move |app| {
                    let st = app.state();
                    match picture {
                        _ if st.get_page() != Page::Result => {}
                        Ok(pixels) => st.set_still(slint::Image::from_rgba8(pixels)),
                        // What cannot be shown cannot be cut at any moment either.
                        Err(_) => st.set_cut_note(if no_decoder() { NEEDS_OPENH264 } else { ONLY_AT_POINTS }.into()),
                    }
                });
            }
        });
    }

    /// Saves the part between two times as a new file next to the recording, which stays as it is.
    fn trim(&self, from: &str, to: &str) {
        let (t0, t1) = match cut_times(from, to) {
            Ok(times) => times,
            Err(why) => return self.toast(why, true),
        };
        let Some(src) = self.shown_file() else { return };
        let length = self.result.borrow().as_ref().and_then(|d| d.duration);
        // Only this recording's own pointer log goes with the cut, not one that merely has a matching name.
        let has_log = self.result.borrow().as_ref().is_some_and(|d| d.aux.contains(&files::pointer_log(&src)));
        let out = files::unused(src.parent().unwrap_or(Path::new(".")), &format!("{} (cut)", file_name(&src)), "mp4");
        self.toast("Cutting…", false);
        self.saving(thread::spawn(move || {
            let cut = mp4::trim(&src, &out, t0, t1);
            // The pointer log follows the start the video really has.
            let mut aux = Vec::new();
            if let (Ok((from, to)), true) = (&cut, has_log) {
                let log = files::pointer_log(&out);
                // Made with create_new, so a log written here is the cut's; on failure the cut video stands without one.
                if opr_engine::pointer::trim(&files::pointer_log(&src), &log, from / 1_000_000, to / 1_000_000).is_ok()
                {
                    aux.push(log);
                }
            }
            on_ui(move |app| match cut {
                // The cut is on disk either way.
                Ok(_) if !app.may_show_late(Some(&src)) => {}
                Ok((from, to)) => {
                    let duration = length.map(|_| Duration::from_nanos(u64::try_from(to - from).unwrap_or(0)));
                    let notice = (clock(from) != clock(t0)).then(|| {
                        let why = if no_decoder() { NEEDS_OPENH264 } else { "" };
                        format!("The cut starts at {}, the first clean point after {}. {why}", clock(from), clock(t0))
                    });
                    app.show_result(Done { files: vec![out], aux, duration, notice, recovered: false });
                }
                Err(_) if no_decoder() => app.toast(NEEDS_OPENH264, true),
                Err(e) => app.toast(&format!("The cut could not be saved. Check the times and try again - {e}"), true),
            });
        }));
    }

    fn delete(self: &Rc<Self>) {
        if self.busy_shrinking() {
            return;
        }
        let Some(done) = self.result.take() else { return };
        if let Err(e) = files::delete(&done.files, &done.aux) {
            *self.result.borrow_mut() = Some(done);
            return self.toast(&format!("The file could not be deleted: {e}"), true);
        }
        self.back_home();
    }

    /// Back to the ready view: picture, camera and microphone level come back.
    fn back_home(self: &Rc<Self>) {
        self.toast("", false);
        self.state().set_page(Page::Home);
        self.push_source();
        self.sync_bubble();
        self.sync_meter();
    }

    /// At start: finishes the recordings that were running when the application died, with the files that
    /// continue them. A marker stays while another attempt may help, for example once the disk has room.
    pub(super) fn recover(self: &Rc<Self>) {
        // Taken now: a recording begun later is not one of them.
        let markers = self.settings.borrow().markers();
        if markers.is_empty() {
            return;
        }
        thread::spawn(move || {
            for Unfinished { path, aux, files } in markers {
                let Repaired { files, aux, fixed, problem, again } =
                    repair_recording(&path, files.as_deref(), &aux, mp4::recover);
                on_ui(move |app| {
                    if !again {
                        app.update(|s| s.clear_marker(&path));
                    }
                    // A file that was complete needed nothing, and then there is nothing to announce.
                    if fixed && app.may_show_late(None) {
                        app.show_result(Done { files, aux, duration: None, notice: problem, recovered: true });
                    } else if let (false, Some(problem)) = (fixed, problem) {
                        app.notice(&problem);
                    }
                });
            }
        });
    }
}

/// Nanoseconds as "1:30" or "1:01:30", to the nearest second.
fn clock(ns: i64) -> String {
    let s = (ns.max(0) + 500_000_000) / 1_000_000_000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Linux brings no H.264 decoder of its own. Recording may not have needed the library that has one.
const NEEDS_OPENH264: &str =
    "To cut at any moment and to see it, OPR needs Cisco's OpenH264. Download it in Settings, then cut again.";

/// AV1, and H.264 that this computer cannot read.
pub(crate) const ONLY_AT_POINTS: &str = "This recording cannot be shown here and can only be cut at certain points. The cut may start \
    a little later than you ask; OPR then says where.";

fn no_decoder() -> bool {
    h264lib::applies() && !h264lib::ready()
}

/// Seconds as "1:30.25", for a time that can be edited.
pub(crate) fn written(s: f32) -> String {
    let c = (f64::from(s.max(0.0)) * 100.0).round() as u64;
    let (h, m, s, c) = (c / 360_000, c / 6000 % 60, c / 100 % 60, c % 100);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{c:02}") } else { format!("{m}:{s:02}.{c:02}") }
}

/// A time as typed in seconds, `empty` for none; what cannot be read counts as none until it is saved.
pub(crate) fn typed_seconds(text: &str, empty: f32) -> f32 {
    if text.trim().is_empty() { empty } else { seconds(text, 0).map_or(empty, |ns| ns as f32 / 1e9) }
}

/// The start and end of a cut in nanoseconds; an empty end means the end of the recording.
fn cut_times(from: &str, to: &str) -> Result<(i64, i64), &'static str> {
    match (seconds(from, 0), seconds(to, i64::MAX / 2)) {
        (Some(t0), Some(t1)) if t1 <= t0 => Err("The end of the cut must be after the start. Change the To time."),
        (Some(t0), Some(t1)) => Ok((t0, t1)),
        _ => Err("Write the times as minutes and seconds, for example 1:30."),
    }
}

/// "90", "1:30" or "1:01:30.5" in nanoseconds; empty gives `empty`.
fn seconds(text: &str, empty: i64) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(empty);
    }
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut total = 0.0;
    for part in parts {
        let v: f64 = part.trim().parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0)?;
        total = total * 60.0 + v;
    }
    Some((total * 1e9).round() as i64)
}

/// Repairs the parts of a recording and its separate camera file, which is written the same way but is not a part.
/// Only `created`, what the recording is known to have made, is its own: a file of one of its names that is not
/// there belongs to someone else and stays untouched. A marker of an older version has no such list; it names
/// the recording and, in `listed`, its pointer log and camera file.
fn repair_recording(
    path: &Path,
    created: Option<&[PathBuf]>,
    listed: &[PathBuf],
    recover: impl Fn(&Path) -> EngineResult<bool>,
) -> Repaired {
    let extras = [files::pointer_log(path), files::camera_file(path)];
    let (parts, listed) = match created {
        Some(c) => (c.iter().filter(|p| !extras.contains(p) && p.exists()).cloned().collect(), c),
        None => (files::parts(path), listed),
    };
    let own = |p: PathBuf| (listed.contains(&p) && p.exists()).then_some(p);
    let mut done = repair(parts, &recover);
    if let Some(camera) = own(files::camera_file(path)) {
        let c = repair(vec![camera], &recover);
        done.fixed |= c.fixed;
        done.again |= c.again;
        done.problem = done.problem.or(c.problem);
    }
    if done.files.first().map(PathBuf::as_path) == Some(path) {
        done.aux = extras.into_iter().filter_map(own).collect();
    }
    done
}

#[derive(Debug, PartialEq)]
struct Repaired {
    /// The files that can be played.
    files: Vec<PathBuf>,
    /// The pointer log and camera file that belong to them.
    aux: Vec<PathBuf>,
    fixed: bool,
    problem: Option<String>,
    again: bool,
}

/// One damaged file does not keep the others from being repaired.
fn repair(files: Vec<PathBuf>, recover: impl Fn(&Path) -> EngineResult<bool>) -> Repaired {
    let mut done = Repaired { files: Vec::new(), aux: Vec::new(), fixed: false, problem: None, again: false };
    for file in files {
        match recover(&file) {
            Ok(fixed) => {
                done.fixed |= fixed;
                done.files.push(file);
            }
            // The application died before the first picture.
            Err(_) if fs::metadata(&file).is_ok_and(|m| m.len() == 0) => drop(fs::remove_file(&file)),
            Err(e) => {
                done.again |= matches!(e, Error::Io(_));
                done.problem = Some(format!(
                    "{} could not be repaired. Record again, or keep this file as it is - {e}",
                    file.display()
                ));
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_times_are_read_as_seconds_minutes_or_hours() {
        let s = 1_000_000_000;
        assert_eq!(seconds("90", 0), Some(90 * s));
        assert_eq!(seconds(" 1:30 ", 0), Some(90 * s));
        assert_eq!(seconds("1:01:30.5", 0), Some(3690 * s + s / 2));
        assert_eq!(seconds("", 7), Some(7));
        for (s, text) in [(0.0, "0:00.00"), (90.25, "1:30.25"), (59.999, "1:00.00"), (3690.5, "1:01:30.50")] {
            assert_eq!(written(s), text);
            assert!((seconds(text, 0).unwrap() as f32 / 1e9 - s).abs() < 0.01);
        }
        for bad in ["1:2:3:4", "-5", "a", "1:", "inf"] {
            assert_eq!(seconds(bad, 0), None, "{bad}");
        }
    }

    #[test]
    fn a_copy_says_what_was_given_up_to_fit() {
        let made = |scaled, fps, qp| shrink::Made { bytes: 1, size: (960, 540), scaled, fps, recode_audio: scaled, qp };
        assert_eq!(copy_note(25, made(false, 0, 28)), "A copy of at most 25 MB. The recording itself is unchanged.");
        let note = copy_note(10, made(true, 10, 40));
        for said in ["960 x 540", "10 frames", "sound", "hard to read"] {
            assert!(note.contains(said), "{note}");
        }
    }

    #[test]
    fn a_result_that_comes_late_never_interrupts() {
        let (a, b) = (Path::new("a.mp4"), Path::new("b.mp4"));
        assert!(may_show(true, None, None));
        assert!(!may_show(false, None, None), "a repair that ends during a recording");
        assert!(may_show(true, Some(a), Some(a)));
        assert!(!may_show(false, Some(a), Some(a)), "a cut that ends during a recording");
        assert!(!may_show(true, Some(a), Some(b)) && !may_show(true, Some(a), None), "that page is gone");
    }

    #[test]
    fn a_cut_must_end_after_it_starts() {
        let s = 1_000_000_000;
        assert_eq!(cut_times("1:00", "2:00"), Ok((60 * s, 120 * s)));
        assert_eq!(cut_times("", "30"), Ok((0, 30 * s)));
        assert_eq!(cut_times("1:00", ""), Ok((60 * s, i64::MAX / 2)));
        for (from, to) in [("1:00", "0:30"), ("1:00", "1:00"), ("", "0"), ("90", "1:30")] {
            assert!(cut_times(from, to).unwrap_err().contains("after the start"), "{from} to {to}");
        }
        assert!(cut_times("a", "").unwrap_err().contains("minutes and seconds"));
    }

    #[test]
    fn one_damaged_file_does_not_keep_the_others_from_being_repaired() {
        let empty = std::env::temp_dir().join(format!("opr-repair-{}.mp4", std::process::id()));
        fs::write(&empty, []).unwrap();
        let files = ["good.mp4".into(), "damaged.mp4".into(), empty.clone(), "complete.mp4".into()];
        let recover = |f: &Path| match f.to_str().unwrap() {
            "good.mp4" => Ok(true),
            "complete.mp4" => Ok(false),
            _ => Err(Error::platform("recover", "no video frame was written")),
        };
        let done = repair(files.to_vec(), recover);
        assert_eq!(done.files, [PathBuf::from("good.mp4"), "complete.mp4".into()]);
        assert!(done.fixed && !done.again && done.problem.unwrap().starts_with("damaged.mp4"));
        assert!(!empty.exists());
        // A full disk may have room next time.
        let full = |_: &Path| Err(std::io::Error::from(std::io::ErrorKind::StorageFull).into());
        assert!(repair(vec!["good.mp4".into()], full).again);
    }
    #[test]
    fn the_separate_camera_file_is_repaired_with_the_recording_but_is_not_one_of_its_parts() {
        let dir = std::env::temp_dir().join(format!("opr-repair-camera-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rec.mp4");
        let camera = files::camera_file(&path);
        fs::write(&path, b"x").unwrap();
        fs::write(&camera, b"x").unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let done = repair_recording(&path, None, std::slice::from_ref(&camera), |f: &Path| {
            seen.borrow_mut().push(f.to_path_buf());
            Ok(f == camera)
        });
        assert_eq!(done.files, std::slice::from_ref(&path));
        assert!(done.fixed, "a repaired camera file counts as a repair");
        assert_eq!(*seen.borrow(), [path.clone(), camera.clone()]);
        assert_eq!(done.aux, [camera]);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The marker is written before the start, so the name in it may never have become ours.
    #[test]
    fn recovery_touches_only_the_files_the_recording_created() {
        let dir = std::env::temp_dir().join(format!("opr-repair-created-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (path, more, third) = (dir.join("rec.mp4"), dir.join("rec (2).mp4"), dir.join("rec (3).mp4"));
        for f in [&path, &more, &third] {
            fs::write(f, []).unwrap();
        }
        let damaged = |_: &Path| Err(Error::platform("recover", "not a recording of this application"));
        // Nothing was created: not even an empty file of that name is removed.
        let done = repair_recording(&path, Some(&[]), &[], damaged);
        assert_eq!((done.files, done.problem), (vec![], None));
        assert!(path.exists() && more.exists() && third.exists(), "a file OPR never made was deleted");
        // The first two parts are listed; the third only looks like one.
        let done = repair_recording(&path, Some(&[path.clone(), more.clone()]), &[], |_: &Path| Ok(true));
        assert_eq!(done.files, [path.clone(), more.clone()]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recovery_leaves_alone_the_files_the_recording_did_not_list() {
        let dir = std::env::temp_dir().join(format!("opr-repair-decoy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rec.mp4");
        let (log, camera, other) = (files::pointer_log(&path), files::camera_file(&path), dir.join("b.pointer.csv"));
        for f in [&path, &log, &camera, &other] {
            fs::write(f, b"x").unwrap();
        }
        let run = |listed: &[PathBuf]| {
            let seen = std::cell::RefCell::new(Vec::new());
            let done = repair_recording(&path, None, listed, |f: &Path| {
                seen.borrow_mut().push(f.to_path_buf());
                Ok(true)
            });
            (seen.into_inner(), done.aux)
        };
        // Another program's files, or a marker written by an older version, which lists nothing.
        assert_eq!(run(&[]), (vec![path.clone()], vec![]));
        // A stale list from another recording.
        assert_eq!(run(std::slice::from_ref(&other)), (vec![path.clone()], vec![]));
        assert_eq!(run(std::slice::from_ref(&log)), (vec![path.clone()], vec![log.clone()]));
        fs::remove_dir_all(&dir).unwrap();
    }
}
