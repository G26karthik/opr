//! The application's own windows and its place in the system.

use super::Unchecked;
use crate::Result;
use block2::RcBlock;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{
    NSApplicationWillTerminateNotification, NSColor, NSStatusWindowLevel, NSView, NSWindowCollectionBehavior,
    NSWindowSharingType,
};
use objc2_foundation::{
    NSActivityOptions, NSNotification, NSNotificationCenter, NSObjectProtocol, NSProcessInfo, NSString,
};
use std::ptr::NonNull;

/// The radius of the toolbar's corners, in points.
const CORNER: f64 = 22.0;

/// Keeps the Mac and its display awake, and the application at full speed while its window is hidden (App Nap
/// slows such applications down), until dropped.
pub struct Awake(Unchecked<Retained<ProtocolObject<dyn NSObjectProtocol>>>);

pub fn keep_awake() -> Awake {
    let options = NSActivityOptions::UserInteractive | NSActivityOptions::IdleDisplaySleepDisabled;
    let reason = NSString::from_str("Recording the screen");
    Awake(Unchecked(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason)))
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the object came from beginActivity; both calls are documented as thread safe.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0.0) };
    }
}

/// Quitting from the menu, the Dock or at log-out ends the process inside AppKit: the event loop never returns.
pub fn on_quit(f: impl Fn() + 'static) {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| f());
    // SAFETY: the notification is posted on the main thread, where the application calls this, and the centre
    // keeps the block and the observer for the life of the process.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillTerminateNotification),
            None,
            None,
            &block,
        );
    }
}

/// Keeps a tool window above everything, full-screen applications included, on every desktop, with round corners.
/// No capture contains it. `view` is the window's content view.
pub fn float_window(view: u64) -> Result<()> {
    // SAFETY: the caller passes the live view of its own window, on the main thread.
    let Some(view) = (unsafe { (view as *const NSView).as_ref() }) else { return Ok(()) };
    let Some(window) = view.window() else { return Ok(()) };
    window.setLevel(NSStatusWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    // The filter of the recording misses an application that had no window on screen when it began.
    window.setSharingType(NSWindowSharingType::None);
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(CORNER);
        layer.setMasksToBounds(true);
    }
    Ok(())
}
