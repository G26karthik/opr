use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Failures the session or the UI reacts to differently. Anything else is `Platform`.
#[derive(Debug)]
pub enum Error {
    /// The OS refused access; the string names what ("camera", "microphone", "screen").
    PermissionDenied(&'static str),
    /// A device vanished or was taken over by another application.
    DeviceLost(&'static str),
    /// The recorded window was closed or the display was disconnected.
    SourceClosed,
    /// Linux: the connection to the desktop's services broke. Nobody can say any more whether the user has stopped the sharing.
    DesktopLost,
    /// The encoder switched to different stream parameters; the file ends here and a new one starts.
    StreamChanged,
    /// No H.264 encoder can be used: no hardware encoder and no OpenH264 library (Linux). The application offers the download.
    NoEncoder,
    /// This backend cannot run here; the caller should try the next one.
    Unsupported(String),
    Io(std::io::Error),
    Platform {
        context: &'static str,
        detail: String,
    },
}

impl Error {
    pub fn platform(context: &'static str, detail: impl fmt::Display) -> Self {
        Self::Platform { context, detail: detail.to_string() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Only macOS asks for this one.
            Self::PermissionDenied("screen") => write!(
                f,
                "macOS does not let OPR record the screen yet. Allow OPR in System Settings, Privacy & Security, \
                 Screen Recording. Then open OPR again."
            ),
            Self::PermissionDenied(what) => {
                write!(f, "Access to the {what} was denied. Allow it in the system privacy settings.")
            }
            Self::DeviceLost(what) => write!(f, "The {what} was disconnected or is in use by another application."),
            Self::SourceClosed => write!(f, "The recorded window or display is no longer available."),
            Self::DesktopLost => write!(f, "The connection to the desktop was lost."),
            Self::StreamChanged => write!(f, "The video format changed, so the recording continues in a new file."),
            Self::NoEncoder => write!(f, "This computer has no H.264 video encoder that OPR can use."),
            Self::Unsupported(why) => write!(f, "Not supported on this computer: {why}"),
            Self::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => write!(f, "The disk is full."),
            Self::Io(e) => write!(f, "The video file could not be written: {e}"),
            Self::Platform { context, detail } => write!(f, "{context} failed: {detail}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
