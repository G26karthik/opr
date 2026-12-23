//! Linux: X11 (XShm, XDamage, XFixes) or the xdg-desktop-portal ScreenCast with PipeWire for the
//! screen, V4L2 for cameras, the PulseAudio protocol for sound, VA-API, NVENC or OpenH264 (all loaded at run time) and Opus for encoding.

mod audio;
mod camera;
mod dmabuf;
mod nvenc;
mod opus;
mod portal;
mod vaapi;
mod x11;

pub use audio::{microphones, open_microphone, open_system_audio};
pub use camera::{cameras, open_camera};
pub use opus::aac_encoder;
pub use portal::{bind_shortcuts, keep_portal_choice};
pub use x11::copy_file;

use super::{Display, Source, VideoRequest, Window, openh264::OpenH264};
use crate::{
    Error, Result,
    frame::{FrameView, Image, Nv12, Rect},
    soft::SoftwarePath,
    video::{CpuCapture, FrameHint, Nv12Encoder, VideoPath, output_size, seen_scale},
};
use ashpd::zbus;
use std::{
    sync::mpsc::{Sender, channel},
    thread,
};

/// Like [now], but counting the time the computer slept: CLOCK_BOOTTIME in nanoseconds.
pub fn uptime() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    t.tv_sec * 1_000_000_000 + t.tv_nsec as i64
}

/// CLOCK_MONOTONIC in nanoseconds, the clock behind `std::time::Instant` and PulseAudio stream times.
pub fn now() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec * 1_000_000_000 + t.tv_nsec as i64
}

/// Asks for a better nice value for this thread only. Unprivileged users usually get none (the
/// limit is often 0) and the recording works without it.
pub fn prioritize_thread() {
    let _ = rustix::process::setpriority_process(Some(rustix::thread::gettid()), -10);
}

/// Asks the desktop not to darken the screen and not to sleep, until dropped.
pub struct Awake(#[allow(dead_code)] Sender<()>);

pub fn keep_awake() -> Awake {
    let (held, dropped) = channel::<()>();
    // Its own thread: the desktop may take its time, or never answer.
    thread::spawn(move || {
        pollster::block_on(async {
            // Not the portal's Inhibit: GNOME ignores it, without saying so, from a program that was not installed.
            let name = "org.freedesktop.ScreenSaver";
            let bus = zbus::Connection::session().await?;
            let reason = ("OPR", "Recording the screen");
            bus.call_method(Some(name), "/org/freedesktop/ScreenSaver", Some(name), "Inhibit", &reason).await?;
            let _ = dropped.recv(); // the request ends with the connection
            zbus::Result::Ok(())
        })
    });
    Awake(held)
}

/// The window's close button ends the event loop. A forced end leaves a file that the next start repairs.
pub fn on_quit(_: impl Fn() + 'static) {}

/// A Wayland session has no screen access outside the portal, even for X11 clients. The session
/// type decides; `WAYLAND_DISPLAY` alone is not reliable, for it can be left over in an X11 session.
fn wayland() -> bool {
    match std::env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("wayland") => true,
        Ok("x11") => false,
        _ => std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
    }
}

pub fn displays() -> Result<Vec<Display>> {
    if wayland() {
        // The portal's dialog is where the user picks a display or a window.
        let entry = |id: &str, name: &str, primary| Display {
            id: id.into(),
            name: name.into(),
            rect: Rect { x: 0, y: 0, w: 0, h: 0 },
            scale: 1.0,
            primary,
        };
        return Ok(if portal::has_choice() {
            vec![
                entry(portal::DISPLAY, "What you shared last time", true),
                entry(portal::CHOOSE, "Choose again in the system dialog", false),
            ]
        } else {
            vec![entry(portal::DISPLAY, "Choose in the system dialog", true)]
        });
    }
    x11::displays()
}

pub fn windows() -> Result<Vec<Window>> {
    if wayland() { Ok(Vec::new()) } else { x11::windows() }
}

/// `None` on Wayland, where the application cannot know where anything is.
pub fn source_rect(source: &Source) -> Option<Rect> {
    if wayland() { None } else { x11::source_rect(source) }
}

/// `None` on Wayland, which tells a recorder nothing about the pointer.
pub fn pointer() -> Option<(i32, i32, u8)> {
    if wayland() { None } else { x11::pointer() }
}

pub fn screenshot(display: &str) -> Result<Image> {
    if wayland() {
        return Err(Error::Unsupported("Wayland offers no screenshot without a dialog".into()));
    }
    x11::screenshot(display)
}

enum Screen {
    X11(Box<x11::Capture>),
    Portal(portal::Capture),
}

impl CpuCapture for Screen {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        match self {
            Self::X11(c) => c.latest(lend),
            Self::Portal(c) => c.latest(lend),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::X11(c) => c.name(),
            Self::Portal(c) => c.name(),
        }
    }
}

/// The NAL unit types of an Annex B stream, in order.
pub(super) fn nal_types(data: &[u8]) -> Vec<u8> {
    data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 31).collect()
}

/// Encodes one blank key frame and says whether it came out as the one packet the MP4 writer needs
/// (SPS, PPS, IDR slice), so a driver that opens but emits something else falls back instead of
/// corrupting a recording. The caller resets the encoder's own state.
fn blank_key_frame_is_valid(encoder: &mut impl Nv12Encoder, w: u32, h: u32) -> Result<bool> {
    let mut packets = Vec::new();
    encoder.encode(&Nv12::new(w, h), -1, FrameHint { key: true, qp: 26, camera: 0 }, &mut |p| {
        packets.push(p);
        Ok(())
    })?;
    Ok(packets.len() == 1
        && packets[0].key
        && nal_types(&packets[0].data).iter().filter(|&&t| t == 7 || t == 8 || t == 5).count() == 3)
}

/// Capture and conversion on the video thread; encoding on the hardware through VA-API, then NVENC,
/// when one proves itself in its `new`, OpenH264 otherwise (and always for a software request).
pub fn open_video(request: &VideoRequest) -> Result<Box<dyn VideoPath>> {
    // DMA-BUF only when VA-API can import it; a software request keeps every picture in memory.
    let modifiers = if request.software { Vec::new() } else { vaapi::VaApi::dmabuf_modifiers() };
    let (mut capture, size) = if wayland() {
        let c = portal::Capture::open(request, &modifiers)?;
        let size = c.size();
        (Screen::Portal(c), size)
    } else {
        let c = x11::Capture::open(request)?;
        let size = c.size();
        (Screen::X11(Box::new(c)), size)
    };
    let mut why = Vec::new();
    // X11 has one scale for the whole screen (Xft.dpi); Wayland's portal gives none.
    let scale = if wayland() { 1.0 } else { displays().ok().and_then(|d| d.first().map(|d| d.scale)).unwrap_or(1.0) };
    if !request.software {
        let (w, h) = output_size(size, request.quality, request.resolution, false, crate::video::VideoCodec::H264);
        let scale = seen_scale(size, (w, h), scale);
        match vaapi::VaApi::new(w, h, request.fps) {
            Ok(encoder) => {
                return Ok(match capture {
                    Screen::Portal(c) if c.dmabuf() => dmabuf::open(c, encoder, w, h),
                    capture => Box::new(SoftwarePath::new(capture, encoder, w, h).viewed_at(scale)),
                });
            }
            Err(e) => why.push(format!("VA-API: {e}")),
        }
        // The other encoders read memory.
        if let Screen::Portal(c) = &mut capture {
            c.use_shm();
        }
        match nvenc::Nvenc::new(w, h, request.fps) {
            Ok(encoder) => return Ok(Box::new(SoftwarePath::new(capture, encoder, w, h).viewed_at(scale))),
            Err(e) => why.push(format!("NVENC: {e}")),
        }
    }
    let (w, h) = output_size(size, request.quality, request.resolution, true, crate::video::VideoCodec::H264);
    // Without the library this is `NoEncoder`, which the application answers with an offer to download it.
    let encoder = OpenH264::new(w, h, request.fps)?;
    let scale = seen_scale(size, (w, h), scale);
    Ok(Box::new(SoftwarePath::new(capture, encoder, w, h).because(why.join("; ")).viewed_at(scale)))
}

/// An encoder for the camera's own file, in the same order as the screen's.
pub fn camera_encoder((w, h): (u32, u32), fps: u32) -> Result<Box<dyn Nv12Encoder>> {
    if let Ok(e) = vaapi::VaApi::new(w, h, fps) {
        return Ok(Box::new(e));
    }
    if let Ok(e) = nvenc::Nvenc::new(w, h, fps) {
        return Ok(Box::new(e));
    }
    Ok(Box::new(OpenH264::new(w, h, fps)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        frame::Rect,
        mp4::{Mp4Writer, VideoTrack},
        platform::{Quality, Source},
        testing::tool,
    };
    use std::{process::Command, thread::sleep, time::Duration};

    const TICK: i64 = 33_333_333;

    #[test]
    fn annex_b_nal_types_are_found() {
        let stream = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 9, 0, 0, 0, 1, 0x65, 9];
        assert_eq!(nal_types(&stream), [7, 8, 5]);
        assert!(nal_types(&[]).is_empty());
    }
    const SIZE: (u32, u32) = (640, 360);

    /// Records a window that changes at known ticks, through capture, conversion, OpenH264 and the
    /// MP4 writer, and reads the file back with ffmpeg: packet times follow the changes, and the
    /// decoded pictures show the colours that were drawn.
    #[test]
    fn x11_recording_decodes_to_the_pixels_and_times_that_were_drawn() {
        let (Some(ffmpeg), Some(ffprobe)) = (tool("ffmpeg"), tool("ffprobe")) else {
            return eprintln!("skipped: no ffmpeg");
        };
        let Some(x) = x11::tests::Client::connect().filter(|_| !wayland()) else {
            return eprintln!("skipped: no X session");
        };
        let at = Rect { x: 200, y: 200, w: SIZE.0, h: SIZE.1 };
        let window = x.window("OPR recording", at, 0xff_00_00);
        let display = displays().unwrap().remove(0);
        let request = VideoRequest {
            source: Source::Region(display.id, at),
            quality: Quality::Automatic,
            resolution: Default::default(),
            fps: 30,
            cursor: false,
            software: true,
            codec: Default::default(),
        };
        let mut path = open_video(&request).unwrap();
        assert_eq!(path.size(), SIZE);

        let file = std::env::temp_dir().join(format!("opr-x11-{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut writer =
            Mp4Writer::create(&file, VideoTrack { w: SIZE.0, h: SIZE.1, codec: Default::default() }, Vec::new())
                .unwrap();
        let half = Rect { x: 0, y: 0, w: SIZE.0 / 2, h: SIZE.1 };
        let whole = Rect { x: 0, y: 0, w: SIZE.0, h: SIZE.1 };
        let mut sent = Vec::new();
        for tick in 0..30 {
            match tick {
                10 => x.fill(window, half, 0x00_ff_00),
                25 => x.fill(window, whole, 0x00_00_ff),
                _ => {}
            }
            // Events cross the socket asynchronously, so a change may take a few polls to show.
            let mut changed = false;
            for _ in 0..20 {
                changed = path.update().unwrap().is_some();
                if changed || !matches!(tick, 10 | 25) {
                    break;
                }
                sleep(Duration::from_millis(5));
            }
            let hint = match (tick, changed) {
                (0, _) => FrameHint { key: true, qp: 26, camera: 0 },
                (20, _) => FrameHint { key: false, qp: 16, camera: 0 }, // settled: encoded again at higher quality
                (_, true) => FrameHint { key: false, qp: 26, camera: 0 },
                _ => continue,
            };
            let pts = tick * TICK;
            path.encode(&[], pts, hint, &mut |p| writer.video(&p)).unwrap();
            sent.push(pts);
        }
        path.finish(&mut |p| writer.video(&p)).unwrap();
        writer.finish(30 * TICK).unwrap();
        assert_eq!(sent, [0, 10 * TICK, 20 * TICK, 25 * TICK]);

        let probe = Command::new(&ffprobe)
            .args(["-v", "error", "-select_streams", "v", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0"])
            .arg(&file)
            .output()
            .unwrap();
        let packets: Vec<(f64, String)> = String::from_utf8(probe.stdout)
            .unwrap()
            .lines()
            .map(|l| {
                let (t, flags) = l.split_once(',').unwrap();
                (t.parse().unwrap(), flags.to_owned())
            })
            .collect();
        assert_eq!(packets.len(), sent.len(), "{packets:?}");
        for ((t, _), pts) in packets.iter().zip(&sent) {
            assert!((t - *pts as f64 / 1e9).abs() < 0.002, "{packets:?}");
        }
        // OpenH264 may start a new key frame by itself when the whole picture changes.
        assert!(packets[0].1.starts_with('K') && packets[1..3].iter().all(|p| !p.1.starts_with('K')), "{packets:?}");

        let decoded = Command::new(&ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&file)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        let size = (SIZE.0 * SIZE.1 * 3) as usize;
        assert_eq!(decoded.stdout.len(), size * sent.len());
        let colour = |frame: usize, x: u32, y: u32| -> [u8; 3] {
            let at = frame * size + ((y * SIZE.0 + x) * 3) as usize;
            decoded.stdout[at..at + 3].try_into().unwrap()
        };
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(&p, q)| p.abs_diff(q) < 16);
        let (left, right) = ((SIZE.0 / 4, SIZE.1 / 2), (SIZE.0 * 3 / 4, SIZE.1 / 2));
        for (frame, want_left, want_right) in [
            (0, [255, 0, 0], [255, 0, 0]),
            (1, [0, 255, 0], [255, 0, 0]),
            (2, [0, 255, 0], [255, 0, 0]),
            (3, [0, 0, 255], [0, 0, 255]),
        ] {
            let (l, r) = (colour(frame, left.0, left.1), colour(frame, right.0, right.1));
            assert!(near(l, want_left) && near(r, want_right), "frame {frame}: {l:?} {r:?}");
        }
        x.destroy(window);
    }
}
