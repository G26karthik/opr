//! The CPU path: the screen is read into system memory, where `SoftwarePath` composes it and the
//! Microsoft software encoder takes it. It needs no GPU; WARP only gives Windows.Graphics.Capture a device.

use super::{
    super::{init_com, prioritize_thread},
    capture::{Capture, Item},
    device::{Gpu, fail},
    encode::Encoder,
};
use crate::{
    Error, Result,
    frame::{FrameView, Nv12, PixelFormat, Rect},
    video::{Change, CpuCapture, FrameHint, Nv12Encoder, PacketSink, VideoCodec, VideoPacket},
};
use std::{
    sync::mpsc::{Receiver, SyncSender, TrySendError, channel, sync_channel},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Graphics::Capture::GraphicsCaptureItem,
    Win32::Graphics::Direct3D11::{D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE},
};

pub(super) struct WgcCpu {
    capture: Capture,
    gpu: Gpu,
}

impl WgcCpu {
    pub fn open(source: Item, item: GraphicsCaptureItem, crop: Option<Rect>, cursor: bool, fps: u32) -> Result<Self> {
        let gpu = Gpu::warp()?;
        let capture = Capture::open(&gpu, source, item, crop, cursor, fps, true)?;
        Ok(Self { capture, gpu })
    }
}

impl CpuCapture for WgcCpu {
    fn latest(&mut self, lend: &mut dyn FnMut(FrameView)) -> Result<bool> {
        if self.capture.update(&self.gpu)?.is_none() {
            return Ok(false);
        }
        let screen = &self.capture.screen;
        let ctx = &self.gpu.ctx;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { ctx.Map(&screen.tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.map_err(fail("Reading the screen"))?;
        let (w, h) = screen.size;
        let stride = mapped.RowPitch as usize;
        // SAFETY: the mapping holds `h` rows of `stride` bytes until `Unmap`.
        let data = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * h as usize) };
        lend(FrameView {
            format: PixelFormat::Bgra,
            color: Default::default(),
            w,
            h,
            stride,
            data,
            dirty: &self.capture.dirty,
        });
        unsafe { ctx.Unmap(&screen.tex, 0) };
        Ok(true)
    }

    fn wait(&mut self, _: Duration, still: Duration) {
        self.capture.wait(still);
    }

    fn warning(&self) -> Option<&'static str> {
        self.capture.warning()
    }

    fn name(&self) -> String {
        "WGC".into()
    }
}

/// Encodes with the Microsoft software encoder. The extra effort that makes its files smaller costs
/// up to twice the time per frame on fast motion; when that does not fit beside the rest of the frame, a
/// replacement without it takes over (the effort cannot be changed while an encoder runs).
pub(super) struct SoftMft {
    encoder: Encoder,
    size: (u32, u32),
    fps: u32,
    /// Time spent encoding the `frames` since the last check.
    spent: Duration,
    frames: u32,
    cheaper: bool,
}

/// The encoder alone uses more than half of the time between frames, which leaves too little for reading
/// and converting the screen (19 ms of 33 at 1080p on two processors, docs/dev/research/cpu-only.md).
fn is_slow(spent: Duration, frames: u32, fps: u32) -> bool {
    spent * 2 * fps > Duration::from_secs(1) * frames
}

fn start(size: (u32, u32), fps: u32, cheaper: bool) -> Result<Encoder> {
    let mut encoder = Encoder::open(None, VideoCodec::H264, size, fps, cheaper)?;
    encoder.test()?;
    Ok(encoder)
}

impl SoftMft {
    pub fn open(size: (u32, u32), fps: u32) -> Result<Self> {
        let encoder = start(size, fps, false)?;
        Ok(Self { encoder, size, fps, spent: Duration::ZERO, frames: 0, cheaper: false })
    }

    /// Replaces the encoder with a cheaper one; the new stream starts with a key frame. Once only: if
    /// the cheaper one fails to open, the running encoder stays.
    fn replace(&mut self, sink: PacketSink) -> Result<()> {
        self.cheaper = true;
        if let Ok(next) = start(self.size, self.fps, true) {
            self.encoder.finish(sink)?;
            self.encoder = next;
        }
        Ok(())
    }
}

type Picture = (Nv12, i64, FrameHint, (Option<Change>, Option<Rect>));

/// An encoder on a thread of its own, so that reading and converting the next picture overlaps the encode:
/// one after another they do not fit into a frame at 60 a second. One picture waits at most, a caller faster
/// than the encoder blocks, and packets come back in order at a later call.
pub(super) struct Threaded {
    pictures: Option<SyncSender<Picture>>,
    /// What the next picture shows beyond itself (`Nv12Encoder::scene`).
    scene: (Option<Change>, Option<Rect>),
    packets: Receiver<Result<VideoPacket>>,
    /// Buffers of encoded pictures, for the next ones.
    spare: Receiver<Nv12>,
    /// `None` once it has ended or hangs in the driver.
    worker: Option<JoinHandle<()>>,
    /// How long a picture may wait for the encoder before it counts as hung.
    limit: Duration,
    name: String,
}

impl Threaded {
    /// Runs `open` and the encoder it gives on the new thread.
    pub fn open<E: Nv12Encoder>(open: impl FnOnce() -> Result<E> + Send + 'static) -> Result<Self> {
        let (pictures, work) = sync_channel::<Picture>(1);
        let (done, packets) = channel();
        let (used, spare) = channel();
        let (ready, opened) = channel();
        let worker = thread::spawn(move || {
            init_com();
            prioritize_thread(); // as the thread that waits for it
            let mut encoder = match open() {
                Ok(encoder) => encoder,
                Err(e) => return drop(ready.send(Err(e))),
            };
            let _ = ready.send(Ok(encoder.name()));
            let mut sink = |p| {
                let _ = done.send(Ok(p));
                Ok(())
            };
            let run = || -> Result<()> {
                for (picture, pts, hint, (change, camera)) in work {
                    encoder.scene(change, camera);
                    encoder.encode(&picture, pts, hint, &mut sink)?;
                    let _ = used.send(picture);
                }
                encoder.finish(&mut sink)
            };
            if let Err(e) = run() {
                let _ = done.send(Err(e));
            }
        });
        let limit = Duration::from_secs(10);
        let name = opened.recv_timeout(limit).map_err(|_| hung())??;
        Ok(Self { pictures: Some(pictures), scene: (None, None), packets, spare, worker: Some(worker), limit, name })
    }
}

fn hung() -> Error {
    Error::platform("Encoding video", "the encoder stopped responding")
}

fn stopped() -> Error {
    Error::platform("Encoding video", "the encoder thread stopped")
}

impl Nv12Encoder for Threaded {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let mut picture = self.spare.try_recv().unwrap_or_else(|_| Nv12::new(frame.w, frame.h));
        picture.data.clone_from(&frame.data);
        let scene = (self.scene.0.take(), self.scene.1);
        let (mut next, begin) = ((picture, pts, hint, scene), Instant::now());
        let sent = loop {
            match self.pictures.as_ref().map(|p| p.try_send(next)) {
                Some(Ok(())) => break true,
                Some(Err(TrySendError::Full(back))) if begin.elapsed() < self.limit => next = back,
                Some(Err(TrySendError::Full(_))) => {
                    // Left behind with what it holds: joining it would hang as well.
                    (self.pictures, self.worker) = (None, None);
                    return Err(hung());
                }
                _ => break false,
            }
            thread::sleep(Duration::from_micros(500));
        };
        if sent {
            for packet in self.packets.try_iter() {
                sink(packet?)?;
            }
            return Ok(());
        }
        // The thread is ending: its last message, which may still be on the way, says why.
        for packet in self.packets.iter() {
            sink(packet?)?;
        }
        Err(stopped())
    }

    fn collect(&mut self, sink: PacketSink) -> Result<()> {
        for packet in self.packets.try_iter() {
            sink(packet?)?;
        }
        Ok(())
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        if self.worker.is_none() {
            return self.collect(sink); // ended before, or hangs
        }
        self.pictures = None; // the thread encodes what waits, drains the encoder and ends
        for packet in self.packets.iter() {
            sink(packet?)?;
        }
        match self.worker.take().map(JoinHandle::join) {
            Some(Err(_)) => Err(stopped()),
            _ => Ok(()),
        }
    }

    fn name(&self) -> String {
        self.name.clone()
    }

    fn scene(&mut self, change: Option<Change>, camera: Option<Rect>) {
        self.scene = (change, camera);
    }
}

impl Drop for Threaded {
    fn drop(&mut self) {
        self.pictures = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Nv12Encoder for SoftMft {
    fn encode(&mut self, frame: &Nv12, pts: i64, hint: FrameHint, sink: PacketSink) -> Result<()> {
        let begin = Instant::now();
        self.encoder.submit_memory(frame, pts, hint, &mut *sink)?;
        self.spent += begin.elapsed();
        self.frames += 1;
        if self.frames == self.fps {
            let slow = !self.cheaper && is_slow(self.spent, self.frames, self.fps);
            (self.spent, self.frames) = (Duration::ZERO, 0);
            if slow {
                self.replace(sink)?;
            }
        }
        Ok(())
    }

    fn finish(&mut self, sink: PacketSink) -> Result<()> {
        self.encoder.finish(sink)
    }

    fn name(&self) -> String {
        self.encoder.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex, mpsc};

    /// Returns a packet per picture, with its pts and first byte, one picture late like a real encoder.
    struct Slow {
        gate: mpsc::Receiver<()>,
        taken: Arc<Mutex<Vec<i64>>>,
        held: Option<VideoPacket>,
    }

    impl Nv12Encoder for Slow {
        fn encode(&mut self, frame: &Nv12, pts: i64, _: FrameHint, sink: PacketSink) -> Result<()> {
            let _ = self.gate.recv();
            if pts == 99 {
                return Err(Error::Unsupported("broken".into()));
            }
            self.taken.lock().unwrap().push(pts);
            match self.held.replace(VideoPacket { pts, key: false, data: vec![frame.data[0]] }) {
                Some(p) => sink(p),
                None => Ok(()),
            }
        }
        fn finish(&mut self, sink: PacketSink) -> Result<()> {
            self.held.take().map_or(Ok(()), sink)
        }
        fn name(&self) -> String {
            "slow".into()
        }
    }

    fn slow() -> (Threaded, mpsc::Sender<()>, Arc<Mutex<Vec<i64>>>) {
        let (open, gate) = mpsc::channel();
        let taken = Arc::new(Mutex::new(Vec::new()));
        let inner = taken.clone();
        let encoder = Threaded::open(move || Ok(Slow { gate, taken: inner, held: None })).unwrap();
        (encoder, open, taken)
    }

    const HINT: FrameHint = FrameHint { key: false, qp: 30, camera: 0 };

    /// A driver call that never returns: the recording must hear of it, and be able to go on without the encoder.
    #[test]
    fn an_encoder_that_hangs_is_reported_and_left_behind() {
        let (mut encoder, gate, _) = slow();
        encoder.limit = Duration::from_millis(200);
        let (picture, begin) = (Nv12::new(16, 16), Instant::now());
        let failed = (0..3).find_map(|pts| encoder.encode(&picture, pts, HINT, &mut |_| Ok(())).err());
        assert!(failed.is_some_and(|e| e.to_string().contains("stopped responding")));
        assert!(encoder.finish(&mut |_| Ok(())).is_ok(), "nothing waits for it any more");
        drop(encoder);
        assert!(begin.elapsed() < Duration::from_secs(5), "{:?}", begin.elapsed());
        drop(gate); // held until here: the encoder never got to go on
    }

    #[test]
    fn packets_of_an_encoder_on_its_own_thread_keep_their_order_times_and_pictures() {
        let (mut encoder, open, _) = slow();
        assert_eq!(encoder.name(), "slow");
        let mut got = Vec::new();
        let mut sink = |p: VideoPacket| {
            got.push((p.pts, p.data[0]));
            Ok(())
        };
        let mut frame = Nv12::new(2, 2);
        for i in 0..20u8 {
            frame.data[0] = i; // the caller reuses its picture at once
            open.send(()).unwrap();
            encoder.encode(&frame, i.into(), HINT, &mut sink).unwrap();
        }
        encoder.finish(&mut sink).unwrap();
        assert_eq!(got, (0..20u8).map(|i| (i.into(), i)).collect::<Vec<_>>());
    }

    #[test]
    fn only_one_picture_waits_for_a_busy_encoder() {
        let (mut encoder, open, taken) = slow();
        let (sent, count) = mpsc::channel();
        let caller = std::thread::spawn(move || {
            for i in 0..5 {
                encoder.encode(&Nv12::new(2, 2), i, HINT, &mut |_| Ok(())).unwrap();
                sent.send(()).unwrap();
            }
            encoder.finish(&mut |_| Ok(())).unwrap();
        });
        std::thread::sleep(Duration::from_millis(200));
        // One inside the encoder and one waiting; the third call blocks.
        assert_eq!(count.try_iter().count(), 2);
        drop(open);
        caller.join().unwrap();
        assert_eq!(*taken.lock().unwrap(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_failure_on_the_encoder_thread_reaches_the_caller() {
        let (mut encoder, open, _) = slow();
        drop(open);
        let mut sink = |_| Ok(());
        let failed = (99..109).find_map(|i| encoder.encode(&Nv12::new(2, 2), i, HINT, &mut sink).err());
        let error = failed.or_else(|| encoder.finish(&mut sink).err()).expect("the error");
        assert!(error.to_string().contains("broken"), "{error}");
    }
    use crate::{
        mp4::{Mp4Writer, VideoTrack},
        testing::tool,
        video::VideoPacket,
    };
    use std::process::Command;

    #[test]
    fn an_encoder_is_slow_when_it_takes_more_than_half_of_the_frame_interval() {
        let ms = Duration::from_millis;
        // Half the interval is the limit: on two processors at 1080p the rest of the frame takes the other half.
        assert!(!is_slow(ms(16 * 30), 30, 30) && is_slow(ms(17 * 30), 30, 30));
        assert!(!is_slow(ms(8 * 60), 60, 60) && is_slow(ms(9 * 60), 60, 60));
    }

    #[test]
    fn the_stream_goes_on_in_one_piece_when_the_encoder_is_replaced() {
        let Some(ffmpeg) = tool("ffmpeg") else { return };
        let (w, h) = (320, 240);
        let mut encoder = SoftMft::open((w, h), 30).unwrap();
        let file = std::env::temp_dir().join(format!("opr-replace-{}.mp4", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut writer = Mp4Writer::create(&file, VideoTrack { w, h, codec: Default::default() }, Vec::new()).unwrap();
        let mut keys = Vec::new();
        let mut sink = |p: VideoPacket| {
            keys.push(p.key);
            writer.video(&p) // refuses other parameter sets
        };
        let mut frame = Nv12::new(w, h);
        for i in 0..40 {
            frame.data[..(w * h) as usize].fill(20 + 5 * i as u8);
            if i == 20 {
                encoder.replace(&mut sink).unwrap();
            }
            encoder.encode(&frame, i * 33_333_333, FrameHint { key: i == 0, qp: 30, camera: 0 }, &mut sink).unwrap();
        }
        encoder.finish(&mut sink).unwrap();
        assert!(encoder.cheaper && keys.len() == 40 && keys[20], "{keys:?}");
        writer.finish(40 * 33_333_333).unwrap();
        let decoded = Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&file)
            .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(decoded.stderr.is_empty(), "{}", String::from_utf8_lossy(&decoded.stderr));
        assert_eq!(decoded.stdout.len(), 40 * (w * h) as usize);
    }
}
