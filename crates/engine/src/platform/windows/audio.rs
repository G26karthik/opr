//! WASAPI shared-mode capture of microphones and of the default output (loopback).

use super::{init_com, now};
use crate::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE, block_start},
    platform::{Device, guard},
    timeline::SECOND,
};
use std::ptr;
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ},
    },
    core::{HRESULT, HSTRING, Interface},
};

/// Device buffer, in 100 ns units: the reader loses nothing while the other source takes seconds to open again.
const BUFFER: i64 = 50_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const E_ACCESSDENIED: HRESULT = HRESULT(0x8007_0005_u32 as _);
const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32 as _);

pub fn microphones() -> Result<Vec<Device>> {
    if !guard::devices() {
        return Ok(Vec::new());
    }
    init_com();
    let fail = |e| to_error(e, "microphone", "Listing microphones");
    let enumerator = enumerator()?;
    let default = default_id(&enumerator, eCapture).ok();
    let endpoints = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }.map_err(fail)?;
    let mut devices = Vec::new();
    for i in 0..unsafe { endpoints.GetCount() }.map_err(fail)? {
        let device = unsafe { endpoints.Item(i) }.map_err(fail)?;
        let store = unsafe { device.OpenPropertyStore(STGM_READ) }.map_err(fail)?;
        let name = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.map_err(fail)?;
        devices.push(Device { id: id_of(&device).map_err(fail)?, name: name.to_string() });
    }
    if let Some(i) = devices.iter().position(|d| Some(&d.id) == default.as_ref()) {
        devices[..=i].rotate_right(1);
    }
    Ok(devices)
}

/// An empty `id` is the default microphone, which the capture then follows.
/// `reduce_echo` asks the system for its communications processing (echo cancellation where the
/// device offers it); a device or Windows version without it records plainly.
pub fn open_microphone(id: &str, reduce_echo: bool) -> Result<Box<dyn AudioInput>> {
    Capture::open(eCapture, id, "microphone", reduce_echo).map(|c| Box::new(c) as _)
}

/// Everything the default output device plays; follows the default device.
pub fn open_system_audio() -> Result<Box<dyn AudioInput>> {
    Capture::open(eRender, "", "audio device", false).map(|c| Box::new(c) as _)
}

struct Capture {
    enumerator: IMMDeviceEnumerator,
    client: IAudioClient,
    reader: IAudioCaptureClient,
    flow: EDataFlow,
    what: &'static str,
    /// The default endpoint this capture was opened on, if it has to follow the default.
    follows: Option<String>,
    next_check: i64,
    /// Where the next packet is expected to start, in host time.
    next: Option<i64>,
    block: Vec<f32>,
}

impl Capture {
    fn open(flow: EDataFlow, id: &str, what: &'static str, reduce_echo: bool) -> Result<Self> {
        // A stream the communications processing refuses must not cost the recording its microphone.
        match Self::start(flow, id, what, reduce_echo) {
            Err(_) if reduce_echo => Self::start(flow, id, what, false),
            started => started,
        }
    }

    fn start(flow: EDataFlow, id: &str, what: &'static str, reduce_echo: bool) -> Result<Self> {
        if !guard::devices() {
            return Err(Error::DeviceLost(what));
        }
        init_com();
        let fail = |e| to_error(e, what, "Opening the audio device");
        let enumerator = enumerator()?;
        let device = unsafe {
            if id.is_empty() {
                enumerator.GetDefaultAudioEndpoint(flow, eConsole)
            } else {
                enumerator.GetDevice(&HSTRING::from(id))
            }
        }
        .map_err(fail)?;
        let follows = if id.is_empty() { Some(id_of(&device).map_err(fail)?) } else { None };
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(fail)?;
        if reduce_echo {
            // Without IAudioClient2 or the category the stream is a plain one, which is the fallback.
            if let Ok(client) = client.cast::<IAudioClient2>() {
                let _ = unsafe { client.SetClientProperties(&communications()) };
            }
        }
        // The system converts whatever the device runs at, so the engine needs no resampler.
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * CHANNELS as u32 * 4,
            nBlockAlign: CHANNELS as u16 * 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if flow == eRender {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None) }.map_err(fail)?;
        let reader = unsafe { client.GetService() }.map_err(fail)?;
        if reduce_echo {
            point_echo_reference_at_default_output(&client, &enumerator);
        }
        unsafe { client.Start() }.map_err(fail)?;
        Ok(Self { enumerator, client, reader, flow, what, follows, next_check: 0, next: None, block: Vec::new() })
    }

    /// Plugging in headphones changes the default endpoint without invalidating the old one,
    /// so the capture would go on recording the wrong device. Reports it as lost instead.
    fn check_default(&mut self) -> Result<()> {
        let now = now();
        if let Some(opened) = &self.follows
            && now >= self.next_check
        {
            self.next_check = now + SECOND;
            if default_id(&self.enumerator, self.flow).ok().as_ref() != Some(opened) {
                return Err(Error::DeviceLost(self.what));
            }
        }
        Ok(())
    }
}

// SAFETY: the objects live in the multithreaded apartment, where they are free-threaded,
// and the session opens and reads a capture on one thread, one call at a time.
unsafe impl Send for Capture {}

impl AudioInput for Capture {
    fn read(&mut self, lend: &mut dyn FnMut(i64, &[f32])) -> Result<()> {
        let what = self.what;
        let fail = |e| to_error(e, what, "Reading audio");
        self.check_default()?;
        loop {
            if unsafe { self.reader.GetNextPacketSize() }.map_err(fail)? == 0 {
                return Ok(());
            }
            let (mut data, mut frames, mut flags, mut qpc) = (ptr::null_mut(), 0, 0, 0);
            unsafe { self.reader.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc)) }.map_err(fail)?;
            // The buffer goes back at once, so a slow consumer cannot stall the device.
            self.block.resize(frames as usize * CHANNELS, 0.0);
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 {
                unsafe { ptr::copy_nonoverlapping(data, self.block.as_mut_ptr().cast(), self.block.len() * 4) };
            } else {
                self.block.fill(0.0); // the buffer content is undefined when flagged silent
            }
            unsafe { self.reader.ReleaseBuffer(frames) }.map_err(fail)?;

            let start = packet_start(&mut self.next, flags, qpc, now(), frames as usize);
            lend(start, &self.block);
        }
    }
}

/// Host time of the first sample of a packet, from the `flags` and QueryPerformanceCounter `position`
/// (100 ns units) that the device reports with it. The position is the engine's wake-up time, which
/// jitters under load although the samples are contiguous, so it only steers the placement
/// ([`block_start`]); the device flags lost samples, and then the position is the truth again. Loopback
/// sends nothing while nothing plays and need not flag it, so a position `LATE` past the expected one is
/// a gap too: jitter is a few milliseconds either way.
fn packet_start(next: &mut Option<i64>, flags: u32, position: u64, now: i64, frames: usize) -> i64 {
    const LATE: i64 = SECOND / 50;
    let usable = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && position != 0;
    let measured =
        if usable { position as i64 * 100 } else { next.unwrap_or(now - frames as i64 * SECOND / RATE as i64) };
    if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 || next.is_some_and(|e| measured - e > LATE) {
        *next = None;
    }
    block_start(next, measured, frames)
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Stream properties that select the system's communications processing. The options stay empty:
/// RAW would bypass the very effects asked for.
fn communications() -> AudioClientProperties {
    AudioClientProperties {
        cbSize: size_of::<AudioClientProperties>() as u32,
        bIsOffload: false.into(),
        eCategory: AudioCategory_Communications,
        Options: AUDCLNT_STREAMOPTIONS_NONE,
    }
}

/// Windows 11 22H2 and later let the capture name the output the echo comes from. Every failure
/// is ignored: the service is missing on older systems and on devices whose echo effect has no such control.
// shortcut: the reference is the default output at open time, not followed when the default changes; upgrade if that is reported.
fn point_echo_reference_at_default_output(client: &IAudioClient, enumerator: &IMMDeviceEnumerator) {
    if let Ok(control) = unsafe { client.GetService::<IAcousticEchoCancellationControl>() }
        && let Ok(output) = default_id(enumerator, eRender)
    {
        let _ = unsafe { control.SetEchoCancellationRenderEndpoint(&HSTRING::from(output)) };
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|e| Error::platform("Listing audio devices", e))
}

fn id_of(device: &IMMDevice) -> windows::core::Result<String> {
    let id = unsafe { device.GetId()? };
    let text = unsafe { id.to_string() };
    unsafe { CoTaskMemFree(Some(id.as_ptr().cast())) };
    text.map_err(|_| windows::core::Error::from(E_NOTFOUND))
}

fn default_id(enumerator: &IMMDeviceEnumerator, flow: EDataFlow) -> windows::core::Result<String> {
    id_of(&unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole)? })
}

fn to_error(e: windows::core::Error, what: &'static str, context: &'static str) -> Error {
    match e.code() {
        E_ACCESSDENIED if what == "microphone" => Error::PermissionDenied(what),
        AUDCLNT_E_DEVICE_INVALIDATED
        | AUDCLNT_E_RESOURCES_INVALIDATED
        | AUDCLNT_E_SERVICE_NOT_RUNNING
        | AUDCLNT_E_DEVICE_IN_USE
        | E_NOTFOUND => Error::DeviceLost(what),
        _ => Error::platform(context, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    /// Reads for `ms` milliseconds the way the session does, one poll every 10 ms.
    fn record(input: &mut dyn AudioInput, ms: i64) -> (i64, Vec<(i64, usize)>) {
        let begin = now();
        let mut blocks = Vec::new();
        while now() - begin < ms * 1_000_000 {
            thread::sleep(Duration::from_millis(10));
            input
                .read(&mut |start, samples| {
                    assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
                    blocks.push((start, samples.len() / CHANNELS));
                })
                .unwrap();
        }
        (begin, blocks)
    }

    #[test]
    fn errors_are_classified() {
        let code = |c: HRESULT| to_error(c.into(), "microphone", "x");
        assert!(matches!(code(E_ACCESSDENIED), Error::PermissionDenied("microphone")));
        assert!(matches!(code(AUDCLNT_E_DEVICE_INVALIDATED), Error::DeviceLost("microphone")));
        assert!(matches!(to_error(E_ACCESSDENIED.into(), "audio device", "x"), Error::Platform { .. }));
    }

    /// Under load the engine's stamps swing by several milliseconds (measured: up to 7 ms with 480-frame
    /// packets) while the samples stay contiguous, so the placement moves by at most 1/32 of a stamp swing.
    #[test]
    fn packet_stamps_stay_contiguous_while_the_engine_jitters() {
        let (mut next, mut last, mut worst) = (None, None::<i64>, 0_i64);
        for k in 0..3000_i64 {
            let jitter = (k * 7919 % 15 - 7) * 1_000_000; // +-7 ms
            let position = (k * 10_000_000 + 50_000_000_000 + jitter) as u64 / 100;
            let start = packet_start(&mut next, 0, position, 0, 480);
            if let Some(previous) = last {
                worst = worst.max((start - previous - 10_000_000).abs());
            }
            last = Some(start);
        }
        assert!(worst <= 14_000_000 / 32, "consecutive packets are {worst} ns off their 10 ms spacing");
    }

    #[test]
    fn a_flagged_glitch_or_a_missing_stamp_is_handled_as_before() {
        let mut next = None;
        let discontinuity = AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32;
        let error = AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32;
        assert_eq!(packet_start(&mut next, discontinuity, 1_000_000, 0, 480), 100_000_000);
        // An unusable stamp continues where the previous packet ended.
        assert_eq!(packet_start(&mut next, error, 7, 0, 480), 110_000_000);
        // Lost samples: the device's stamp is the truth again, however far it is off.
        assert_eq!(packet_start(&mut next, discontinuity, 2_000_000, 0, 480), 200_000_000);
        // A stamp 15 ms late without a flag is engine jitter and only followed slowly.
        let start = packet_start(&mut next, 0, 2_000_000 + 100_000 + 150_000, 0, 480);
        assert!(start > 210_000_000 && start < 211_000_000, "{start}");
    }

    /// Loopback delivers no packets while nothing plays, and the device need not flag that, so a
    /// stamp well past where the previous packet ended is a real gap: the sound after it keeps its time.
    #[test]
    fn a_stamp_well_after_the_previous_packet_starts_a_new_run() {
        let mut next = None;
        packet_start(&mut next, 0, 2_000_000, 0, 480);
        assert_eq!(packet_start(&mut next, 0, 2_000_000 + 100_000 + 2_000_000, 0, 480), 410_000_000);
        assert_eq!(packet_start(&mut next, 0, 4_100_000 + 100_000, 0, 480), 420_000_000);
    }

    /// Documents the rule as it is, for a microphone too: it has no loopback check. A packet 25 ms late
    /// that the device did not flag as a glitch counts as a gap, so the mixer gets a 25 ms hole (more than
    /// its 10 ms slip) where the samples were in fact contiguous and only the engine woke up late.
    #[test]
    fn a_microphone_packet_25_ms_late_without_a_flag_starts_a_new_run() {
        let mut next = None;
        packet_start(&mut next, 0, 2_000_000, 0, 480); // the previous packet ends at 210 ms
        let start = packet_start(&mut next, 0, 2_000_000 + 100_000 + 250_000, 0, 480);
        assert_eq!(start, 235_000_000, "placed where the device said, not where the previous packet ended");
    }

    #[test]
    fn echo_reduction_asks_for_the_communications_category_without_raw_mode() {
        let p = communications();
        assert_eq!(p.cbSize as usize, size_of::<AudioClientProperties>());
        assert_eq!(p.eCategory, AudioCategory_Communications);
        assert_eq!(p.Options, AUDCLNT_STREAMOPTIONS_NONE, "RAW would skip the echo effect");
        assert!(!p.bIsOffload.as_bool());
    }

    #[test]
    fn default_microphone_delivers_contiguous_blocks_on_the_host_clock() {
        contiguous_blocks(false);
    }

    #[test]
    fn default_microphone_with_echo_reduction_delivers_contiguous_blocks_at_the_same_rate() {
        contiguous_blocks(true);
    }

    fn contiguous_blocks(reduce_echo: bool) {
        let Some(default) = microphones().unwrap().into_iter().next() else {
            eprintln!("skipped: no microphone");
            return;
        };
        let mut mic = match open_microphone("", reduce_echo) {
            Err(Error::PermissionDenied(_) | Error::DeviceLost(_)) => {
                return eprintln!("skipped: microphone is not available");
            }
            other => other.unwrap(),
        };
        let (begin, blocks) = record(&mut *mic, 500);
        let recorded = blocks.iter().map(|b| b.1 as i64).sum::<i64>() * SECOND / RATE as i64;
        assert!((now() - begin - recorded).abs() < SECOND / 10, "{recorded} ns recorded");
        // Stamps lie within the recording, and each block starts where the previous one ended.
        assert!(blocks[0].0 >= begin - 100_000_000 && blocks.last().unwrap().0 <= now());
        for w in blocks.windows(2) {
            let end = w[0].0 + w[0].1 as i64 * SECOND / RATE as i64;
            assert!((w[1].0 - end).abs() < 5_000_000, "gap of {} ns", w[1].0 - end);
        }
        assert!(open_microphone(&default.id, reduce_echo).is_ok(), "the listed id opens");
    }

    #[test]
    fn unknown_microphone_is_a_lost_device() {
        assert!(matches!(
            open_microphone("{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}", false),
            Err(Error::DeviceLost(_))
        ));
        // The echo-reduction retry must not turn a missing device into something else.
        assert!(matches!(
            open_microphone("{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}", true),
            Err(Error::DeviceLost(_))
        ));
    }

    #[test]
    fn system_audio_opens_and_reads_without_error() {
        let mut input = match open_system_audio() {
            Err(Error::DeviceLost(_)) => return eprintln!("skipped: no output device"),
            other => other.unwrap(),
        };
        // Silence delivers no blocks, so only the absence of errors is asserted here.
        record(&mut *input, 200);
    }
}
