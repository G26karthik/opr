//! WASAPI shared-mode capture of microphones and of the default output (loopback).

use super::now;
use crate::{
    Error, Result,
    audio::{AudioInput, CHANNELS, RATE},
    platform::Device,
};
use std::ptr;
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::*,
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            STGM_READ,
        },
    },
    core::{HRESULT, HSTRING},
};

const SECOND: i64 = 1_000_000_000;
/// Device buffer, in 100 ns units: a late reader loses nothing for a whole second.
const BUFFER: i64 = 10_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const E_ACCESSDENIED: HRESULT = HRESULT(0x8007_0005_u32 as _);
const E_NOTFOUND: HRESULT = HRESULT(0x8007_0490_u32 as _);

thread_local! {
    /// COM is initialised once per thread and released with it, whichever thread ends up
    /// using a capture: the WASAPI objects live in the multithreaded apartment and are free-threaded.
    static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
}

struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        // False when the thread already runs a single-threaded apartment: COM still works there.
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn init_com() {
    COM.with(|_| ());
}

pub fn microphones() -> Result<Vec<Device>> {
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
pub fn open_microphone(id: &str) -> Result<Box<dyn AudioInput>> {
    Capture::open(eCapture, id, "microphone").map(|c| Box::new(c) as _)
}

/// Everything the default output device plays; follows the default device.
pub fn open_system_audio() -> Result<Box<dyn AudioInput>> {
    Capture::open(eRender, "", "audio device").map(|c| Box::new(c) as _)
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
    /// Host time just after the previous block, the stand-in for an unusable timestamp.
    end: i64,
    block: Vec<f32>,
}

impl Capture {
    fn open(flow: EDataFlow, id: &str, what: &'static str) -> Result<Self> {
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
        unsafe { client.Start() }.map_err(fail)?;
        Ok(Self { enumerator, client, reader, flow, what, follows, next_check: 0, end: 0, block: Vec::new() })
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

// SAFETY: the objects were created in the multithreaded apartment, where they are free-threaded,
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

            let length = frames as i64 * SECOND / RATE as i64;
            // The position is in 100 ns units of the QueryPerformanceCounter clock.
            let start = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || qpc == 0 {
                if self.end > 0 { self.end } else { now() - length }
            } else {
                qpc as i64 * 100
            };
            self.end = start + length;
            lend(start, &self.block);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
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

    #[test]
    fn default_microphone_delivers_contiguous_blocks_on_the_host_clock() {
        let Some(default) = microphones().unwrap().into_iter().next() else {
            eprintln!("skipped: no microphone");
            return;
        };
        let mut mic = match open_microphone("") {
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
        assert!(open_microphone(&default.id).is_ok(), "the listed id opens");
    }

    #[test]
    fn unknown_microphone_is_a_lost_device() {
        assert!(matches!(
            open_microphone("{0.0.1.00000000}.{00000000-0000-0000-0000-000000000000}"),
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
