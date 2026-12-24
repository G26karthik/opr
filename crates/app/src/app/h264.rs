//! Linux: the H.264 encoder that OPR loads at run time (Cisco's OpenH264), what Settings shows about it,
//! and the download that the user asks for. Elsewhere `applies()` is false and nothing here shows.

use super::{App, on_ui};
use opr_engine::platform::h264lib;
use std::{rc::Rc, thread};

impl App {
    pub(super) fn wire_h264(self: &Rc<Self>) {
        let st = self.state();
        let app = self.clone();
        st.on_download_h264(move || app.download_h264());
        let app = self.clone();
        st.on_h264_toggled(move || {
            if let Err(e) = h264lib::set_enabled(app.state().get_h264_on()) {
                app.notice(&format!("The setting could not be saved. Try again - {e}"));
            }
            app.push_h264();
        });
        self.push_h264();
    }

    fn push_h264(&self) {
        let st = self.state();
        if !h264lib::applies() {
            return;
        }
        // Only the software encoder: a working VA-API or NVENC encoder does not need it.
        let status = if h264lib::ready() {
            "The OpenH264 video encoder is installed."
        } else {
            "The OpenH264 video encoder is not installed. OPR needs it only when your graphics chip cannot encode video."
        };
        st.set_h264_status(status.into());
        st.set_h264_on(h264lib::enabled());
        st.set_h264_licence(format!("{}\n\n{}", h264lib::NOTICE, h264lib::LICENSE).into());
    }

    fn download_h264(self: &Rc<Self>) {
        let st = self.state();
        if st.get_h264_busy() {
            return;
        }
        st.set_h264_busy(true);
        thread::spawn(|| {
            let done = h264lib::download().map_err(|e| e.to_string());
            on_ui(move |app| {
                app.state().set_h264_busy(false);
                match done {
                    Ok(()) => app.notice("The video encoder is downloaded. Press Record again."),
                    Err(e) => {
                        app.notice(&format!("The video encoder could not be downloaded. Check your internet connection, then press Download again - {e}"));
                        app.state().set_offer_h264(true);
                    }
                }
                app.push_h264();
            });
        });
    }
}
