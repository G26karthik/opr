//! The camera bubble's shape: import, freehand drawing, saved looks, and the shortcut editor.

#[cfg(target_os = "linux")]
use super::on_ui;
use super::{App, strings, with_app};
use crate::{
    Page, files,
    hotkeys::{self, ACTIONS, Action},
    settings::Preset,
    shapes::{self, CHOICES, Choice},
};
use opr_engine::camera::{CameraLayout, CameraRenderer};
use slint::SharedString;
use std::{
    fmt::Write,
    fs,
    io::Read,
    path::PathBuf,
    rc::Rc,
    sync::{Mutex, PoisonError},
};

/// Closest two points of a freehand stroke, in pixels; smaller moves are noise.
const STEP: f32 = 3.0;

#[derive(Default)]
pub struct Sketch(Vec<(f32, f32)>);

impl App {
    pub(super) fn wire_look(self: &Rc<Self>) {
        let st = self.state();
        let app = self.clone();
        st.on_pick_shape(move |i| app.pick_shape(i));
        let app = self.clone();
        st.on_stroke_start(move || app.sketch.borrow_mut().0.clear());
        let app = self.clone();
        st.on_stroke_to(move |x, y| app.stroke_to((x, y)));
        let app = self.clone();
        st.on_stroke_clear(move || {
            app.sketch.borrow_mut().0.clear();
            app.show_stroke();
        });
        let app = self.clone();
        st.on_stroke_use(move || app.use_stroke());
        let app = self.clone();
        st.on_save_preset(move |name| app.save_preset(&name));
        let app = self.clone();
        st.on_apply_preset(move |i| app.apply_preset(i));
        let app = self.clone();
        st.on_delete_preset(move |i| app.delete_preset(i));
        let app = self.clone();
        st.on_capture_shortcut(move |i, key, ctrl, alt, shift, meta| {
            app.capture_shortcut(i, &key, [ctrl, alt, shift, meta])
        });
        let app = self.clone();
        st.on_capturing(move |on| app.suspend_shortcuts(on));
    }

    fn pick_shape(self: &Rc<Self>, index: i32) {
        let Some(&choice) = usize::try_from(index).ok().and_then(|i| CHOICES.get(i)) else { return };
        match choice {
            Choice::Drawn => {
                self.sketch.borrow_mut().0.clear();
                self.show_stroke();
                self.state().set_draw_from(self.state().get_page());
                self.state().set_page(Page::Draw);
            }
            Choice::Svg => self.import("SVG shape", "svg"),
            Choice::Frame => self.import("PNG frame", "png"),
            _ => self.restyle(|l| shapes::set(l, choice)),
        }
    }

    fn import(self: &Rc<Self>, what: &'static str, extension: &'static str) {
        let _ = slint::spawn_local(async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_title(format!("Choose a {what}"))
                .add_filter(what, &[extension])
                .pick_file()
                .await;
            if let Some(file) = picked {
                with_app(|app| app.imported(file.path().to_path_buf()));
            }
        });
    }

    fn imported(&self, path: PathBuf) {
        let mut layout = self.settings.borrow().layout.clone();
        let copied = match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("svg") => fs::read_to_string(&path).map(|source| shapes::svg(&mut layout, source)).map(|()| None),
            _ => files::import(&self.dir.join("frames"), &path).and_then(|copy| {
                let mut header = [0; 24];
                fs::File::open(&copy)?.read_exact(&mut header)?;
                let (w, h) =
                    shapes::png_size(&header).ok_or_else(|| std::io::Error::other("this is not a PNG picture"))?;
                shapes::frame(&mut layout, copy.clone(), w as f32 / h as f32);
                Ok(Some(copy))
            }),
        };
        let result = copied.map_err(|e| e.to_string()).and_then(|copy| match self.adopt(layout) {
            Ok(()) => Ok(()),
            Err(why) => {
                copy.into_iter().for_each(|c| drop(fs::remove_file(c)));
                Err(why)
            }
        });
        if let Err(why) = result {
            self.notice(&format!("This file cannot be used as a camera shape: {why}"));
        }
    }

    /// Takes a new layout if the engine can draw it.
    fn adopt(&self, layout: CameraLayout) -> Result<(), String> {
        CameraRenderer::new((64, 64)).set_layout(&layout).map_err(|e| e.to_string())?;
        self.update(|s| s.layout = layout);
        self.restyled();
        Ok(())
    }

    fn stroke_to(&self, (x, y): (f32, f32)) {
        let mut sketch = self.sketch.borrow_mut();
        if sketch.0.last().is_some_and(|last| (last.0 - x).hypot(last.1 - y) < STEP) {
            return;
        }
        sketch.0.push((x, y));
        drop(sketch);
        self.show_stroke();
    }

    fn show_stroke(&self) {
        let sketch = self.sketch.borrow();
        let mut path = String::new();
        for (i, (x, y)) in sketch.0.iter().enumerate() {
            let _ = write!(path, "{}{x:.0} {y:.0} ", if i == 0 { "M" } else { "L" });
        }
        if sketch.0.len() > 2 {
            path.push('Z');
        }
        let st = self.state();
        st.set_stroke(path.into());
        st.set_stroke_ready(shapes::outline(&sketch.0).is_some());
    }

    fn use_stroke(&self) {
        let Some((outline, aspect)) = shapes::outline(&self.sketch.borrow().0) else { return };
        let mut layout = self.settings.borrow().layout.clone();
        shapes::drawn(&mut layout, outline, aspect);
        match self.adopt(layout) {
            Ok(()) => self.state().set_page(self.state().get_draw_from()),
            Err(why) => self.notice(&format!("This shape cannot be used: {why}")),
        }
    }

    fn save_preset(&self, name: &SharedString) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.update(|s| {
            let preset = Preset { name: name.clone(), layout: s.layout.clone() };
            match s.presets.iter_mut().find(|p| p.name == name) {
                Some(existing) => *existing = preset,
                None => s.presets.push(preset),
            }
        });
        self.push_presets();
    }

    fn apply_preset(&self, index: i32) {
        let Some(preset) = usize::try_from(index).ok().and_then(|i| self.settings.borrow().presets.get(i).cloned())
        else {
            return;
        };
        let mut layout = preset.layout;
        layout.visible = true;
        // A broken look (say, a frame file that was deleted) leaves the current one in place.
        if let Err(why) = self.adopt(layout) {
            self.notice(&format!("The look \"{}\" cannot be used: {why}", preset.name));
        }
    }

    fn delete_preset(&self, index: i32) {
        if let Ok(i) = usize::try_from(index) {
            self.update(|s| {
                if i < s.presets.len() {
                    s.presets.remove(i);
                }
            });
            self.push_presets();
        }
    }

    /// Returns whether the key press completed a shortcut.
    fn capture_shortcut(&self, index: i32, key: &str, [ctrl, alt, shift, meta]: [bool; 4]) -> bool {
        let Some(&action) = usize::try_from(index).ok().and_then(|i| ACTIONS.get(i)) else { return false };
        // On a Mac, Slint calls the Command key Control and the Control key Meta.
        #[cfg(target_os = "macos")]
        let (ctrl, meta, plain) = (meta, ctrl, self.key.borrow().clone());
        #[cfg(target_os = "macos")]
        let key = if plain.is_empty() { key } else { plain.as_str() };
        let Some(text) = hotkeys::chord(ctrl, alt, shift, meta, key) else { return false };
        self.update(|s| s.shortcuts.set(action, text));
        self.apply_shortcuts();
        true
    }

    #[cfg(target_os = "macos")]
    pub(super) fn key_pressed(&self, event: &slint::winit_030::winit::event::KeyEvent) {
        use slint::winit_030::winit::{keyboard::Key, platform::modifier_supplement::KeyEventExtModifierSupplement};
        *self.key.borrow_mut() = match event.key_without_modifiers() {
            Key::Character(text) => text.to_string(),
            _ => String::new(),
        };
    }

    /// While a new shortcut is typed, the old ones must not fire.
    fn suspend_shortcuts(&self, on: bool) {
        if let Some(h) = self.hotkeys.borrow_mut().as_mut() {
            h.suspend(on);
        }
        self.apply_shortcuts();
    }

    /// Wayland: once switched on, asks the desktop's portal for the shortcuts, once per run, and shows
    /// the start key it chose under the record button. Presses count only while the switch is on.
    pub(super) fn desktop_shortcuts(&self) {
        // None until asked; then the start key the desktop chose, empty for none.
        static RECORD_KEYS: Mutex<Option<String>> = Mutex::new(None);
        let on = self.settings.borrow().desktop_shortcuts;
        let mut keys = RECORD_KEYS.lock().unwrap_or_else(PoisonError::into_inner);
        if !on || keys.is_some() {
            self.state().set_hint(keys.clone().filter(|_| on).unwrap_or_default().into());
            return;
        }
        *keys = Some(String::new());
        #[cfg(target_os = "linux")]
        {
            const ASKED: [(Action, &str, &str); 3] = [
                (Action::Record, "record", "Start or stop recording"),
                (Action::Pause, "pause", "Pause or resume"),
                (Action::Camera, "camera", "Show or hide the camera"),
            ];
            let shortcuts = self.settings.borrow().shortcuts.clone();
            let ask =
                ASKED.map(|(a, id, what)| (id.to_owned(), what.to_owned(), hotkeys::xdg_trigger(shortcuts.get(a))));
            let bound = |keys: opr_engine::Result<Vec<(String, String)>>| {
                let keys = keys.map_err(|e| e.to_string());
                on_ui(move |app| match keys {
                    Ok(keys) => {
                        let record = keys.into_iter().find(|k| k.0 == "record").map(|k| k.1).unwrap_or_default();
                        *RECORD_KEYS.lock().unwrap_or_else(PoisonError::into_inner) = Some(record);
                        app.desktop_shortcuts();
                    }
                    Err(e) => app.notice(&format!(
                        "The keyboard shortcuts do not work right now. Use the buttons in the OPR window instead - {e}"
                    )),
                });
            };
            let pressed = |id: &str| {
                if let Some(&(action, ..)) = ASKED.iter().find(|a| a.1 == id) {
                    on_ui(move |app| {
                        if app.settings.borrow().desktop_shortcuts {
                            app.hotkey(action);
                        }
                    });
                }
            };
            if let Err(e) = opr_engine::platform::bind_shortcuts(ask.into(), bound, pressed) {
                self.notice(&format!(
                    "The keyboard shortcuts do not work right now. Use the buttons in the OPR window instead - {e}"
                ));
            }
        }
    }

    /// Registers the shortcuts and shows which one could not be.
    pub(super) fn apply_shortcuts(&self) {
        let shortcuts = self.settings.borrow().shortcuts.clone();
        let problems = self.hotkeys.borrow_mut().as_mut().map(|h| h.apply(&shortcuts));
        let st = self.state();
        let problems = problems.unwrap_or_default();
        st.set_shortcuts(strings(ACTIONS.map(|a| hotkeys::label(shortcuts.get(a)))));
        st.set_shortcut_problems(strings(
            ACTIONS.map(|a| problems.iter().find(|p| p.0 == a).map(|p| p.1.clone()).unwrap_or_default()),
        ));
        // A shortcut that does not work is not advertised under the button.
        let works = self.hotkeys.borrow().is_some() && !problems.iter().any(|p| p.0 == Action::Record);
        st.set_hint(if works { hotkeys::label(&shortcuts.record) } else { String::new() }.into());
    }
}
