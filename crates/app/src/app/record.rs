//! Starting, running and ending a recording: performs the effects of the state machine.

use super::{App, devices::WindowState, meter, native_id, on_ui, with_app};
use crate::{
    List, Page,
    controller::{COUNTDOWN, Done, Effect, Event, Phase},
    files,
    hotkeys::Action,
    settings::{Settings, SourceKind},
};
use opr_engine::{
    Result as EngineResult,
    frame::Rect,
    platform::{self, Source, VideoRequest, h264lib},
    session::{Config, LiveLayout, PointerUse, Recorder, Recording},
    video::{Camera, VideoCodec},
};
use slint::{
    CloseRequestResponse, ComponentHandle, PhysicalPosition, Timer, TimerMode, winit_030::WinitWindowAccessor,
};
use std::{
    mem,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How long leaving waits for files being written: a disk that hangs must not keep the application open for ever.
const SAVE_LIMIT: Duration = Duration::from_secs(60);

/// Waits for the threads that write files. One still busy after `limit` is left to die with the application.
fn finish_saves(saves: Vec<JoinHandle<()>>, limit: Duration) {
    let begin = Instant::now();
    while !saves.iter().all(JoinHandle::is_finished) && begin.elapsed() < limit {
        thread::sleep(Duration::from_millis(10));
    }
}

/// The message for a recording that left no file, with the recorder's reason if it gave one.
fn nothing_recorded(why: Option<String>) -> String {
    why.map_or_else(|| "Nothing was recorded.".into(), |why| format!("Nothing was recorded. {why}"))
}

/// `id`, or the default microphone (the empty id) if the chosen one is not connected any more.
fn present(id: &str) -> &str {
    let gone = !id.is_empty() && platform::microphones().is_ok_and(|list| list.iter().all(|d| d.id != id));
    if gone { "" } else { id }
}

/// What the screen is captured with: the settings as the window saved them.
fn video_request(s: &Settings, source: Source) -> VideoRequest {
    VideoRequest {
        source,
        quality: s.quality,
        codec: codec(s.codec, platform::av1_available),
        resolution: s.resolution,
        fps: s.fps,
        cursor: s.cursor,
        software: false,
    }
}

/// The chosen codec may have gone with a driver or a graphics card; H.264 always works.
fn codec(chosen: VideoCodec, av1_available: impl FnOnce() -> bool) -> VideoCodec {
    if chosen == VideoCodec::Av1 && !av1_available() { VideoCodec::H264 } else { chosen }
}

fn config(
    s: Settings,
    request: VideoRequest,
    output: PathBuf,
    camera: Option<Arc<dyn Camera>>,
    countdown: bool,
    microphone: String,
    cancel: Arc<AtomicBool>,
) -> Config {
    let (even, reduce_echo) = (s.even_voice, s.reduce_echo);
    let pointer = (s.pointer || s.click_zoom).then(|| PointerUse {
        source: request.source.clone(),
        log: s.pointer,
        zoom: s.click_zoom,
    });
    Config {
        output,
        fps: s.fps,
        quality: s.quality,
        audio_bitrate: s.audio_bitrate,
        countdown: if countdown { Duration::from_secs(u64::from(COUNTDOWN)) } else { Duration::ZERO },
        video: Box::new(move || platform::open_video(&request)),
        camera,
        layout: s.layout.into(),
        microphone: s.microphone_on.then(|| {
            Box::new(move || super::meter::open(&microphone, even, reduce_echo)) as opr_engine::session::OpenAudio
        }),
        system_audio: s.system_audio.then(|| Box::new(platform::open_system_audio) as opr_engine::session::OpenAudio),
        aac: Box::new(platform::aac_encoder),
        separate_audio: s.separate_audio,
        replay: if s.replay { REPLAY } else { Duration::ZERO },
        pointer,
        camera_file: s.camera_file,
        cancel,
    }
}

const CAMERA_STARTING: &str = "The camera is still starting. Try again in a moment.";

/// How much of the recording the replay buffer keeps.
const REPLAY: Duration = Duration::from_secs(30);

/// How often the recorder is asked for its status.
const POLL: Duration = Duration::from_millis(220);
/// The toolbar's size in logical pixels, with room for its warning, and its distance from the screen edge.
const TOOLBAR: (f32, f32) = (340.0, 80.0);
const EDGE: f32 = 24.0;

#[derive(Default)]
pub struct Live {
    recorder: Option<Recorder>,
    /// winit rewrites the window style whenever its flags change, so the tool-window style is applied after the show settles.
    float: Timer,
    /// Numbers the opening of the recorder, so that one abandoned by the user can be told from the current one.
    start_id: u64,
    /// Ends that opening, however long a device takes to answer.
    cancel: Arc<AtomicBool>,
    /// The camera in that recording, from before it begins.
    pub layout: LiveLayout,
    /// The recorder's warning at the last poll.
    warning: Option<String>,
    /// The warning the user closed, so that the same text does not return.
    dismissed: Option<String>,
    poll: Timer,
    countdown: Timer,
}

impl App {
    pub(super) fn wire_toolbar(self: &Rc<Self>) {
        let t = &self.toolbar;
        let app = self.clone();
        t.on_pause(move || app.dispatch(Event::Pause));
        let app = self.clone();
        t.on_stop(move || app.dispatch(Event::Toggle { needs_area: false, countdown: false }));
        let app = self.clone();
        t.on_cancel(move || app.dispatch(Event::Cancel));
        let app = self.clone();
        t.on_mute(move || app.toggle_mute());
        let app = self.clone();
        t.on_camera(move || app.toggle_camera());
        let app = self.clone();
        t.on_dismiss(move || {
            let warning = app.toolbar.get_warning().to_string();
            app.recording.borrow_mut().dismissed = Some(warning);
            app.toolbar.set_warning("".into());
        });
        // Alt+F4 on the toolbar does what its button does: a recording is finished, never dropped.
        let app = self.clone();
        t.window().on_close_requested(move || {
            let (stop, cancel) = (Event::Toggle { needs_area: false, countdown: false }, Event::Cancel);
            app.dispatch(if app.toolbar.get_mode() == 2 { stop } else { cancel });
            CloseRequestResponse::KeepWindowShown
        });
        let app = self.clone();
        t.on_moved(move |dx, dy| {
            let window = app.toolbar.window();
            let (at, scale) = (window.position(), window.scale_factor());
            window.set_position(PhysicalPosition::new(at.x + (dx * scale) as i32, at.y + (dy * scale) as i32));
        });
    }

    /// The Record button or its shortcut.
    pub(super) fn toggle(self: &Rc<Self>) {
        let phase = self.flow.borrow().phase();
        if phase == Phase::Picking || self.picking() {
            return self.finish_pick(false);
        }
        let (needs_area, countdown) = {
            let s = self.settings.borrow();
            (s.source == SourceKind::Area && s.area.is_none(), s.countdown)
        };
        if phase == Phase::Idle {
            // Displays come and go; what is recorded must be what is connected now, and what was shown.
            if self.refresh_displays() && self.settings.borrow().source == SourceKind::Screen {
                self.push_source();
                if !self.devices.borrow().displays.is_empty() {
                    let gone =
                        "The display you chose is not connected any more. Check the screen choice, then press Record.";
                    self.notice(gone);
                    return;
                }
            }
            if self.settings.borrow().source == SourceKind::Window && !self.window_ready() {
                return;
            }
            // By the shortcut, with the picker open: its pictures are not kept through a recording.
            if self.state().get_page() == Page::Windows {
                self.state().set_page(Page::Home);
            }
            if let Some(problem) = self.cannot_start(needs_area) {
                self.notice(&problem);
                return;
            }
        }
        self.dispatch(Event::Toggle { needs_area, countdown });
    }

    /// Whether there is a window to record; if not, shows what is still to be done. Nothing starts later
    /// by itself: the user has not seen which window it would be.
    fn window_ready(self: &Rc<Self>) -> bool {
        let state = self.devices.borrow().window_state();
        match state {
            WindowState::Chosen => return true,
            // The Record button says that the list is on its way.
            WindowState::Listing => self.reveal(),
            WindowState::NoneFound => {
                self.reveal();
                self.notice("No open window was found. Open one, then press Record.");
                self.refresh(List::Windows);
            }
            WindowState::Unchosen => {
                self.reveal();
                self.notice("");
                self.open_picker();
            }
        }
        false
    }

    /// Brings the main window up: the shortcut may be pressed while it is minimised or behind others.
    fn reveal(&self) {
        self.ui.window().set_minimized(false);
        self.ui.window().with_winit_window(|w| w.focus_window());
    }

    fn cannot_start(&self, needs_area: bool) -> Option<String> {
        if self.devices.borrow().displays.is_empty() {
            return Some(self.devices.borrow().no_displays.clone());
        }
        // With no area yet, the selector comes first.
        if needs_area {
            return None;
        }
        let on = self.settings.borrow().camera_on;
        self.devices.borrow().camera_missing(on).then(|| CAMERA_STARTING.into())
    }

    pub(super) fn hotkey(self: &Rc<Self>, action: Action) {
        match action {
            Action::Record => self.toggle(),
            Action::Pause => self.dispatch(Event::Pause),
            Action::Camera => self.toggle_camera(),
            Action::Replay => self.save_replay(),
        }
    }

    /// Saves the buffered seconds next to the recordings; the recording goes on. The snapshot is taken here,
    /// the file is written on another thread.
    fn save_replay(self: &Rc<Self>) {
        let clip = match self.recording.borrow().recorder.as_ref().map(Recorder::replay_clip) {
            Some(Ok(clip)) => clip,
            Some(Err(e)) => return self.toolbar.set_warning(format!("{e}").into()),
            None => return,
        };
        let stem = files::stem(files::now()).replacen("Recording", "Replay", 1);
        let path = files::unused(&self.folder(), &stem, "mp4");
        self.saving(thread::spawn(move || {
            let text = match clip.save(&path) {
                Ok(()) => format!("Saved the last {} seconds as {}.", REPLAY.as_secs(), files::short_path(&path)),
                Err(e) => format!("The replay could not be saved: {e}"),
            };
            on_ui(move |app| app.toolbar.set_warning(text.into()));
        }));
    }

    /// Remembers a thread that writes a file, so that leaving waits for it.
    pub(super) fn saving(&self, thread: JoinHandle<()>) {
        let mut saves = self.saves.borrow_mut();
        saves.retain(|t| !t.is_finished());
        saves.push(thread);
    }

    pub(super) fn dispatch(self: &Rc<Self>, event: Event) {
        let effects = self.flow.borrow_mut().on(event);
        for effect in effects {
            self.perform(effect);
        }
        self.shrinking.recording.store(self.flow.borrow().phase() != Phase::Idle, Relaxed);
        self.sync_preview();
        self.sync_bubble();
        self.sync_meter();
    }

    fn perform(self: &Rc<Self>, effect: Effect) {
        match effect {
            Effect::PickArea => self.pick_area(true),
            Effect::Countdown(n) => {
                self.hide_main();
                self.show_toolbar(0, "Recording starts soon");
                self.toolbar.set_count(i32::from(n));
                if n == COUNTDOWN {
                    self.recording.borrow().countdown.start(TimerMode::Repeated, Duration::from_secs(1), || {
                        with_app(|app| app.dispatch(Event::Second));
                    });
                }
            }
            Effect::Waiting => {
                self.recording.borrow().countdown.stop();
                self.toolbar.set_mode(1);
                self.toolbar.set_status("Starting\u{2026}".into());
                let fits = self.place_toolbar(1);
                self.toolbar.window().set_minimized(!fits);
            }
            Effect::Start(countdown) => self.begin(countdown),
            Effect::Abort => {
                let mut live = self.recording.borrow_mut();
                live.countdown.stop();
                live.start_id += 1;
                live.cancel.store(true, Relaxed);
                drop(live);
                self.toolbar.hide().ok();
                self.show_main();
            }
            Effect::Pause(paused) => {
                if let Some(recorder) = &self.recording.borrow().recorder {
                    if paused { recorder.pause() } else { recorder.resume() }
                }
                self.toolbar.set_paused(paused);
            }
            Effect::Stop => self.end(),
            Effect::Failed(why) => {
                self.recording.borrow().poll.stop();
                self.recording.borrow().countdown.stop();
                self.toolbar.hide().ok();
                self.show_main();
                self.notice(&why);
            }
            Effect::Finished(done) => {
                self.toolbar.hide().ok();
                self.show_result(done);
            }
        }
    }

    pub(super) fn hide_main(&self) {
        let _ = self.ui.hide();
    }

    pub(super) fn show_main(self: &Rc<Self>) {
        let _ = self.ui.show();
        self.push_source();
        self.sync_bubble();
        self.sync_meter();
    }

    /// Shows the toolbar as a tool window the recording never contains.
    fn show_toolbar(&self, mode: i32, status: &str) {
        let t = &self.toolbar;
        t.set_mode(mode);
        t.set_status(status.into());
        t.set_warning("".into());
        let fits = self.place_toolbar(mode);
        let _ = t.show();
        t.window().set_minimized(!fits);
        self.recording.borrow().float.start(TimerMode::SingleShot, Duration::from_millis(60), move || {
            with_app(|app| {
                app.float_toolbar();
                // KDE ignores the request of a window that has not appeared yet, and Slint does not repeat it.
                if !fits {
                    app.toolbar.window().with_winit_window(|w| w.set_minimized(true));
                }
            });
        });
    }

    /// Puts the toolbar at the top of a display. Where windows cannot be hidden from the recording
    /// (X11, Wayland), it goes to the top or bottom of a display outside the recorded area once the
    /// recording is due. `false` when there is no such place: the toolbar then has to be minimised and
    /// the shortcut stops the recording.
    fn place_toolbar(&self, mode: i32) -> bool {
        let t = &self.toolbar;
        let avoid = !platform::can_hide_windows() && mode != 0;
        let recorded = self.source().and_then(|s| platform::source_rect(&s));
        let free = |spot: Rect| !avoid || recorded.is_some_and(|r| r.intersect(spot).is_none());
        let devices = self.devices.borrow();
        let spots = devices.displays.iter().filter(|d| !d.chosen_by_system()).flat_map(|d| {
            let (w, h) = ((TOOLBAR.0 * d.scale) as u32, (TOOLBAR.1 * d.scale) as u32);
            let (x, edge) = (d.rect.x + (d.rect.w.saturating_sub(w) / 2) as i32, (EDGE * d.scale) as i32);
            [d.rect.y + edge, d.rect.y + d.rect.h as i32 - h as i32 - edge].map(|y| Rect { x, y, w, h })
        });
        let spot = spots.into_iter().find(|s| free(*s));
        drop(devices);
        if let Some(spot) = spot {
            t.window().set_position(PhysicalPosition::new(spot.x, spot.y));
        }
        !avoid || spot.is_some()
    }

    fn float_toolbar(&self) {
        let _ = platform::float_window(native_id(self.toolbar.window()));
    }

    /// Opens the recorder on a worker thread. The engine waits out the countdown itself, so that the
    /// devices, the hardware encoder above all, open while the number is shown.
    fn begin(self: &Rc<Self>, countdown: bool) {
        if !countdown {
            self.hide_main();
            self.show_toolbar(1, "Starting\u{2026}");
        }
        self.state().set_strip_open(false);
        // Hiding the camera is a moment in one recording, not a setting for the next.
        self.update(|s| s.layout.visible = true);
        let (s, source, camera) = {
            let s = self.settings.borrow();
            let camera = s.camera_on.then(|| self.devices.borrow().camera()).flatten();
            (s.clone(), self.source(), camera)
        };
        // The area selector and the countdown come here without the checks of the Record button.
        if s.camera_on && camera.is_none() {
            return self.dispatch(Event::Started(Err(CAMERA_STARTING.into())));
        }
        let Some(source) = source else {
            return self.dispatch(Event::Started(Err("The recorded window or display is no longer available.".into())));
        };
        let output = match files::new_recording(&self.folder()) {
            Ok(path) => path,
            Err(e) => {
                let folder = self.folder().display().to_string();
                return self.dispatch(Event::Started(Err(format!(
                    "The folder {folder} cannot be used ({e}). Choose another folder in Settings."
                ))));
            }
        };
        // Written before the recording starts, so that even a crash leaves a way to repair the file. It lists
        // no file yet: each is added once the engine has created it (`mark`).
        self.update(|s| s.begin_marker(output.clone()));
        self.flush();
        self.toolbar.set_muted(false);
        self.toolbar.set_level(0.0);
        self.toolbar.set_has_microphone(s.microphone_on);
        self.toolbar.set_has_camera(camera.is_some());
        self.toolbar.set_camera_shown(true);
        let (id, cancel, layout) = {
            let mut live = self.recording.borrow_mut();
            live.start_id += 1;
            live.cancel = Arc::default();
            live.layout = s.layout.clone().into();
            (live.start_id, live.cancel.clone(), live.layout.clone())
        };
        let marker = output.clone();
        thread::spawn(move || {
            // A microphone unplugged since the list was read is replaced by the default one, and the user is told.
            let microphone = present(&s.microphone).to_owned();
            let replaced = s.microphone_on && microphone != s.microphone;
            let request = video_request(&s, source);
            let config = Config { layout, ..config(s, request, output, camera, countdown, microphone, cancel) };
            let started = Recorder::start(config);
            on_ui(move |app| app.started(id, &marker, replaced, started));
        });
    }

    fn started(self: &Rc<Self>, id: u64, output: &Path, replaced: bool, started: EngineResult<Recorder>) {
        if id != self.recording.borrow().start_id {
            return self.discard(output, started);
        }
        self.recording.borrow().countdown.stop();
        match started {
            Ok(recorder) => {
                self.mark(recorder.created());
                let mut live = self.recording.borrow_mut();
                live.recorder = Some(recorder);
                (live.warning, live.dismissed) = (None, None);
                live.poll.start(TimerMode::Repeated, POLL, || with_app(|app| app.poll()));
                drop(live);
                self.show_time(Duration::ZERO);
                self.toolbar.set_mode(2);
                if replaced {
                    self.update(|s| s.microphone.clear());
                    self.push_devices();
                    self.toolbar
                        .set_warning("The microphone you chose is not connected. The default one records.".into());
                }
                self.dispatch(Event::Started(Ok(())));
            }
            Err(e) => {
                self.clear_marker();
                self.flush();
                let missing = matches!(e, opr_engine::Error::NoEncoder);
                self.dispatch(Event::Started(Err(e.to_string())));
                // After the notice, which clears the offer.
                self.state().set_offer_h264(missing && h264lib::applies());
            }
        }
    }

    /// The user gave up while the recorder was opening: finish what the engine began and delete it.
    fn discard(&self, output: &Path, started: EngineResult<Recorder>) {
        // A newer recording may have registered its own file by now.
        self.update(|s| s.clear_marker(output));
        self.flush();
        if let Ok(recorder) = started {
            thread::spawn(move || {
                if let Ok(Recording { files, aux, .. }) = recorder.stop() {
                    for file in files.into_iter().chain(aux) {
                        let _ = std::fs::remove_file(file);
                    }
                }
            });
        }
    }

    /// Lists the files the recording has created in the marker, on disk as soon as there is a new one.
    fn mark(&self, created: Vec<PathBuf>) {
        if self.settings.borrow().active_files.as_ref() != Some(&created) {
            self.update(|s| s.active_files = Some(created));
            self.flush();
        }
    }

    /// The recording under way leaves nothing to repair; earlier ones keep their markers.
    fn clear_marker(&self) {
        self.update(|s| {
            if let Some(path) = s.active.clone() {
                s.clear_marker(&path);
            }
        });
    }

    fn poll(self: &Rc<Self>) {
        let now = self.recording.borrow().recorder.as_ref().map(|r| (r.status(), r.created()));
        let Some((status, created)) = now else { return };
        self.mark(created);
        self.float_toolbar();
        self.show_time(status.duration);
        self.toolbar.set_paused(status.paused);
        if status.paused && self.flow.borrow().phase() == (Phase::Recording { paused: false }) {
            self.dispatch(Event::SelfPaused);
        }
        if !status.backend.is_empty() {
            let camera = Some(status.camera_backend).filter(|c| !c.is_empty());
            let text = camera.map_or(status.backend.clone(), |c| format!("{}; camera file: {c}", status.backend));
            self.state().set_encoder(text.into());
        }
        self.toolbar.set_level(meter::smooth(self.toolbar.get_level(), status.level));
        let (before, dismissed) = {
            let mut live = self.recording.borrow_mut();
            if status.warning.is_none() {
                live.dismissed = None; // it may come again
            }
            (mem::replace(&mut live.warning, status.warning.clone()), live.dismissed.clone())
        };
        match status.warning {
            Some(warning) if dismissed.as_ref() != Some(&warning) => self.toolbar.set_warning(warning.into()),
            // The engine took it back; a message of the application's own stays.
            None if before.is_some_and(|w| w == self.toolbar.get_warning().as_str()) => {
                self.toolbar.set_warning("".into());
            }
            _ => {}
        }
        if status.finished {
            self.dispatch(Event::Ended);
        }
    }

    /// Finishes the file on a worker thread.
    fn end(self: &Rc<Self>) {
        let recorder = {
            let mut live = self.recording.borrow_mut();
            live.poll.stop();
            live.recorder.take()
        };
        let Some(recorder) = recorder else { return };
        let duration = recorder.status().duration;
        self.mark(recorder.created());
        self.toolbar.set_mode(1);
        self.toolbar.set_status("Saving\u{2026}".into());
        self.saving(thread::spawn(move || {
            let stopped = recorder.stop();
            on_ui(move |app| app.stopped(stopped, duration));
        }));
    }

    fn stopped(self: &Rc<Self>, stopped: EngineResult<Recording>, duration: Duration) {
        // After a failure the file stays registered, so the next start repairs it.
        if stopped.as_ref().is_ok_and(|r| !r.unfinished) {
            self.clear_marker();
            self.flush();
        }
        let result = match stopped {
            Ok(Recording { files, aux, warning, .. }) if files.is_empty() => {
                // A pointer log without a video is of no use to anyone.
                drop(files::delete(&[], &aux));
                Err(nothing_recorded(warning))
            }
            Ok(Recording { files, aux, warning, .. }) => {
                Ok(Done { files, aux, duration: Some(duration), notice: warning, recovered: false })
            }
            Err(e) => Err(format!(
                "The recording could not be saved. The file may still be in your recordings folder, and OPR tries to repair it the next time it starts - {e}"
            )),
        };
        self.dispatch(Event::Stopped(result));
    }

    /// Leaving the application while a recording runs finishes its file first.
    pub(super) fn wrap_up(&self) {
        let recorder = self.recording.borrow_mut().recorder.take();
        if let Some(recorder) = recorder
            && recorder.stop().is_ok_and(|r| !r.unfinished)
        {
            self.clear_marker();
        }
        // A smaller copy can take minutes and can be made again: it is given up, without leaving a part of it.
        self.shrinking.stop(Duration::from_secs(5));
        // A cut, a replay or a stop that is still being written.
        finish_saves(self.saves.take(), SAVE_LIMIT);
        self.flush();
    }

    /// The timer is a row of fixed-width digits, so that it does not shake while it counts.
    fn show_time(&self, elapsed: Duration) {
        let text = files::duration_text(elapsed);
        self.toolbar.set_time(super::strings(text.chars().map(String::from)));
        self.toolbar.set_time_label(text.into());
    }

    fn toggle_mute(&self) {
        let muted = !self.toolbar.get_muted();
        if let Some(recorder) = &self.recording.borrow().recorder {
            recorder.mute_microphone(muted);
        }
        self.toolbar.set_muted(muted);
    }

    /// Shows or hides the camera in the picture; the bubble follows.
    pub(super) fn toggle_camera(&self) {
        if !self.settings.borrow().camera_on {
            return;
        }
        let shown = !self.settings.borrow().layout.visible;
        self.restyle(|l| l.visible = shown);
        self.toolbar.set_camera_shown(shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{RESOLUTIONS, audio_at, quality_at},
        settings::FRAME_RATES,
    };

    #[test]
    fn leaving_waits_for_files_being_written_but_not_for_ever() {
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let save = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            flag.store(true, Relaxed);
        });
        finish_saves(vec![save], Duration::from_secs(30));
        assert!(done.load(Relaxed));

        let (_keep, hang) = std::sync::mpsc::channel::<()>();
        let stuck = thread::spawn(move || {
            let _ = hang.recv();
        });
        let begin = Instant::now();
        finish_saves(vec![stuck], Duration::from_millis(100));
        assert!(begin.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_empty_recording_keeps_the_reason() {
        assert_eq!(nothing_recorded(None), "Nothing was recorded.");
        assert_eq!(nothing_recorded(Some("The disk is full.".into())), "Nothing was recorded. The disk is full.");
    }

    /// The AV1 probe can take a while after launch; an H.264 recording must not wait for it.
    #[test]
    fn h264_does_not_wait_for_the_av1_probe() {
        assert_eq!(codec(VideoCodec::H264, || panic!("probed AV1 for an H.264 recording")), VideoCodec::H264);
        assert_eq!(codec(VideoCodec::Av1, || false), VideoCodec::H264);
        assert_eq!(codec(VideoCodec::Av1, || true), VideoCodec::Av1);
    }

    /// Every choice the window offers, saved and read back, reaches the engine as it was picked.
    #[test]
    fn what_the_window_saves_reaches_the_engine_unchanged() {
        let dir = std::env::temp_dir().join(format!("opr-record-options-{}", std::process::id()));
        for (quality, strength) in [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (4, 37), (4, 100)] {
            for resolution in RESOLUTIONS {
                for fps in FRAME_RATES {
                    for audio in 0..=opr_engine::audio::BITRATES.len() as i32 {
                        let picked = Settings {
                            quality: quality_at(quality, strength),
                            resolution,
                            fps,
                            audio_bitrate: audio_at(audio),
                            cursor: fps == 60,
                            ..Default::default()
                        };
                        picked.save(&dir).unwrap();
                        let s = Settings::load(&dir);
                        let request = video_request(&s, Source::Display("d".into()));
                        assert_eq!(
                            (request.quality, request.resolution, request.fps, request.cursor),
                            (picked.quality, resolution, fps, picked.cursor)
                        );
                        let config = config(s, request, "a.mp4".into(), None, false, String::new(), Arc::default());
                        assert_eq!(
                            (config.quality, config.fps, config.audio_bitrate),
                            (picked.quality, fps, picked.audio_bitrate)
                        );
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
