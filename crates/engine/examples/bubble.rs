//! Opens the floating camera bubble over a running recording, with a moving test picture as the camera, for
//! packaging/macos/bubble.py: the Mac needs no webcam, and the test drives the bubble with real mouse events.
//!
//! `bubble --out FILE [--hidden]`. Commands on stdin: `go` starts recording the first display, `open` opens the
//! bubble, `set X Y SIZE` gives it a layout as the application would, `panel` prints where the bubble window is, `visible` lets screenshots see it,
//! `close` closes it and `stop` ends the recording and the program. Output: `LAYOUT X Y SIZE` for every change the
//! mouse made, `PANEL X Y W H` (points, from the bottom left of the main display) and `MAIN W H` (points).
//! With `--hidden` the recording does not draw the camera, so that anything of the bubble in the file is the window.

#[cfg(target_os = "macos")]
fn main() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    use std::io::BufRead;

    let mtm = MainThreadMarker::new().expect("the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let mut args = std::env::args().skip(1);
    let (mut out, mut hidden) = (String::from("bubble.mp4"), false);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--out" => out = args.next().expect("--out needs a file"),
            "--hidden" => hidden = true,
            other => panic!("unknown argument {other}"),
        }
    }
    driver::init(driver::Driver::new(out, hidden));
    std::thread::spawn(|| {
        for line in std::io::stdin().lock().lines().map_while(Result::ok).chain(Some("stop".into())) {
            dispatch2::DispatchQueue::main().exec_async(move || driver::command(&line));
        }
    });
    app.run();
}

#[cfg(target_os = "macos")]
mod driver {
    use opr_engine::{
        camera::CameraLayout,
        frame::PixelFormat,
        platform::{self, Preview, Quality, Source, VideoRequest},
        session::{Config, Recorder},
        video::{Camera, CameraFrame, Latest},
    };
    use std::{
        cell::RefCell,
        sync::{Arc, Mutex},
        time::Duration,
    };

    /// A magenta picture with a cyan bar that moves, 30 times a second.
    struct Moving(Latest);

    impl Camera for Moving {
        fn latest(&self) -> Option<(u64, Arc<CameraFrame>)> {
            self.0.get()
        }
    }

    #[derive(Default)]
    pub struct Driver {
        out: String,
        hidden: bool,
        recorder: Arc<Mutex<Option<Recorder>>>,
        preview: Option<Preview>,
        camera: Option<Arc<Moving>>,
        window: Option<objc2::rc::Retained<objc2_app_kit::NSWindow>>,
    }

    thread_local!(static DRIVER: RefCell<Driver> = RefCell::default());

    impl Driver {
        pub fn new(out: String, hidden: bool) -> Self {
            Self { out, hidden, ..Self::default() }
        }
    }

    pub fn init(driver: Driver) {
        DRIVER.with(|d| *d.borrow_mut() = driver);
    }

    pub fn command(line: &str) {
        DRIVER.with(|d| d.borrow_mut().run(line));
    }

    fn picture(tick: u32) -> CameraFrame {
        let (w, h) = (640u32, 480u32);
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..h {
            for x in 0..w {
                let bar = (x + tick * 8) % w < 48;
                data.extend(if bar { [255, 255, 0, 255] } else { [255, 0, 255, 255] });
            }
        }
        CameraFrame {
            at: 0,
            format: PixelFormat::Bgra,
            color: Default::default(),
            w,
            h,
            stride: (w * 4) as usize,
            data,
        }
    }

    impl Driver {
        fn run(&mut self, line: &str) {
            let mut words = line.split_whitespace();
            match words.next() {
                Some("go") => self.go(),
                Some("open") => self.open(),
                Some("set") => {
                    let n: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                    if let (Some(p), [x, y, size]) = (&self.preview, &n[..]) {
                        p.set_layout(CameraLayout { center: (*x, *y), size: *size, ..CameraLayout::default() });
                    }
                }
                Some("panel") => panel(),
                Some("window") => self.window(),
                Some("visible") => visible(),
                Some("close") => {
                    // On another thread, as the application closes it.
                    let preview = self.preview.take();
                    std::thread::spawn(move || drop(preview));
                }
                Some("stop") => self.stop(),
                _ => {}
            }
        }

        /// The camera, started on first use.
        fn camera(&mut self) -> Arc<Moving> {
            self.camera
                .get_or_insert_with(|| {
                    let camera = Arc::new(Moving(Latest::default()));
                    camera.0.publish(Arc::new(picture(0)));
                    let feed = camera.clone();
                    std::thread::spawn(move || {
                        for tick in 1..=u32::MAX {
                            std::thread::sleep(Duration::from_millis(33));
                            feed.0.publish(Arc::new(picture(tick)));
                        }
                    });
                    camera
                })
                .clone()
        }

        /// A window of this program on the screen, which the recording leaves out only if it filters by application.
        fn window(&mut self) {
            use objc2::MainThreadMarker;
            use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
            let mtm = MainThreadMarker::new().expect("the main thread");
            // SAFETY: the designated initialiser, on the main thread.
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    objc2_core_foundation::CGRect::new(
                        objc2_core_foundation::CGPoint::new(20.0, 600.0),
                        objc2_core_foundation::CGSize::new(80.0, 80.0),
                    ),
                    NSWindowStyleMask::Titled,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            // SAFETY: owned here, released when the driver drops it.
            unsafe { window.setReleasedWhenClosed(false) };
            window.orderFrontRegardless();
            self.window = Some(window);
            println!("WINDOW");
        }

        fn go(&mut self) {
            let camera = self.camera();
            let display = platform::displays().expect("displays").remove(0);
            let request = VideoRequest {
                source: Source::Display(display.id),
                quality: Quality::Automatic,
                resolution: Default::default(),
                fps: 30,
                cursor: false,
                software: false,
                codec: Default::default(),
            };
            let config = Config {
                output: self.out.clone().into(),
                fps: 30,
                quality: Quality::Automatic,
                audio_bitrate: None,
                countdown: Default::default(),
                video: Box::new(move || platform::open_video(&request)),
                camera: Some(camera.clone()),
                layout: CameraLayout { visible: !self.hidden, ..CameraLayout::default() }.into(),
                microphone: None,
                system_audio: None,
                aac: Box::new(platform::aac_encoder),
                separate_audio: false,
                replay: Duration::ZERO,
                pointer: None,
                camera_file: false,
                cancel: Default::default(),
            };
            *self.recorder.lock().unwrap() = Some(Recorder::start(config).expect("recording starts"));
            println!("STARTED");
        }

        fn open(&mut self) {
            let camera = self.camera();
            let Some(display) = platform::displays().ok().and_then(|d| d.into_iter().next()) else {
                return println!("OPEN FAILED no display");
            };
            let source = Source::Display(display.id);
            let (recorder, hidden) = (self.recorder.clone(), self.hidden);
            let changed = Box::new(move |layout: CameraLayout| {
                println!("LAYOUT {:.4} {:.4} {:.4}", layout.center.0, layout.center.1, layout.size);
                if let (false, Some(r)) = (hidden, recorder.lock().unwrap().as_ref()) {
                    r.set_layout(layout);
                }
            });
            let area = Box::new(move || platform::source_rect(&source));
            match Preview::open(camera, CameraLayout::default(), area, changed) {
                Ok(p) => self.preview = Some(p),
                Err(e) => return println!("OPEN FAILED {e}"),
            }
            println!("OPENED");
        }

        fn stop(&mut self) {
            self.preview = None;
            if let Some(recorder) = self.recorder.lock().unwrap().take() {
                match recorder.stop() {
                    Ok(r) => println!(
                        "FILES {}",
                        r.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(";")
                    ),
                    Err(e) => println!("STOP FAILED {e}"),
                }
            }
            std::process::exit(0);
        }
    }

    /// Lets screenshots see the bubble: it is kept out of every capture otherwise.
    fn visible() {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSWindowSharingType};
        let mtm = MainThreadMarker::new().expect("the main thread");
        for w in NSApplication::sharedApplication(mtm).windows() {
            w.setSharingType(NSWindowSharingType::ReadOnly);
        }
    }

    fn panel() {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSScreen};
        let mtm = MainThreadMarker::new().expect("the main thread");
        for w in NSApplication::sharedApplication(mtm).windows() {
            let f = w.frame();
            println!(
                "PANEL {} {} {} {} {}",
                f.origin.x,
                f.origin.y,
                f.size.width,
                f.size.height,
                if w.isVisible() { "visible" } else { "hidden" }
            );
        }
        if let Some(screen) = NSScreen::screens(mtm).firstObject() {
            println!("MAIN {} {}", screen.frame().size.width, screen.frame().size.height);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
