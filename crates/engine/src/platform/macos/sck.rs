//! ScreenCaptureKit: the shareable content, and a stream that hands its sample buffers to a closure.

use super::{Unchecked, access};
use crate::{Error, Result, platform::guard};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamErrorCode,
    SCStreamOutput, SCStreamOutputType,
};
use std::{
    sync::{Arc, Mutex, PoisonError, mpsc},
    time::Duration,
};

/// ScreenCaptureKit answers asynchronously; this is how long a call may take before it counts as lost.
const WAIT: Duration = Duration::from_secs(10);
/// Starting may put a question of the system to the user first: macOS 15 asks about recording without its picker.
const ANSWER: Duration = Duration::from_secs(120);

type OnSample = Box<dyn Fn(&CMSampleBuffer, SCStreamOutputType) + Send + Sync>;

/// The error code of a stop that this side did not ask for.
type Stopped = Arc<Mutex<Option<isize>>>;

struct Callbacks {
    on_sample: OnSample,
    stopped: Stopped,
}

define_class!(
    /// Receives the sample buffers and the stop notice, on the queues passed to the stream.
    #[unsafe(super(NSObject))]
    #[name = "OprStreamSink"]
    #[ivars = Callbacks]
    struct Sink;

    unsafe impl NSObjectProtocol for Sink {}

    unsafe impl SCStreamOutput for Sink {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            (self.ivars().on_sample)(sample, kind);
        }
    }

    unsafe impl SCStreamDelegate for Sink {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            *self.ivars().stopped.lock().unwrap_or_else(PoisonError::into_inner) = Some(error.code());
        }
    }
);

impl Sink {
    fn new(callbacks: Callbacks) -> Retained<Self> {
        let this = Self::alloc().set_ivars(callbacks);
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

/// Maps a ScreenCaptureKit failure: the permission prompt came back negative, or something broke.
fn error_of(e: &NSError, context: &'static str) -> Error {
    if e.code() == SCStreamErrorCode::UserDeclined.0 {
        Error::PermissionDenied("screen")
    } else {
        Error::platform(context, e.localizedDescription())
    }
}

fn lost(context: &'static str) -> Error {
    Error::platform(context, "ScreenCaptureKit did not answer")
}

/// The displays, windows and applications that can be captured. Asks for permission first.
pub fn content() -> Result<Retained<SCShareableContent>> {
    if !guard::screen() {
        return Err(guard::refused()); // before the system asks the user for the permission
    }
    access::request_screen();
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes valid or null pointers that live for this call; the
        // content is retained to outlive it.
        let result =
            match unsafe { Retained::retain(content) } {
                Some(content) => Ok(Unchecked(content)),
                None => Err(unsafe { error.as_ref() }
                    .map_or_else(|| lost("Listing screens"), |e| error_of(e, "Listing screens"))),
            };
        let _ = tx.send(result);
    });
    // SAFETY: the handler is copied by the callee.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &handler,
        )
    };
    Ok(rx.recv_timeout(WAIT).map_err(|_| lost("Listing screens"))??.0)
}

/// A running capture. Samples arrive on ScreenCaptureKit's queues until it is dropped.
pub struct Stream {
    stream: Retained<SCStream>,
    stopped: Stopped,
    /// What a stop that nobody asked for means: the source is gone.
    gone: fn() -> Error,
    _sink: Retained<Sink>,
}

// SAFETY: SCStream is documented as usable from any thread, and the sink only touches shared state
// behind mutexes.
unsafe impl Send for Stream {}

impl Stream {
    /// Starts the capture and waits until it runs. Every kind in `outputs` needs a handler; the
    /// kinds not wanted must not be listed.
    pub fn start(
        filter: &SCContentFilter,
        config: &SCStreamConfiguration,
        outputs: &[(SCStreamOutputType, &str)],
        gone: fn() -> Error,
        on_sample: impl Fn(&CMSampleBuffer, SCStreamOutputType) + Send + Sync + 'static,
    ) -> Result<Self> {
        let fail = |e: Retained<NSError>| error_of(&e, "Starting the screen capture");
        let stopped = Stopped::default();
        let sink = Sink::new(Callbacks { on_sample: Box::new(on_sample), stopped: stopped.clone() });
        let delegate = ProtocolObject::from_ref(&*sink);
        // SAFETY: the objects are valid for the calls; the stream retains the sink as output and delegate.
        let stream = unsafe {
            let stream =
                SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), filter, config, Some(delegate));
            for &(kind, label) in outputs {
                let queue = DispatchQueue::new(label, None);
                stream
                    .addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*sink), kind, Some(&queue))
                    .map_err(fail)?;
            }
            stream
        };
        let (tx, rx) = mpsc::channel();
        let started = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: null or valid for this call.
            let _ = tx.send(unsafe { error.as_ref() }.map(|e| error_of(e, "Starting the screen capture")));
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&started)) };
        match rx.recv_timeout(ANSWER) {
            Ok(None) => Ok(Self { stream, stopped, gone, _sink: sink }),
            Ok(Some(e)) => Err(e),
            Err(_) => Err(lost("Starting the screen capture")),
        }
    }

    /// Why the stream ended, if it did without being asked to.
    pub fn failure(&self) -> Option<Error> {
        let code = (*self.stopped.lock().unwrap_or_else(PoisonError::into_inner))?;
        Some(if code == SCStreamErrorCode::UserDeclined.0 { Error::PermissionDenied("screen") } else { (self.gone)() })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.failure().is_some() {
            return;
        }
        // Waiting makes sure that no sample arrives while the owner tears down what the closure uses.
        let (tx, rx) = mpsc::channel();
        let stopped = RcBlock::new(move |_error: *mut NSError| {
            let _ = tx.send(());
        });
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&stopped)) };
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}
