//! The result view, and repairing a recording that a crash interrupted.

use super::{App, on_ui, with_app};
use crate::{Page, controller::Done, files};
use opr_engine::{mp4, platform};
use std::{fs, path::Path, rc::Rc, thread, time::Duration};

#[derive(Default)]
pub struct Shown(Option<Done>);

fn size_of(files: &[std::path::PathBuf]) -> u64 {
    files.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum()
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
            if app.on_file(platform::copy_file) {
                app.state().set_copied(true);
                slint::Timer::single_shot(Duration::from_secs(2), || with_app(|app| app.state().set_copied(false)));
            }
        });
        let app = self.clone();
        st.on_rename(move |name| app.rename(&name));
        let app = self.clone();
        st.on_delete_file(move || app.delete());
        let app = self.clone();
        st.on_new_recording(move || {
            app.result.borrow_mut().0 = None;
            app.toast("", false);
            app.state().set_page(Page::Home);
            app.back_home();
        });
    }

    fn toast(&self, text: &str, bad: bool) {
        let st = self.state();
        st.set_toast(text.into());
        st.set_toast_bad(bad);
    }

    /// Runs a file action on the first file; shows the reason if it fails.
    fn on_file(&self, action: impl FnOnce(&Path) -> opr_engine::Result<()>) -> bool {
        let Some(path) = self.result.borrow().0.as_ref().and_then(|d| d.files.first().cloned()) else { return false };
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
        let bytes = size_of(&done.files);
        let size = files::size_text(bytes);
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
        self.toast("", false);
        self.result.borrow_mut().0 = Some(done);
        st.set_page(Page::Result);
        self.sync_preview();
        self.show_main();
    }

    fn rename(&self, name: &str) {
        let Some(path) = self.result.borrow().0.as_ref().and_then(|d| d.files.first().cloned()) else { return };
        match files::rename(&path, name) {
            Ok(renamed) => {
                self.state().set_file_name(file_name(&renamed).into());
                if let Some(done) = &mut self.result.borrow_mut().0 {
                    done.files[0] = renamed;
                }
                self.toast("", false);
            }
            Err(why) => self.toast(&why, true),
        }
    }

    fn delete(self: &Rc<Self>) {
        let Some(done) = self.result.borrow_mut().0.take() else { return };
        if let Err(e) = files::delete(&done.files) {
            self.result.borrow_mut().0 = Some(done);
            return self.toast(&format!("The file could not be deleted: {e}"), true);
        }
        self.toast("", false);
        self.state().set_page(Page::Home);
        self.back_home();
    }

    /// The ready view is on screen again: picture, camera and microphone level come back.
    fn back_home(self: &Rc<Self>) {
        self.push_source();
        self.sync_bubble();
        self.sync_meter();
    }

    /// At start: finishes the recording that was running when the application died, with the files that
    /// continue it. The marker stays if that fails, so that the next start tries again.
    pub(super) fn recover(self: &Rc<Self>) {
        let Some(path) = self.settings.borrow().active.clone() else { return };
        thread::spawn(move || {
            let files = files::parts(&path);
            let repaired = files.iter().map(|f| mp4::recover(f)).collect::<opr_engine::Result<Vec<_>>>();
            on_ui(move |app| match repaired {
                // A file that was complete needed nothing, and then there is nothing to announce.
                Ok(fixed) => {
                    app.update(|s| s.active = None);
                    if fixed.contains(&true) {
                        app.show_result(Done { files, duration: None, notice: None, recovered: true });
                    }
                }
                Err(e) => app.notice(&format!("The last recording could not be repaired: {e}")),
            });
        });
    }
}
