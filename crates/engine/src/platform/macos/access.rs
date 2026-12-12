//! Privacy permissions (TCC).

use crate::{Error, Result};
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaType};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use std::sync::mpsc;

/// Shows the system prompt the first time. The answer does not arrive here: the next
/// ScreenCaptureKit call fails with a permission error until the user has allowed the app.
pub fn request_screen() {
    if !CGPreflightScreenCaptureAccess() {
        CGRequestScreenCaptureAccess();
    }
}

/// Camera or microphone access. A question the user has not answered yet is asked, and this waits
/// for the answer; the handler runs on an arbitrary queue, so the caller's thread may be the main thread.
pub fn request_av(media: &AVMediaType, what: &'static str) -> Result<()> {
    // SAFETY: plain AVFoundation class methods; the handler outlives the call because the block is
    // copied by AVFoundation.
    let granted = match unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) } {
        AVAuthorizationStatus::Authorized => true,
        AVAuthorizationStatus::NotDetermined => {
            let (tx, rx) = mpsc::channel();
            let answer = RcBlock::new(move |granted: Bool| {
                let _ = tx.send(granted.as_bool());
            });
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &answer) };
            rx.recv().unwrap_or(false)
        }
        _ => false,
    };
    if granted { Ok(()) } else { Err(Error::PermissionDenied(what)) }
}
