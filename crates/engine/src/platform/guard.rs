//! What a test build may look at of this computer. A release has no such limit: every answer there is yes.
//!
//! - Every `cargo test` build (feature `test-guard`, which the crates turn on for themselves as a dev-dependency) reaches
//!   the camera, microphone, system sound, screen and other programs' windows only on a computer that is nobody's: a CI
//!   machine, or after its owner said so with `OPR_TEST_DEVICES=1`.
//! - The application that scripts drive (feature `test-devices`) never reaches them, whatever the environment says.
//!
//! Both may look at their own windows and at those a harness made for them: class names that start with `opr_test_`.
//! The functions that ask the system ask here first, so a test that forgets to is refused, not served.

/// Camera, microphone, system sound, and what the system's own sharing dialog offers.
pub(crate) fn devices() -> bool {
    if cfg!(feature = "test-devices") {
        return false;
    }
    !cfg!(any(test, feature = "test-guard"))
        || ["GITHUB_ACTIONS", "OPR_TEST_DEVICES"].iter().any(|v| std::env::var_os(v).is_some())
}

/// Pictures of a display, and the pointer.
pub(crate) fn screen() -> bool {
    devices() || !cfg!(feature = "test-devices") && own_x_server()
}

/// `tools/check.py` runs the Linux tests in an X server made for them (Xvfb) and names it: nobody's screen.
pub(crate) fn own_x_server() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("OPR_TEST_DISPLAY").is_some_and(|d| std::env::var_os("DISPLAY") == Some(d))
}

/// A window: `pid` and `class` of its owner. Nothing else of it, its title included, is read before this says yes.
#[cfg_attr(target_os = "macos", allow(dead_code))] // there the whole list is refused, see sck.rs
pub(crate) fn window(pid: u32, class: impl FnOnce() -> String) -> bool {
    screen() || pid == std::process::id() || class().starts_with("opr_test_")
}

/// Why something was refused.
pub(crate) fn refused() -> crate::Error {
    crate::Error::Unsupported("a test build may not look at this (platform/guard.rs)".into())
}

#[cfg(all(test, feature = "test-devices"))]
mod tests {
    use super::*;

    #[test]
    fn the_driven_application_has_no_permission_to_give() {
        assert!(!devices() && !screen());
        assert!(window(std::process::id(), String::new), "its own");
        assert!(window(1, || "opr_test_marker".into()), "the harness's");
        assert!(!window(1, || "Chrome_WidgetWin_1".into()), "anybody else's");
    }
}
