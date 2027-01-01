//! The application: owns the windows and the settings, and connects the user interface to the
//! engine. Anything that can take time runs on a worker thread and reports back to the event loop.

mod area;
mod devices;
mod h264;
mod look;
mod meter;
mod picker;
mod record;
mod result;
#[cfg(test)]
pub(crate) use result::{ONLY_AT_POINTS, typed_seconds, written};
mod stage;

use crate::{
    Field, List, MainWindow, Page, State, Toolbar,
    controller::{Controller, Done},
    files,
    hotkeys::Hotkeys,
    settings::{self, Settings, SourceKind, WindowChoice},
    shapes,
};
use opr_engine::{
    frame::Image,
    platform::{Display, Quality, Resolution, Source},
    video::VideoCodec,
};
use slint::{
    ComponentHandle, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel,
    winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    },
};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

/// The choices in the order the window shows them.
const SOURCES: [SourceKind; 3] = [SourceKind::Screen, SourceKind::Window, SourceKind::Area];
const RESOLUTIONS: [Resolution; 6] = [
    Resolution::Automatic,
    Resolution::Native,
    Resolution::P2160,
    Resolution::P1440,
    Resolution::P1080,
    Resolution::P720,
];

/// The position of a quality in the window's list; Custom is last.
fn quality_index(quality: Quality) -> i32 {
    match quality {
        Quality::Automatic => 0,
        Quality::Compact => 1,
        Quality::High => 2,
        Quality::Maximum => 3,
        Quality::Custom(_) => 4,
    }
}

fn quality_at(index: i32, strength: u8) -> Quality {
    match index {
        1 => Quality::Compact,
        2 => Quality::High,
        3 => Quality::Maximum,
        4 => Quality::Custom(strength),
        _ => Quality::Automatic,
    }
}

/// Automatic, then the bitrates the sound encoders of every platform accept.
fn audio_at(index: i32) -> Option<u32> {
    usize::try_from(index - 1).ok().and_then(|i| opr_engine::audio::BITRATES.get(i)).copied()
}

pub struct App {
    ui: MainWindow,
    toolbar: Toolbar,
    dir: PathBuf,
    settings: RefCell<Settings>,
    /// Writes the settings shortly after the last change.
    saver: Timer,
    flow: RefCell<Controller>,
    devices: RefCell<devices::Devices>,
    recording: RefCell<record::Live>,
    area: RefCell<area::Pick>,
    /// The recording on the result view.
    result: RefCell<Option<Done>>,
    /// Threads that are writing a file.
    saves: RefCell<Vec<std::thread::JoinHandle<()>>>,
    shrinking: std::sync::Arc<result::Shrinking>,
    stills: std::sync::Arc<result::Stills>,
    sketch: RefCell<look::Sketch>,
    stage: RefCell<stage::Stage>,
    picker: RefCell<picker::Picker>,
    meter: RefCell<Option<meter::Meter>>,
    hotkeys: RefCell<Option<Hotkeys>>,
    /// The key pressed last, without what Option makes of it: Option+R types ®.
    #[cfg(target_os = "macos")]
    key: RefCell<String>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs `f` with the application, on the event loop thread.
pub fn with_app(f: impl FnOnce(&Rc<App>)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&app);
    }
}

/// Lets a worker thread hand its result to the application.
pub fn on_ui(f: impl FnOnce(&Rc<App>) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

pub fn strings<S: Into<SharedString>>(items: impl IntoIterator<Item = S>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(Into::into).collect::<Vec<_>>()))
}

/// Slint wants RGBA, the engine's pictures are BGRA.
fn rgba(image: &Image) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut pixels = SharedPixelBuffer::new(image.w, image.h);
    for (out, p) in pixels.make_mut_slice().iter_mut().zip(image.data.as_chunks::<4>().0) {
        *out = Rgba8Pixel::new(p[2], p[1], p[0], p[3]);
    }
    pixels
}

pub fn run() -> Result<(), slint::PlatformError> {
    let dir = settings::config_dir();
    #[cfg(target_os = "linux")]
    opr_engine::platform::keep_portal_choice(dir.join("portal-token"));
    let app = Rc::new(App {
        ui: MainWindow::new()?,
        toolbar: Toolbar::new()?,
        settings: RefCell::new(Settings::load(&dir)),
        dir,
        saver: Timer::default(),
        flow: RefCell::new(Controller::new()),
        devices: RefCell::default(),
        recording: RefCell::default(),
        area: RefCell::default(),
        result: RefCell::default(),
        saves: RefCell::default(),
        shrinking: Default::default(),
        stills: Default::default(),
        sketch: RefCell::default(),
        stage: RefCell::default(),
        picker: RefCell::default(),
        meter: RefCell::new(None),
        hotkeys: RefCell::new(None),
        #[cfg(target_os = "macos")]
        key: RefCell::default(),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    app.start();
    let outcome = slint::run_event_loop_until_quit();
    app.wrap_up();
    APP.with(|a| a.borrow_mut().take());
    outcome
}

impl App {
    fn state(&self) -> State<'_> {
        self.ui.global::<State>()
    }

    /// Pixels in a point of the main window.
    pub fn scale(&self) -> f32 {
        self.ui.window().scale_factor()
    }

    fn start(self: &Rc<Self>) {
        self.refresh_displays();
        // Wayland: the system's dialog chooses, so the Window and Area tabs have nothing to offer.
        let portal = self.devices.borrow().displays.first().is_some_and(Display::chosen_by_system);
        self.state().set_portal(portal);
        if portal {
            self.update(|s| s.source = SourceKind::Screen);
        }
        self.push_all();
        self.wire();
        // Looking at the application again is the moment to take a fresh picture of the screen.
        let mut minimized = false;
        self.ui.window().on_winit_window_event(move |window, event| {
            // Windows sends no Occluded event: minimising and restoring show up as a resize.
            if matches!(event, slint::winit_030::winit::event::WindowEvent::Resized(_)) {
                let now = window.with_winit_window(|w| w.is_minimized()).flatten().unwrap_or(false);
                if now != std::mem::replace(&mut minimized, now) {
                    // Slint takes the new state after this callback, so look again once it has.
                    slint::Timer::single_shot(Duration::ZERO, || {
                        with_app(|app| {
                            app.sync_meter();
                            app.sync_bubble();
                        })
                    });
                }
            }
            #[cfg(target_os = "macos")]
            if let slint::winit_030::winit::event::WindowEvent::KeyboardInput { event, .. } = event {
                with_app(|app| app.key_pressed(event));
            }
            if matches!(event, slint::winit_030::winit::event::WindowEvent::Focused(true)) {
                #[cfg(target_os = "linux")]
                with_app(|app| app.make_room_for_title_bar());
                // Displays may have been unplugged or changed their resolution while we were away.
                with_app(|app| {
                    app.refresh_displays();
                    app.push_source();
                    // Back from opening the window that is to be recorded.
                    let none = app.devices.borrow().window_state() == devices::WindowState::NoneFound;
                    if app.state().get_page() == Page::Windows
                        || none && app.settings.borrow().source == SourceKind::Window
                    {
                        app.refresh(List::Windows);
                    }
                });
            }
            slint::winit_030::EventResult::Propagate
        });
        opr_engine::platform::on_quit(|| with_app(|app| app.wrap_up()));
        self.ui.window().on_close_requested(|| {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        });
        // On Wayland they would fire only while an X11 application has the focus, so there are none.
        if !portal {
            match Hotkeys::new(|action| on_ui(move |app| app.hotkey(action))) {
                Ok(hotkeys) => *self.hotkeys.borrow_mut() = Some(hotkeys),
                Err(e) => self.state().set_notice(
                    format!(
                        "The keyboard shortcuts do not work right now. Use the buttons in the OPR window instead - {e}"
                    )
                    .into(),
                ),
            }
        }
        self.apply_shortcuts();
        if portal {
            self.desktop_shortcuts();
        }
        if let Err(e) = opr_engine::platform::check_media() {
            self.notice(&format!(
                "Recording is not possible: {e}. Install the Media Feature Pack from Windows optional features."
            ));
        }
        // Ties the windows to the desktop entry, for the name and the icon in the dock.
        let _ = slint::set_xdg_app_id("dev.opr.recorder");
        let _ = self.ui.show();
        self.start_workers();
    }

    /// On Wayland winit sends the size limits before it adds its title bar, and the desktop then takes
    /// the height of the bar from the contents. Sent again now, the limits include the bar.
    #[cfg(target_os = "linux")]
    fn make_room_for_title_bar(&self) {
        use slint::winit_030::winit::dpi::LogicalSize;
        let window = self.ui.window();
        let size = slint::LogicalSize::new(
            window.size().to_logical(window.scale_factor()).width,
            self.ui.get_content_height(),
        );
        window.with_winit_window(|w| {
            let limit = Some(LogicalSize::new(size.width, size.height));
            w.set_min_inner_size(limit);
            w.set_max_inner_size(limit);
        });
        window.set_size(size);
    }

    /// Saves now; used on exit and before a recording starts.
    fn flush(&self) {
        self.saver.stop();
        if let Err(e) = self.settings.borrow().save(&self.dir) {
            self.notice(&format!("Your settings could not be saved, so they may be lost when OPR closes. Check that the disk has room - {e}"));
        }
    }

    /// Changes settings and schedules saving them.
    fn update<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> R {
        let result = f(&mut self.settings.borrow_mut());
        self.saver.start(TimerMode::SingleShot, Duration::from_millis(400), || with_app(|app| app.flush()));
        result
    }

    fn notice(&self, text: &str) {
        self.state().set_offer_h264(false);
        self.state().set_notice(text.into());
    }

    fn folder(&self) -> PathBuf {
        self.settings.borrow().folder.clone().unwrap_or_else(files::default_folder)
    }

    /// What would be recorded now; `None` if the choice is incomplete.
    fn source(&self) -> Option<Source> {
        let s = self.settings.borrow();
        let devices = self.devices.borrow();
        match s.source {
            SourceKind::Screen => devices.screen(&s.display).map(|d| Source::Display(d.id.clone())),
            SourceKind::Window => devices.windows.get(devices.window_pick).map(|w| Source::Window(w.id)),
            SourceKind::Area => s.area.as_ref().map(settings::Area::source),
        }
    }

    /// The quality, size, frame rate and sound choices.
    fn push_recording(&self, s: &Settings) {
        let st = self.state();
        st.set_quality(quality_index(s.quality));
        st.set_av1(s.codec == VideoCodec::Av1);
        if let Quality::Custom(strength) = s.quality {
            st.set_strength(f32::from(strength));
        }
        st.set_resolution(RESOLUTIONS.iter().position(|r| *r == s.resolution).unwrap_or(0) as i32);
        st.set_fps(s.fps as i32);
        st.set_audio(
            s.audio_bitrate
                .and_then(|b| opr_engine::audio::BITRATES.iter().position(|x| *x == b))
                .map_or(0, |i| i as i32 + 1),
        );
    }

    fn restore_recording_defaults(&self) {
        self.update(|s| s.restore_recording_defaults());
        let s = self.settings.borrow().clone();
        self.push_recording(&s);
    }

    /// Shows the stored settings in the window.
    fn push_all(self: &Rc<Self>) {
        let st = self.state();
        let s = self.settings.borrow().clone();
        st.set_source(s.source as i32);
        st.set_camera_on(s.camera_on);
        st.set_mic_on(s.microphone_on);
        st.set_system_on(s.system_audio);
        self.push_recording(&s);
        st.set_folder(self.folder().display().to_string().into());
        st.set_folder_short(files::short_path(&self.folder()).into());
        st.set_cursor(s.cursor);
        st.set_countdown(s.countdown);
        st.set_separate_audio(s.separate_audio);
        st.set_even_voice(s.even_voice);
        st.set_reduce_echo(s.reduce_echo);
        st.set_pointer(s.pointer);
        st.set_click_zoom(s.click_zoom);
        st.set_camera_file(s.camera_file);
        st.set_desktop_shortcuts(s.desktop_shortcuts);
        st.set_replay(s.replay);
        st.set_camera_hint(s.camera_hint);
        st.set_version(env!("CARGO_PKG_VERSION").into());
        st.set_border_colors(ModelRc::new(VecModel::from(
            BORDER_COLORS.iter().map(|c| slint::Color::from_rgb_u8(c[0], c[1], c[2])).collect::<Vec<_>>(),
        )));
        self.push_look();
        self.push_presets();
        self.push_devices();
        self.push_source();
    }

    /// The camera bubble's choices.
    fn push_look(&self) {
        let st = self.state();
        let s = self.settings.borrow();
        let l = &s.layout;
        st.set_shape(
            shapes::choice(l).and_then(|c| shapes::CHOICES.iter().position(|x| *x == c)).map_or(-1, |i| i as i32),
        );
        st.set_corner(shapes::CORNERS.iter().position(|c| *c == shapes::corner(l)).unwrap_or(0) as i32);
        st.set_mirror(l.mirror);
        st.set_border(l.border.is_some());
        st.set_border_color(BORDER_COLORS.iter().position(|c| *c == s.border_color).map_or(-1, |i| i as i32));
        st.set_shadow(l.shadow);
        st.set_zoom(l.zoom);
        st.set_pan_x(l.pan.0);
        st.set_pan_y(l.pan.1);
        st.set_camera_size(l.size);
    }

    fn push_presets(&self) {
        self.state().set_presets(strings(self.settings.borrow().presets.iter().map(|p| p.name.clone())));
    }

    fn wire(self: &Rc<Self>) {
        let st = self.state();
        let app = self.clone();
        st.on_edited(move |field| app.edited(field));
        let app = self.clone();
        st.on_list_opened(move |list| app.refresh(list));
        let app = self.clone();
        st.on_record(move || app.toggle());
        let app = self.clone();
        st.on_change_area(move || app.pick_area(false));
        let app = self.clone();
        st.on_open_folder(move || app.open_folder());
        let app = self.clone();
        st.on_choose_folder(move || app.choose_folder());
        let app = self.clone();
        st.on_restore_defaults(move || app.restore_recording_defaults());
        let app = self.clone();
        st.on_dismiss_notice(move || app.notice(""));
        let app = self.clone();
        st.on_bubble_moved(move |x, y| app.bubble_dragged((x, y)));
        let app = self.clone();
        st.on_bubble_scrolled(move |n| app.bubble_scrolled(n));
        self.wire_look();
        self.wire_picker();
        self.wire_h264();
        self.wire_result();
        self.wire_toolbar();
    }

    fn edited(self: &Rc<Self>, field: Field) {
        let st = self.state();
        match field {
            Field::Source => {
                let kind = SOURCES[st.get_source().clamp(0, 2) as usize];
                self.update(|s| s.source = kind);
                // The row with the choice of the source is under the camera's choices.
                st.set_strip_open(false);
                match kind {
                    SourceKind::Window => self.refresh(List::Windows),
                    SourceKind::Area if self.settings.borrow().area.is_none() => self.pick_area(false),
                    _ => {}
                }
                self.push_source();
            }
            Field::SourceItem => {
                let at = usize::try_from(st.get_source_current()).unwrap_or(0);
                if self.settings.borrow().source == SourceKind::Window {
                    let picked = {
                        let mut devices = self.devices.borrow_mut();
                        devices.window_pick = at;
                        devices.windows.get(at).map(|w| WindowChoice { app: w.app.clone(), title: w.title.clone() })
                    };
                    self.update(|s| s.window = picked);
                } else {
                    let id = self.devices.borrow().displays.get(at).map(|d| d.id.clone());
                    self.update(|s| s.display = id.unwrap_or_default());
                }
                self.push_source();
            }
            Field::CameraOn => self.camera_switched(st.get_camera_on()),
            Field::Camera => {
                let id = self.device_id(List::Cameras, st.get_camera());
                self.update(|s| s.camera = id);
                self.reopen_camera();
            }
            Field::MicOn => {
                self.update(|s| s.microphone_on = st.get_mic_on());
                self.sync_meter();
            }
            Field::Mic => {
                let id = self.device_id(List::Microphones, st.get_mic());
                self.update(|s| s.microphone = id);
                self.sync_meter();
            }
            Field::SystemOn => self.update(|s| s.system_audio = st.get_system_on()),
            Field::Corner => {
                let corner = shapes::CORNERS[st.get_corner().clamp(0, 3) as usize];
                self.restyle(|l| shapes::place(l, corner));
            }
            Field::Quality | Field::Strength => {
                let quality = quality_at(st.get_quality(), st.get_strength().round().clamp(0.0, 100.0) as u8);
                self.update(|s| s.quality = quality);
            }
            Field::Resolution => {
                let resolution = RESOLUTIONS[st.get_resolution().clamp(0, RESOLUTIONS.len() as i32 - 1) as usize];
                self.update(|s| s.resolution = resolution);
            }
            Field::Audio => self.update(|s| s.audio_bitrate = audio_at(st.get_audio())),
            Field::Fps => {
                let fps = u32::try_from(st.get_fps()).ok().filter(|f| settings::FRAME_RATES.contains(f)).unwrap_or(30);
                self.update(|s| s.fps = fps);
            }
            Field::Cursor => self.update(|s| s.cursor = st.get_cursor()),
            Field::SeparateAudio => self.update(|s| s.separate_audio = st.get_separate_audio()),
            Field::Codec => self.update(|s| s.codec = if st.get_av1() { VideoCodec::Av1 } else { VideoCodec::H264 }),
            Field::EvenVoice => {
                self.update(|s| s.even_voice = st.get_even_voice());
                self.sync_meter();
            }
            Field::ReduceEcho => self.update(|s| s.reduce_echo = st.get_reduce_echo()),
            Field::Pointer => self.update(|s| s.pointer = st.get_pointer()),
            Field::ClickZoom => self.update(|s| s.click_zoom = st.get_click_zoom()),
            Field::CameraFile => self.update(|s| s.camera_file = st.get_camera_file()),
            Field::DesktopShortcuts => {
                self.update(|s| s.desktop_shortcuts = st.get_desktop_shortcuts());
                self.desktop_shortcuts();
            }
            Field::Replay => self.update(|s| s.replay = st.get_replay()),
            Field::Countdown => self.update(|s| s.countdown = st.get_countdown()),
            Field::Mirror => self.restyle(|l| l.mirror = st.get_mirror()),
            Field::Border => {
                self.update(|s| s.border(st.get_border()));
                self.restyled();
            }
            Field::BorderColor => {
                let rgb = BORDER_COLORS[st.get_border_color().clamp(0, BORDER_COLORS.len() as i32 - 1) as usize];
                self.update(|s| s.border_color(rgb));
                self.restyled();
            }
            Field::Shadow => self.restyle(|l| l.shadow = st.get_shadow()),
            Field::Zoom => self.restyle(|l| l.zoom = st.get_zoom()),
            Field::Framing => self.restyle(|l| l.pan = (st.get_pan_x(), st.get_pan_y())),
            Field::CameraSize => self.restyle(|l| l.size = st.get_camera_size()),
            Field::CameraHint => self.update(|s| s.camera_hint = st.get_camera_hint()),
        }
    }

    /// Edits the camera layout and tells everything that shows it.
    fn restyle(&self, f: impl FnOnce(&mut opr_engine::camera::CameraLayout)) {
        self.update(|s| f(&mut s.layout));
        self.restyled();
    }

    fn restyled(&self) {
        let layout = self.settings.borrow().layout.clone();
        self.recording.borrow().layout.set(layout.clone());
        self.devices.borrow().preview_layout(&layout);
        self.push_look();
        self.mark_stage_dirty();
    }

    /// Listens to the microphone while it is on and the application is idle on screen.
    fn sync_meter(&self) {
        let (on, device, even) = {
            let s = self.settings.borrow();
            (s.microphone_on, s.microphone.clone(), s.even_voice)
        };
        let idle = self.flow.borrow().phase() == crate::controller::Phase::Idle
            && self.ui.window().is_visible()
            && !self.ui.window().is_minimized();
        let mut meter = self.meter.borrow_mut();
        if !(on && idle) {
            *meter = None;
            self.state().set_level(0.0);
        } else if !meter.as_ref().is_some_and(|m| m.listens_to(&device, even)) {
            // Only then: every change of the window comes through here, and opening takes the device.
            *meter = Some(meter::Meter::start(device, even));
        }
    }

    fn open_folder(&self) {
        let folder = self.folder();
        let opened =
            std::fs::create_dir_all(&folder).map_err(Into::into).and_then(|()| opr_engine::platform::open(&folder));
        if let Err(e) = opened {
            self.notice(&format!("The folder could not be opened. Choose another folder in Settings - {e}"));
        }
    }

    fn choose_folder(self: &Rc<Self>) {
        let start = self.folder();
        let _ = slint::spawn_local(async move {
            let picked =
                rfd::AsyncFileDialog::new().set_title("Save recordings to").set_directory(start).pick_folder().await;
            if let Some(dir) = picked {
                with_app(|app| {
                    app.update(|s| s.folder = Some(dir.path().to_path_buf()));
                    app.state().set_folder(dir.path().display().to_string().into());
                    app.state().set_folder_short(files::short_path(dir.path()).into());
                });
            }
        });
    }
}

/// The swatches offered for the camera border; their order is what the settings page shows.
pub(crate) const BORDER_COLORS: [[u8; 3]; 8] = [
    [255, 255, 255],
    [17, 17, 17],
    [255, 77, 79],
    [255, 159, 26],
    [255, 211, 61],
    [52, 199, 89],
    [47, 129, 247],
    [163, 113, 247],
];

/// The native handle of a window, or 0 where there is none.
fn native_id(window: &slint::Window) -> u64 {
    match HasWindowHandle::window_handle(&window.window_handle()).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
        Ok(RawWindowHandle::AppKit(h)) => h.ns_view.as_ptr() as u64,
        _ => 0,
    }
}
