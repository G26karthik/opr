//! The window picker: a card with a picture, the icon and the name of every open window.
//!
//! Each picture is of one window alone, never of the desktop. They are taken while the picker is open, are kept in
//! memory only, and go when it closes.

use super::{App, Page, on_ui, rgba, stage::shrink};
use crate::{List, WindowCard, settings::SourceKind};
use opr_engine::{
    frame::Rect,
    platform::{self, Window},
};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    thread,
};

/// The size of a picture on a card, in logical pixels.
const PICTURE: (f32, f32) = (174.0, 100.0);

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Default)]
pub struct Picker {
    cards: Rc<VecModel<WindowCard>>,
    /// The windows of the cards, in their order.
    ids: Vec<u64>,
    /// Goes up when the pictures being taken are no longer wanted.
    round: Arc<AtomicU64>,
}

impl Picker {
    /// Takes a list of windows. A window that stays keeps its picture until the new one is there.
    fn list(&mut self, windows: &[Window]) {
        let ids: Vec<u64> = windows.iter().map(|w| w.id).collect();
        let card = |w: &Window| {
            let old =
                self.ids.iter().position(|id| *id == w.id).and_then(|i| self.cards.row_data(i)).unwrap_or_default();
            let initial = w.app.chars().chain(w.title.chars()).find(|c| c.is_alphanumeric()).unwrap_or('?');
            WindowCard {
                title: w.title.as_str().into(),
                app: w.app.as_str().into(),
                initial: initial.to_uppercase().to_string().into(),
                ..old
            }
        };
        let cards: Vec<_> = windows.iter().map(card).collect();
        if self.ids == ids {
            // Replacing the list would take the keyboard focus from its card.
            cards.into_iter().enumerate().for_each(|(i, c)| self.cards.set_row_data(i, c));
        } else {
            self.cards.set_vec(cards);
        }
        self.ids = ids;
    }

    fn pictured(&self, id: u64, icon: Option<Pixels>, picture: Option<Pixels>) {
        let Some(i) = self.ids.iter().position(|x| *x == id) else { return };
        let Some(mut card) = self.cards.row_data(i) else { return };
        card.icon = icon.map(Image::from_rgba8_premultiplied).unwrap_or_default();
        card.picture = picture.map(Image::from_rgba8).unwrap_or_default();
        self.cards.set_row_data(i, card);
    }

    fn close(&mut self) {
        self.round.fetch_add(1, Relaxed);
        self.cards.set_vec(Vec::new());
        self.ids.clear();
    }
}

impl App {
    pub(super) fn wire_picker(self: &Rc<Self>) {
        let st = self.state();
        st.set_windows(ModelRc::from(self.picker.borrow().cards.clone()));
        let app = self.clone();
        st.on_open_windows(move || app.open_picker());
        let app = self.clone();
        st.on_pick_window(move |i| {
            app.state().set_source_current(i);
            app.edited(crate::Field::SourceItem);
            app.state().set_page(Page::Home);
        });
        let app = self.clone();
        st.on_windows_closed(move || app.picker.borrow_mut().close());
    }

    pub(super) fn open_picker(self: &Rc<Self>) {
        self.state().set_page(Page::Windows);
        self.show_windows();
        self.refresh(List::Windows);
    }

    /// Shows the windows listed now, if the picker is open, and has their pictures taken on a worker thread.
    pub(super) fn show_windows(&self) {
        if self.state().get_page() != Page::Windows || self.settings.borrow().source != SourceKind::Window {
            return;
        }
        let windows = self.devices.borrow().windows.clone();
        let mut picker = self.picker.borrow_mut();
        picker.list(&windows);
        let (live, round) = (picker.round.clone(), picker.round.fetch_add(1, Relaxed) + 1);
        drop(picker);
        let scale = self.ui.window().scale_factor();
        let max = ((PICTURE.0 * scale) as u32, (PICTURE.1 * scale) as u32);
        thread::spawn(move || {
            for id in windows.into_iter().map(|w| w.id) {
                if live.load(Relaxed) != round {
                    return;
                }
                let icon = platform::window_icon(id).map(|i| rgba(&i));
                let picture = platform::window_picture(id).ok().filter(|p| p.w > 0 && p.h > 0);
                let picture = picture.map(|p| shrink(&p, Rect { x: 0, y: 0, w: p.w, h: p.h }, max));
                let live = live.clone();
                on_ui(move |app| {
                    if live.load(Relaxed) == round {
                        app.picker.borrow().pictured(id, icon, picture);
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_keeps_its_picture_in_a_new_list_and_closing_forgets_them_all() {
        let window = |id: u64, title: &str| Window { id, title: title.into(), app: "\u{201c}editor".into() };
        let width = |p: &Picker, i: usize| p.cards.row_data(i).unwrap().picture.size().width;
        let mut picker = Picker::default();
        picker.list(&[window(1, "a"), window(2, "b")]);
        assert_eq!(picker.cards.row_data(0).unwrap().initial, "E");
        picker.pictured(2, None, Some(Pixels::new(8, 4)));
        assert_eq!((width(&picker, 0), width(&picker, 1)), (0, 8));
        picker.list(&[window(2, "b, changed"), window(3, "c")]);
        assert_eq!((width(&picker, 0), width(&picker, 1)), (8, 0), "the picture follows its window");
        assert_eq!(picker.cards.row_data(0).unwrap().title, "b, changed");
        picker.pictured(1, None, Some(Pixels::new(8, 4)));
        assert_eq!(width(&picker, 1), 0, "a late picture of a window that is gone");
        let round = picker.round.load(Relaxed);
        picker.close();
        assert_eq!(picker.cards.row_count(), 0);
        assert_ne!(picker.round.load(Relaxed), round, "the worker is told");
    }
}
