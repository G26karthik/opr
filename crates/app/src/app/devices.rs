//! Displays, windows, cameras and microphones, and the camera that backs the preview bubble.

use super::{App, on_ui, strings};
use crate::{List, settings::SourceKind};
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
    Open(Arc<dyn Camera>),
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
    /// The window list is being looked up.
    listing_windows: bool,
    /// Record was pressed before that list arrived; it starts when the list does.
    record_when_listed: bool,
    camera: Slot,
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
            Slot::Open(camera) => Some(camera.clone()),
            _ => None,
        }
    }

    pub fn camera_pending(&self) -> bool {
        matches!(self.camera, Slot::Opening(_))
    }

    /// True when Record, pressed with no window to record, must wait for the list being looked up.
    pub fn defer_record(&mut self, no_window: bool) -> bool {
        self.record_when_listed = self.listing_windows && no_window;
        self.record_when_listed
    }

    /// Takes the list that was looked up; true when a Record press waits for it.
    fn windows_listed(&mut self, windows: Vec<Window>, pick: usize) -> bool {
        (self.windows, self.window_pick, self.listing_windows) = (windows, pick, false);
        mem::take(&mut self.record_when_listed)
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
    pub(super) fn refresh_displays(&self) {
        let found = platform::displays();
        let mut devices = self.devices.borrow_mut();
        devices.no_displays = found.as_ref().err().map_or("No display was found.".into(), ToString::to_string);
        devices.displays = found.unwrap_or_default();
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
                let previous = self.source();
                self.devices.borrow_mut().listing_windows = true;
                thread::spawn(move || {
                    let windows = platform::windows().unwrap_or_default();
                    on_ui(move |app| {
                        let at = match previous {
                            Some(Source::Window(id)) => windows.iter().position(|w| w.id == id),
                            _ => None,
                        };
                        let record = app.devices.borrow_mut().windows_listed(windows, at.unwrap_or(0));
                        app.push_source();
                        if record {
                            app.toggle();
                        }
                    });
                });
            }
            List::Cameras => {
                thread::spawn(|| {
                    let cameras = platform::cameras().unwrap_or_default();
                    on_ui(move |app| {
                        app.devices.borrow_mut().cameras = cameras;
                        app.push_devices();
                        if app.settings.borrow().camera_on {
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
            return; // the choice changed while the camera was opening
        }
        match opened {
            Ok(camera) => {
                self.devices.borrow_mut().camera = Slot::Open(camera);
                self.sync_bubble();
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
        self.recording.borrow().layout(&self.settings.borrow().layout);
        self.push_look();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Record pressed just after launch, before the window list has arrived, starts once it arrives.
    #[test]
    fn a_press_before_the_window_list_arrives_waits_for_it() {
        let mut d = Devices { listing_windows: true, ..Default::default() };
        assert!(d.defer_record(true), "the press is dropped");
        let window = Window { id: 7, title: "Notes".into(), app: "notes".into() };
        assert!(d.windows_listed(vec![window], 0), "the waiting press is not started");
        assert!(!d.windows_listed(Vec::new(), 0), "one press starts once");
        assert!(!d.defer_record(true), "with the list in, a press is never held");
        assert!(!Devices { listing_windows: true, ..Default::default() }.defer_record(false));
    }
}
