//! Draws every view with the software renderer, without a screen. Always checks that the views
//! lay out and paint; with `OPR_SHOTS=<folder>` it also writes them as PNG files for review.
//! The pictures are synthetic: no real screen or camera is ever shown.

use crate::{
    Field, MainWindow, Page, Selector, State, Theme, Toolbar, WindowCard,
    app::{BORDER_COLORS, strings},
};
use slint::{
    ComponentHandle, ModelRc, PhysicalSize, Rgba8Pixel, SharedPixelBuffer, VecModel,
    platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::{cell::RefCell, path::Path, rc::Rc};

/// Keeps every window it creates, so that the test can draw them.
struct Headless(RefCell<Vec<Rc<MinimalSoftwareWindow>>>);

/// The platform must be `'static` while the test also needs the windows.
struct Shared(Rc<Headless>);

impl Platform for Shared {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}

struct Shot {
    rgb: Vec<u8>,
    w: u32,
    h: u32,
}

/// Renders a window at `size` logical pixels over `backdrop`.
fn render(
    window: &slint::Window,
    adapter: &MinimalSoftwareWindow,
    size: (u32, u32),
    scale: f32,
    backdrop: [u8; 3],
) -> Shot {
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
    let (w, h) = ((size.0 as f32 * scale) as u32, (size.1 as f32 * scale) as u32);
    window.set_size(PhysicalSize::new(w, h));
    let mut pixels = vec![slint::Rgb8Pixel::new(backdrop[0], backdrop[1], backdrop[2]); (w * h) as usize];
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        adapter.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, w as usize);
        });
    }
    Shot { rgb: pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect(), w, h }
}

/// Drops the empty ground below the content of the main window.
fn crop(shot: Shot) -> Shot {
    let row = |y: u32| &shot.rgb[(y * shot.w * 3) as usize..((y + 1) * shot.w * 3) as usize];
    let ground = row(shot.h - 1).to_vec();
    let mut end = shot.h;
    while end > 1 && row(end - 1) == ground.as_slice() {
        end -= 1;
    }
    let end = (end + (20.0 * shot.w as f32 / 440.0) as u32).min(shot.h);
    Shot { rgb: shot.rgb[..(end * shot.w * 3) as usize].to_vec(), w: shot.w, h: end }
}

fn save(dir: &Path, name: &str, shot: &Shot) {
    let mut encoder =
        png::Encoder::new(std::fs::File::create(dir.join(format!("{name}.png"))).unwrap(), shot.w, shot.h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&shot.rgb).unwrap();
}

/// A made-up desktop: a soft gradient with two windows on it.
fn desktop() -> slint::Image {
    let (w, h) = (640usize, 360usize);
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
    for (i, px) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let mut c = [(70 + x * 60 / w) as u8, (110 + y * 50 / h) as u8, (140 + x * 40 / w) as u8];
        let inside = |x0: usize, y0: usize, x1: usize, y1: usize| x >= x0 && x < x1 && y >= y0 && y < y1;
        if inside(60, 50, 420, 270) {
            c = if y < 76 { [226, 230, 236] } else { [250, 251, 252] };
            if inside(84, 100, 300, 108) || inside(84, 124, 380, 130) || inside(84, 146, 340, 152) {
                c = [196, 202, 212];
            }
        }
        if inside(300, 190, 580, 320) {
            c = if y < 214 { [40, 46, 56] } else { [28, 32, 40] };
        }
        *px = Rgba8Pixel::new(c[0], c[1], c[2], 255);
    }
    slint::Image::from_rgba8(pixels)
}

/// A made-up bubble: a round, premultiplied picture with a head and shoulders.
fn bubble(size: u32) -> slint::Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
    let r = size as f32 / 2.0;
    for (i, px) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % size) as f32 - r, (i as u32 / size) as f32 - r);
        let alpha = ((r - x.hypot(y)).clamp(0.0, 1.0) * 255.0) as u8;
        let head = (x / (r * 0.34)).powi(2) + ((y + r * 0.18) / (r * 0.4)).powi(2) < 1.0;
        let body = (x / (r * 0.78)).powi(2) + ((y - r * 0.95) / (r * 0.62)).powi(2) < 1.0;
        let c = if head {
            [226, 178, 142]
        } else if body {
            [60, 88, 120]
        } else {
            [176, 190, 178]
        };
        let premultiplied = |v: u8| (u16::from(v) * u16::from(alpha) / 255) as u8;
        *px = Rgba8Pixel::new(premultiplied(c[0]), premultiplied(c[1]), premultiplied(c[2]), alpha);
    }
    slint::Image::from_rgba8_premultiplied(pixels)
}

#[test]
fn every_view_renders() {
    let windows = Rc::new(Headless(RefCell::default()));
    slint::platform::set_platform(Box::new(Shared(windows.clone()))).unwrap();
    let out = std::env::var_os("OPR_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).unwrap();
    }

    let main = MainWindow::new().unwrap();
    main.show().unwrap();
    let adapter = windows.0.borrow()[0].clone();
    let st = main.global::<State>();
    st.set_cameras(strings(["Integrated Webcam", "OBS Virtual Camera"]));
    st.set_microphones(strings(["Microphone Array (Realtek High Definition Audio)", "USB headset"]));
    st.set_hint("Ctrl+Alt+R".into());
    st.set_version(env!("CARGO_PKG_VERSION").into());
    st.set_folder("C:\\Users\\student\\Videos\\OPR".into());
    st.set_folder_short("Videos\\OPR".into());
    st.set_corner(3);
    st.set_presets(strings(["Corner, small", "Big and round"]));
    st.set_shortcuts(strings(["Ctrl+Alt+R", "Ctrl+Alt+P", "Ctrl+Alt+C", "Ctrl+Alt+S"]));
    st.set_shortcut_problems(strings(["", "", "In use elsewhere. Pick another.", ""]));
    st.set_border_colors(ModelRc::new(VecModel::from(
        BORDER_COLORS.map(|c| slint::Color::from_rgb_u8(c[0], c[1], c[2])).to_vec(),
    )));
    st.set_stage(desktop());
    st.set_source_items(strings(["DELL U2723QE", "Built-in display"]));
    st.set_source_name("DELL U2723QE".into());
    st.set_source_info("2560 \u{d7} 1440".into());
    st.set_file_name("Recording 2026-12-13 14.05.09".into());
    st.set_file_info("12 min 30 s, 184.2 MB".into());
    st.set_stroke("M60 80 L200 60 L280 150 L240 260 L120 270 L50 180 Z".into());
    st.set_stroke_ready(true);

    for (scheme, dark) in [("light", false), ("dark", true)] {
        main.global::<Theme>().set_dark(dark);
        let ground = if dark { [0x14, 0x1B, 0x18] } else { [0xE8, 0xED, 0xEA] };
        let shoot = |name: &str, scale: f32| {
            let shot = crop(render(main.window(), &adapter, (440, 1100), scale, ground));
            assert!(shot.h as f32 > 50.0 * scale, "{name} has content");
            assert!(shot.rgb.chunks(3).any(|p| p != &shot.rgb[..3]), "{name} paints more than its ground");
            if let Some(dir) = &out {
                save(dir, &format!("{name}-{scheme}"), &shot);
            }
        };
        st.set_page(Page::Home);
        st.set_source(0);
        st.set_source_name("DELL U2723QE".into());
        st.set_source_info("2560 \u{d7} 1440".into());
        st.set_camera_on(false);
        st.set_bubble_visible(false);
        st.set_mic_on(false);
        st.set_notice("".into());
        shoot("home-ready", 1.0);
        // A real click on the microphone label, so that the menu opens as it does for a person.
        st.set_mic_on(true);
        st.set_level(0.0);
        let click = |x: f32, y: f32| {
            let position = slint::LogicalPosition::new(x, y);
            let window = main.window();
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed {
                position,
                button: slint::platform::PointerEventButton::Left,
            });
            window.dispatch_event(WindowEvent::PointerReleased {
                position,
                button: slint::platform::PointerEventButton::Left,
            });
        };
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        click(134.0, 453.0);
        shoot("home-mic-menu", 1.0);
        click(5.0, 5.0);
        st.set_mic_on(false);
        shoot("home-ready-125", 1.25);
        shoot("home-ready-200", 2.0);

        st.set_camera_on(true);
        st.set_mic_on(true);
        st.set_level(0.55);
        st.set_bubble(bubble(88));
        st.set_bubble_x(292.0);
        st.set_bubble_y(124.0);
        st.set_bubble_w(88.0);
        st.set_bubble_h(88.0);
        st.set_bubble_visible(true);
        st.set_shape(0);
        // The first time, the way to change the camera is explained; doing it once is enough.
        let hinted = Rc::new(std::cell::Cell::new(false));
        let told = hinted.clone();
        st.on_edited(move |field| told.set(told.get() || field == Field::CameraHint));
        st.set_camera_hint(true);
        shoot("home-camera-hint", 1.0);
        // What a 1080p laptop at 150 % leaves below its title bar and above its taskbar.
        let fits = |what: &str| assert!(main.get_content_height() <= 640.0, "{what}: {}", main.get_content_height());
        fits("the camera with its hint");
        click(356.0, 252.0);
        assert!(
            st.get_strip_open() && !st.get_camera_hint() && hinted.get(),
            "the first click on the camera opens its choices"
        );
        shoot("home-camera", 1.0);
        fits("the camera's choices");
        click(90.0, 337.0);
        assert!(!st.get_strip_open(), "Customize camera closes them");
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        click(90.0, 337.0);
        assert!(st.get_strip_open(), "and opens them");
        shoot("home-camera-125", 1.25);
        click(388.0, 337.0);
        assert!(!st.get_strip_open(), "Done closes them too");

        st.set_source(1);
        st.set_source_name("Lecture 7: Eigenvalues and eigenvectors of symmetric matrices, final version (2)".into());
        st.set_source_info("1280 \u{d7} 720".into());
        st.set_cameras(strings(Vec::<String>::new()));
        st.set_camera_on(false);
        st.set_strip_open(false);
        st.set_bubble_visible(false);
        shoot("home-window-long-no-camera", 1.0);
        st.set_cameras(strings(["Integrated Webcam", "OBS Virtual Camera"]));

        st.set_source_name("Finding windows\u{2026}".into());
        st.set_source_info("".into());
        st.set_record_wait("Finding windows\u{2026}".into());
        shoot("home-window-finding", 1.0);
        st.set_record_wait("".into());

        st.set_source_current(-1);
        st.set_source_name("Choose a window".into());
        let opened = Rc::new(std::cell::Cell::new(false));
        let seen = opened.clone();
        st.on_open_windows(move || seen.set(true));
        shoot("home-window-choose", 1.0);
        click(100.0, 341.0);
        assert!(opened.get(), "the choice of a window opens the picker");

        // The picker: a picture of each window, or the icon, or the first letter.
        let card = |title: &str, app: &str, picture: slint::Image, icon: slint::Image| WindowCard {
            title: title.into(),
            app: app.into(),
            initial: app[..1].into(),
            icon,
            picture,
        };
        let none = slint::Image::default;
        let cards = vec![
            card("Lecture 7: Eigenvalues and eigenvectors.pdf", "Reader", desktop(), bubble(32)),
            card("Lecture notes", "Editor", desktop(), none()),
            card("Inbox (14)", "Mail", none(), bubble(32)),
            card("main.rs", "Terminal", none(), none()),
            card("Budget", "Sheets", desktop(), bubble(32)),
        ];
        let (picked, closed) = (Rc::new(std::cell::Cell::new(-1)), Rc::new(std::cell::Cell::new(0)));
        let (to_pick, to_close) = (picked.clone(), closed.clone());
        st.on_pick_window(move |i| to_pick.set(i));
        st.on_windows_closed(move || to_close.set(to_close.get() + 1));
        st.set_windows(ModelRc::new(VecModel::from(cards)));
        st.set_source_current(1);
        st.set_page(Page::Windows);
        shoot("windows", 1.0);
        fits("the window picker");
        shoot("windows-125", 1.25);
        click(120.0, 400.0);
        assert_eq!(picked.get(), 2, "a click on the third card");
        let key = |text: slint::SharedString| {
            main.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            main.window().dispatch_event(WindowEvent::KeyReleased { text });
            render(main.window(), &adapter, (440, 1100), 1.0, ground);
        };
        use slint::platform::Key;
        key(Key::RightArrow.into());
        key(Key::DownArrow.into());
        key(Key::Return.into());
        assert_eq!(picked.get(), 4, "from the chosen second card to the third, and down to the fifth");
        key(Key::Escape.into());
        assert_eq!((st.get_page(), closed.get()), (Page::Home, 1), "Escape leaves, and the pictures go");
        st.set_windows(ModelRc::default());
        st.set_windows_note("No open window was found. Open one, then look again.".into());
        st.set_page(Page::Windows);
        shoot("windows-none", 1.0);
        st.set_page(Page::Home);
        st.set_source_current(0);

        st.set_source(2);
        st.set_source_name("No area chosen yet".into());
        st.set_source_info("".into());
        st.set_stage(slint::Image::default());
        st.set_stage_note("Choose the area to record.".into());
        st.set_camera_on(true);
        st.set_bubble_visible(true);
        st.set_notice("The microphone was disconnected or is in use by another application.".into());
        shoot("home-area-empty-error", 1.0);
        st.set_stage(desktop());
        st.set_stage_note("".into());
        st.set_notice("".into());

        st.set_page(Page::Settings);
        for (name, scroll) in [
            ("settings-top", 0.0),
            ("settings-more", -480.0),
            ("settings-camera", -960.0),
            ("settings-shortcuts", -1440.0),
            ("settings-about", -1900.0),
        ] {
            st.set_settings_scroll(scroll);
            shoot(name, 1.0);
        }
        // One click on a shortcut is enough to type a new one.
        let typing = Rc::new(std::cell::Cell::new(false));
        let heard = typing.clone();
        st.on_capturing(move |on| heard.set(on));
        st.set_settings_scroll(-1504.0);
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        click(331.0, 371.0);
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        assert!(typing.get(), "the first click on a shortcut waits for its keys");
        click(42.0, 42.0);
        st.set_page(Page::Settings);

        st.set_advanced(true);
        shoot("settings-advanced", 1.0);
        st.set_advanced(false);
        // From the camera's own choices, Settings opens at its Camera part.
        st.set_page(Page::Home);
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        st.set_settings_scroll(0.0);
        st.set_settings_at_camera(true);
        st.set_page(Page::Settings);
        render(main.window(), &adapter, (440, 1100), 1.0, ground);
        std::thread::sleep(std::time::Duration::from_millis(5)); // it scrolls on a timer
        main.window().request_redraw();
        shoot("settings-at-camera", 1.0);
        assert!(st.get_settings_scroll() < -400.0 && !st.get_settings_at_camera(), "{}", st.get_settings_scroll());
        st.set_settings_scroll(0.0);

        st.set_page(Page::Result);
        st.set_smaller(Rc::new(slint::VecModel::from(vec![10, 25, 50])).into());
        shoot("saved", 1.0);
        st.set_shrinking("Making a 25 MB copy\u{2026} 40 %".into());
        shoot("saved-shrinking", 1.0);
        st.set_shrinking("".into());
        st.set_copied(true);
        shoot("saved-copied", 1.0);
        st.set_copied(false);
        shoot("saved-200", 2.0);
        // Cutting: the handles, the fields and what is asked for all say the same.
        st.set_trimmable(true);
        st.set_length(80.0);
        let (asked, saved) = (Rc::new(std::cell::Cell::new(-1.0)), Rc::new(std::cell::RefCell::new(None)));
        let (ask, save_cut) = (asked.clone(), saved.clone());
        st.on_cut_at(move |at| ask.set(at));
        st.on_clock(|s| crate::app::written(s).into());
        st.on_seconds(|text, empty| crate::app::typed_seconds(&text, empty));
        st.on_trim(move |from, to| *save_cut.borrow_mut() = Some((from.to_string(), to.to_string())));
        st.set_cutting(true);
        shoot("cut-open", 1.0);
        fits("cutting");
        st.set_cut_note(crate::app::ONLY_AT_POINTS.into());
        shoot("cut-only-at-points", 1.0);
        fits("cutting what can only be cut at certain points");
        st.set_cut_note("".into());
        let drag = |from: f32, to: f32| {
            let at = |x| slint::LogicalPosition::new(x, 385.0);
            let button = slint::platform::PointerEventButton::Left;
            let send = |e| {
                main.window().dispatch_event(e);
                slint::platform::update_timers_and_animations();
                render(main.window(), &adapter, (440, 1100), 1.0, ground);
            };
            send(slint::platform::WindowEvent::PointerMoved { position: at(from) });
            send(slint::platform::WindowEvent::PointerPressed { position: at(from), button });
            for i in 1..=8 {
                send(slint::platform::WindowEvent::PointerMoved { position: at(from + (to - from) * i as f32 / 8.0) });
            }
            send(slint::platform::WindowEvent::PointerReleased { position: at(to), button });
        };
        // 368 px stand for 80 s: 92 px to the right is a start at 20 s, 46 px to the left an end at 70 s.
        drag(28.0, 120.0);
        assert!((asked.get() - 20.0).abs() < 0.3, "the picture at the new start is asked for: {}", asked.get());
        drag(412.0, 366.0);
        assert!((asked.get() - 70.0).abs() < 0.3, "and the one at the new end: {}", asked.get());
        st.set_still(st.get_stage());
        shoot("cut", 1.0);
        shoot("cut-125", 1.25);
        let save_at = main.get_content_height() - 40.0;
        click(320.0, save_at);
        let (from, to) = saved.borrow().clone().expect("Save the cut saves it");
        assert!(from.starts_with("0:20.") || from.starts_with("0:19."), "{from}");
        assert!(to.starts_with("1:10.") || to.starts_with("1:09."), "{to}");
        click(120.0, save_at);
        assert!(!st.get_cutting(), "Cancel leaves it");
        st.set_still(Default::default());
        st.set_file_name("Recording of the whole afternoon lecture, second half, with questions and answers".into());
        st.set_recovered(true);
        st.set_result_note("The recording continues in 2 files because the graphics driver was reset.".into());
        st.set_file_info("1 h 02 min, 2.31 GB".into());
        shoot("recovered-long-name", 1.0);
        st.set_recovered(false);
        st.set_result_note("".into());
        st.set_file_name("Recording 2026-12-13 14.05.09".into());

        // Settings opened from the finished recording leads back to it, and from Home back to Home.
        for from in [Page::Result, Page::Home] {
            st.set_page(from);
            render(main.window(), &adapter, (440, 1100), 1.0, ground);
            click(398.0, 42.0);
            assert_eq!(st.get_page(), Page::Settings, "the gear opens Settings from {from:?}");
            render(main.window(), &adapter, (440, 1100), 1.0, ground);
            click(42.0, 42.0);
            assert_eq!(st.get_page(), from, "Back returns to {from:?}");
        }

        st.set_page(Page::Draw);
        shoot("draw", 1.0);
        st.set_page(Page::Home);
    }

    let toolbar = Toolbar::new().unwrap();
    toolbar.show().unwrap();
    let tb = windows.0.borrow().last().unwrap().clone();
    let digits = |t: &str| strings(t.chars().map(String::from));
    for (scheme, dark) in [("light", false), ("dark", true)] {
        toolbar.global::<Theme>().set_dark(dark);
        let backdrop = if dark { [60, 70, 80] } else { [150, 170, 190] };
        let shoot = |name: &str, size: (u32, u32), scale: f32| {
            let shot = render(toolbar.window(), &tb, size, scale, backdrop);
            assert!(shot.rgb.chunks(3).any(|p| p != &shot.rgb[..3]));
            if let Some(dir) = &out {
                save(dir, &format!("{name}-{scheme}"), &shot);
            }
        };
        toolbar.set_mode(2);
        toolbar.set_muted(false);
        toolbar.set_time(digits("12:30"));
        toolbar.set_has_microphone(true);
        toolbar.set_has_camera(true);
        toolbar.set_camera_shown(true);
        toolbar.set_level(0.55);
        shoot("toolbar-recording", (400, 84), 1.0);
        shoot("toolbar-recording-200", (400, 84), 2.0);
        toolbar.set_time(digits("1:23:45"));
        shoot("toolbar-recording-long", (440, 84), 1.0);
        toolbar.set_time(digits("12:30"));
        toolbar.set_paused(true);
        toolbar.set_muted(true);
        toolbar.set_warning("The microphone was lost. Silence is recorded until it returns.".into());
        shoot("toolbar-paused-warning", (400, 150), 1.0);
        toolbar.set_warning("".into());
        toolbar.set_paused(false);
        toolbar.set_mode(0);
        toolbar.set_count(2);
        toolbar.set_status("Recording starts soon".into());
        shoot("toolbar-countdown", (400, 84), 1.0);
        toolbar.set_mode(1);
        toolbar.set_status("Saving\u{2026}".into());
        shoot("toolbar-saving", (400, 84), 1.0);
        toolbar.set_status("Starting\u{2026}".into());
        shoot("toolbar-starting", (400, 84), 1.0);
    }

    let selector = Selector::new().unwrap();
    selector.show().unwrap();
    let sel = windows.0.borrow().last().unwrap().clone();
    selector.set_shot(desktop());
    let shot = |name: &str| {
        let shot = render(selector.window(), &sel, (960, 540), 1.0, [0, 0, 0]);
        if let Some(dir) = &out {
            save(dir, name, &shot);
        }
    };
    shot("selector-empty");
    selector.set_has_selection(true);
    selector.set_sel_x(200);
    selector.set_sel_y(120);
    selector.set_sel_w(480);
    selector.set_sel_h(270);
    selector.set_size_text("480 \u{d7} 270".into());
    shot("selector");
}
