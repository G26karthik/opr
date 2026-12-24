//! Displays, windows, cameras and microphones, and the camera that backs the preview bubble.

use super::{App, on_ui, strings};
use crate::{
    List,
    settings::{SourceKind, WindowChoice},
};
use opr_engine::{
    Error,
    camera::CameraLayout,
    platform::{self, Device, Display, Preview, Source, Window},
    video::Camera,
};
use std::{mem, rc::Rc, sync::Arc, thread};

#[derive(Default)]
enum Slot {
    #[default]
    Closed,
    /// Being opened on a worker thread, for this device id.
    Opening(String),
    Open(String, Arc<dyn Camera>),
}

/// Where the choice of a window to record stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    /// The list is not here yet.
    Listing,
    NoneFound,
    /// Windows are listed and the user has not picked one.
    Unchosen,
    Chosen,
}

#[derive(Default)]
pub struct Devices {
    pub displays: Vec<Display>,
    /// Why `displays` is empty.
    pub no_displays: String,
    pub windows: Vec<Window>,
    pub cameras: Vec<Device>,
    pub microphones: Vec<Device>,
    /// The index in `windows` that is chosen.
    pub window_pick: usize,
    /// `windows` has been listed at least once.
    listed: bool,
    /// The window of the last session was looked for.
    recalled: bool,
    camera: Slot,
    /// The listed device that the default camera (empty id) was opened on: the first in the list then.
    // shortcut: assumes the platform opens the first listed camera as the default (Windows and Linux do); macOS may
    // pick another, and then unplugging the first one reopens the default needlessly, with a notice.
    default_device: Option<String>,
    /// The bubble, with the source it follows.
    preview: Option<(Source, Preview)>,
}

impl Devices {
    pub fn preview_layout(&self, layout: &CameraLayout) {
        if let Some((_, preview)) = &self.preview {
            preview.set_layout(layout.clone());
        }
    }

    pub fn camera(&self) -> Option<Arc<dyn Camera>> {
        match &self.camera {
            Slot::Open(_, camera) => Some(camera.clone()),
            _ => None,
        }
    }

    /// The camera is switched on but none is open: its list or the camera itself is still on the way.
    pub fn camera_missing(&self, on: bool) -> bool {
        on && !matches!(self.camera, Slot::Open(..))
    }

    /// Whether this camera is open or on its way, so that a new list leaves it alone.
    fn has_camera(&self, id: &str) -> bool {
        match &self.camera {
            Slot::Opening(wanted) => wanted == id,
            // A chosen camera that left the list is opened again, which finds out that it is gone.
            // The default camera left alone while the device it was opened on is listed, or when that is unknown.
            Slot::Open(open, _) => {
                let wanted = if id.is_empty() { self.default_device.as_deref() } else { Some(id) };
                open == id && wanted.is_none_or(|w| self.cameras.iter().any(|d| d.id == w))
            }
            Slot::Closed => false,
        }
    }

    /// Takes the window list that was looked up and finds in it the window chosen by now. A chosen window
    /// that is gone leaves no choice (an index past the end), never another window.
    pub fn window_state(&self) -> WindowState {
        match self.windows.get(self.window_pick) {
            _ if !self.listed => WindowState::Listing,
            _ if self.windows.is_empty() => WindowState::NoneFound,
            Some(_) => WindowState::Chosen,
            None => WindowState::Unchosen,
        }
    }

    /// Takes the window list that was looked up and finds in it the window chosen by now, or the one
    /// remembered from the last session if only one has its name. Otherwise there is no choice (an index
    /// past the end): a window the user did not pick is never recorded.
    fn windows_listed(&mut self, windows: Vec<Window>, remembered: Option<&WindowChoice>) {
        let chosen = self.windows.get(self.window_pick).map(|w| w.id);
        let pick = match chosen {
            Some(id) => windows.iter().position(|w| w.id == id),
            None if !self.recalled => remembered.and_then(|r| {
                let mut same = (0..windows.len()).filter(|&i| windows[i].app == r.app && windows[i].title == r.title);
                same.next().filter(|_| same.next().is_none())
            }),
            None => None,
        };
        self.window_pick = pick.unwrap_or(windows.len());
        self.listed = true;
        self.recalled |= !windows.is_empty();
        self.windows = windows;
    }

    /// The display a screen recording takes: the chosen one, else the first.
    pub fn screen(&self, chosen: &str) -> Option<&Display> {
        self.displays.iter().find(|d| d.id == chosen).or(self.displays.first())
    }

    /// Takes the displays found now; true when a screen recording would no longer take the one it did.
    fn displays_found(&mut self, found: Vec<Display>, chosen: &str) -> bool {
        let shown = self.screen(chosen).map(|d| d.id.clone());
        self.displays = found;
        shown.is_some_and(|id| self.screen(chosen).is_none_or(|d| d.id != id))
    }
}

fn names(devices: &[Device]) -> impl Iterator<Item = String> + '_ {
    devices.iter().map(|d| d.name.clone())
}

/// The first entry of a device list is the system default, which has the empty id.
fn index_of(devices: &[Device], id: &str) -> i32 {
    devices.iter().position(|d| d.id == id && !id.is_empty()).unwrap_or(0) as i32
}

impl App {
    /// True when a screen recording would now take another display than the one shown.
    pub(super) fn refresh_displays(&self) -> bool {
        let found = platform::displays();
        let chosen = self.settings.borrow().display.clone();
        let mut devices = self.devices.borrow_mut();
        devices.no_displays = found.as_ref().err().map_or("No display was found.".into(), ToString::to_string);
        devices.displays_found(found.unwrap_or_default(), &chosen)
    }

    pub(super) fn start_workers(self: &Rc<Self>) {
        if self.settings.borrow().source == SourceKind::Window {
            self.refresh(List::Windows); // the windows of the last session are gone
        }
        self.refresh(List::Cameras);
        self.refresh(List::Microphones);
        // Probing the graphics card for an AV1 encoder takes about 0.1 s.
        thread::spawn(|| {
            let av1 = platform::av1_available();
            on_ui(move |app| app.state().set_av1_available(av1));
        });
        self.recover();
    }

    /// Looks the devices up again, off the event loop, so a slow driver never freezes the window.
    pub(super) fn refresh(self: &Rc<Self>, list: List) {
        match list {
            List::Displays => {
                self.refresh_displays();
                self.push_source();
            }
            List::Windows => {
                thread::spawn(|| {
                    let windows = platform::windows().unwrap_or_default();
                    on_ui(move |app| {
                        app.devices.borrow_mut().windows_listed(windows, app.settings.borrow().window.as_ref());
                        app.push_source();
                        app.show_windows();
                    });
                });
            }
            List::Cameras => {
                thread::spawn(|| {
                    let cameras = platform::cameras().unwrap_or_default();
                    on_ui(move |app| {
                        app.devices.borrow_mut().cameras = cameras;
                        app.push_devices();
                        let (on, id) = {
                            let s = app.settings.borrow();
                            (s.camera_on, s.camera.clone())
                        };
                        // Two opens of one device can fail as busy and switch the camera off.
                        if on && !app.devices.borrow().has_camera(&id) {
                            // A recording keeps the camera it started with; the new one is in view before the next.
                            if id.is_empty() && app.devices.borrow().camera().is_some() {
                                app.notice("The camera was disconnected. The default camera is used.");
                            }
                            app.reopen_camera();
                        }
                    });
                });
            }
            List::Microphones => {
                thread::spawn(|| {
                    let microphones = platform::microphones().unwrap_or_default();
                    on_ui(move |app| {
                        app.devices.borrow_mut().microphones = microphones;
                        app.push_devices();
                    });
                });
            }
        }
    }

    /// Shows the lists and the stored choice within each.
    pub(super) fn push_devices(&self) {
        let st = self.state();
        let s = self.settings.borrow();
        let d = self.devices.borrow();
        st.set_cameras(strings(names(&d.cameras)));
        st.set_camera(index_of(&d.cameras, &s.camera));
        st.set_microphones(strings(names(&d.microphones)));
        st.set_mic(index_of(&d.microphones, &s.microphone));
    }

    pub(super) fn device_id(&self, list: List, index: i32) -> String {
        let d = self.devices.borrow();
        let devices = if matches!(list, List::Cameras) { &d.cameras } else { &d.microphones };
        usize::try_from(index)
            .ok()
            .filter(|i| *i > 0)
            .and_then(|i| devices.get(i))
            .map(|x| x.id.clone())
            .unwrap_or_default()
    }

    pub(super) fn camera_switched(self: &Rc<Self>, on: bool) {
        self.update(|s| s.camera_on = on);
        if !on {
            self.state().set_strip_open(false);
        }
        self.reopen_camera();
    }

    /// Opens the chosen camera, or closes it when the switch is off.
    pub(super) fn reopen_camera(self: &Rc<Self>) {
        let (on, id) = {
            let s = self.settings.borrow();
            (s.camera_on, s.camera.clone())
        };
        let old = mem::replace(
            &mut self.devices.borrow_mut().camera,
            if on { Slot::Opening(id.clone()) } else { Slot::Closed },
        );
        self.sync_bubble();
        self.sync_record_wait();
        thread::spawn(move || {
            // Closing a webcam waits for its driver, 0.3 to 0.5 s, for ever if the driver hangs; and the
            // device must be free before it is opened again.
            drop(old);
            if on {
                let opened = platform::open_camera(&id);
                on_ui(move |app| app.camera_opened(id, opened));
            }
        });
    }

    fn camera_opened(self: &Rc<Self>, id: String, opened: opr_engine::Result<Arc<dyn Camera>>) {
        let current = matches!(&self.devices.borrow().camera, Slot::Opening(wanted) if *wanted == id);
        if !current {
            // The choice changed while the camera was opening. Closing it waits for the driver.
            thread::spawn(move || drop(opened));
            return;
        }
        match opened {
            Ok(camera) => {
                let mut d = self.devices.borrow_mut();
                d.default_device = if id.is_empty() { d.cameras.first().map(|c| c.id.clone()) } else { None };
                d.camera = Slot::Open(id, camera);
                drop(d);
                self.sync_bubble();
                self.sync_record_wait();
            }
            // The camera that was chosen is unplugged: the default one takes its place.
            Err(Error::DeviceLost(_)) if !id.is_empty() => {
                self.update(|s| s.camera.clear());
                self.push_devices();
                self.notice("The camera you chose is not connected. The default camera is used.");
                self.reopen_camera();
            }
            Err(e) => {
                self.devices.borrow_mut().camera = Slot::Closed;
                self.update(|s| s.camera_on = false);
                self.state().set_camera_on(false);
                self.sync_record_wait();
                self.notice(&e.to_string());
            }
        }
    }

    /// The floating bubble exists while a recording is on its way; before that the stage shows the camera.
    pub(super) fn sync_preview(self: &Rc<Self>) {
        use crate::controller::Phase;
        let active = !matches!(self.flow.borrow().phase(), Phase::Idle | Phase::Picking | Phase::Stopping);
        let camera = self.devices.borrow().camera();
        let source = self.source();
        let (Some(camera), Some(source), true) = (camera, source, active && self.settings.borrow().camera_on) else {
            self.close_preview();
            return;
        };
        if matches!(&self.devices.borrow().preview, Some((current, _)) if *current == source) {
            return;
        }
        let layout = self.settings.borrow().layout.clone();
        let followed = source.clone();
        let area = Box::new(move || platform::source_rect(&followed));
        let moved = Box::new(|layout| on_ui(move |app| app.bubble_moved(layout)));
        self.close_preview();
        match Preview::open(camera, layout, area, moved) {
            Ok(preview) => self.devices.borrow_mut().preview = Some((source, preview)),
            // No floating bubble on this system; the camera is still recorded where the stage shows it.
            Err(opr_engine::Error::Unsupported(_)) => {}
            Err(e) => self.notice(&e.to_string()),
        }
    }

    /// Closing the bubble waits for its thread, so it is done away from the event loop.
    fn close_preview(&self) {
        let old = self.devices.borrow_mut().preview.take();
        if old.is_some() {
            thread::spawn(move || drop(old));
        }
    }

    /// The user dragged or resized the floating bubble during a recording.
    fn bubble_moved(&self, moved: CameraLayout) {
        self.update(|s| (s.layout.center, s.layout.size) = (moved.center, moved.size));
        self.recording.borrow().layout.set(self.settings.borrow().layout.clone());
        self.push_look();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64) -> Window {
        Window { id, title: id.to_string(), app: "app".into() }
    }

    fn picked(d: &Devices) -> Option<u64> {
        d.windows.get(d.window_pick).map(|w| w.id)
    }

    fn choice(title: &str) -> Option<WindowChoice> {
        Some(WindowChoice { app: "app".into(), title: title.into() })
    }

    #[test]
    fn no_window_is_chosen_for_the_user() {
        let mut d = Devices::default();
        assert_eq!(d.window_state(), WindowState::Listing);
        d.windows_listed(vec![], None);
        assert_eq!(d.window_state(), WindowState::NoneFound);
        d.windows_listed(vec![window(1), window(2)], None);
        assert_eq!((picked(&d), d.window_state()), (None, WindowState::Unchosen));
    }

    #[test]
    fn the_window_picked_last_time_is_picked_again_and_no_look_alike() {
        let listed = |windows: Vec<Window>, remembered: Option<WindowChoice>| {
            let mut d = Devices::default();
            d.windows_listed(windows, remembered.as_ref());
            picked(&d)
        };
        assert_eq!(listed(vec![window(1), window(2)], choice("2")), Some(2));
        assert_eq!(listed(vec![window(1)], choice("2")), None, "it is not open");
        let other = Some(WindowChoice { app: "other".into(), title: "1".into() });
        assert_eq!(listed(vec![window(1)], other), None, "another program's window");
        let twin = Window { id: 9, ..window(1) };
        assert_eq!(listed(vec![window(1), twin], choice("1")), None, "which of the two is not known");
    }

    #[test]
    fn a_chosen_window_that_is_gone_is_never_replaced_by_another() {
        let mut d = Devices::default();
        d.windows_listed(vec![window(1), window(2)], None);
        d.window_pick = 1;
        d.windows_listed(vec![window(3), window(2)], None);
        assert_eq!(picked(&d), Some(2), "the choice follows its window");
        assert_eq!(d.window_state(), WindowState::Chosen);
        // The same name on another window is not the same window.
        let namesake = Window { id: 5, ..window(2) };
        d.windows_listed(vec![window(3), namesake.clone()], choice("2").as_ref());
        assert_eq!(picked(&d), None, "another window was chosen for the user");
        d.windows_listed(vec![window(3), namesake], choice("2").as_ref());
        assert_eq!(picked(&d), None, "the next refresh chose one after all");
    }

    #[test]
    fn a_camera_that_is_on_but_not_open_yet_is_missing() {
        // Just after launch the camera list is still on the way and nothing is opening.
        assert!(Devices::default().camera_missing(true));
        assert!(Devices { camera: Slot::Opening(String::new()), ..Default::default() }.camera_missing(true));
        assert!(!Devices::default().camera_missing(false));
        assert!(!Devices { camera: Slot::Opening(String::new()), ..Default::default() }.camera_missing(false));
    }

    #[test]
    fn a_new_camera_list_leaves_the_running_camera_alone() {
        struct Fake;
        impl Camera for Fake {
            fn latest(&self) -> Option<(u64, Arc<opr_engine::video::CameraFrame>)> {
                None
            }
        }
        let listed = vec![Device { id: "a".into(), name: "A".into() }];
        let opening = Devices { camera: Slot::Opening("a".into()), ..Default::default() };
        assert!(opening.has_camera("a"), "a second open of the same device");
        assert!(!opening.has_camera("b") && !Devices::default().has_camera(""));
        let open = |id: &str| Devices {
            camera: Slot::Open(id.into(), Arc::new(Fake)),
            cameras: listed.clone(),
            ..Default::default()
        };
        assert!(open("a").has_camera("a"));
        assert!(open("").has_camera(""), "the default one is not in the list by its empty id");
        assert!(!open("a").has_camera("b"));
        assert!(!open("gone").has_camera("gone"), "unplugged: opening it again finds that out");
        let default_on = |device: Option<&str>, listed: &[&str]| Devices {
            camera: Slot::Open(String::new(), Arc::new(Fake)),
            cameras: listed.iter().map(|&id| Device { id: id.into(), name: id.into() }).collect(),
            default_device: device.map(Into::into),
            ..Default::default()
        };
        assert!(default_on(Some("a"), &["b", "a"]).has_camera(""), "a camera plugged in later does not take over");
        assert!(!default_on(Some("a"), &["b"]).has_camera(""), "the default camera was unplugged");
        assert!(!default_on(Some("a"), &[]).has_camera(""));
        assert!(default_on(None, &["b"]).has_camera(""), "unknown device: left alone");
    }

    #[test]
    fn an_unplugged_display_is_noticed_before_another_is_recorded() {
        let display = |id: &str| Display {
            id: id.into(),
            name: id.into(),
            rect: opr_engine::frame::Rect { x: 0, y: 0, w: 640, h: 480 },
            scale: 1.0,
            primary: false,
        };
        let mut d = Devices::default();
        assert!(!d.displays_found(vec![display("a"), display("b")], "b"), "nothing was shown before");
        assert!(d.displays_found(vec![display("a")], "b"), "a would be recorded instead of b");
        assert!(!d.displays_found(vec![display("a")], "b"), "a is the one shown now");
        assert!(!d.displays_found(vec![display("c"), display("a")], "a"), "a new display changes nothing");
        assert!(d.displays_found(vec![display("a")], ""), "the default one, the first, went away");
    }
}
