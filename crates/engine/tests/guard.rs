//! A test build looks at nothing of the user's (src/platform/guard.rs), also through the engine's public functions and
//! without `cfg(test)`. Runs only where a broken guard would show nobody anything: on a CI machine, or in
//! `tools/check.py`'s own X server. The child it starts has the permission of neither.

use opr_engine::{
    Error,
    platform::{self, Quality, Source, VideoRequest},
};
use std::process::Command;

const CHILD: &str = "OPR_TEST_GUARD_CHILD";

#[test]
fn without_permission_there_is_nothing_to_see_or_hear() {
    if std::env::var_os(CHILD).is_none() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() && std::env::var_os("OPR_TEST_DISPLAY").is_none() {
            return eprintln!("skipped: runs on a CI machine or in check.py's X server");
        }
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "without_permission_there_is_nothing_to_see_or_hear", "--nocapture"])
            .env(CHILD, "1")
            .env_remove("GITHUB_ACTIONS")
            .env_remove("OPR_TEST_DEVICES")
            .env_remove("OPR_TEST_DISPLAY")
            .env("PULSE_SERVER", "unix:/nonexistent") // a broken guard reaches no sound server either
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    assert!(platform::cameras().unwrap().is_empty() && platform::microphones().unwrap().is_empty());
    assert!(matches!(platform::open_camera(""), Err(Error::DeviceLost("camera"))));
    assert!(matches!(platform::open_microphone("", false), Err(Error::DeviceLost("microphone"))));
    assert!(matches!(platform::open_system_audio(), Err(Error::DeviceLost("audio device"))));
    assert!(platform::pointer().is_none());
    assert!(platform::windows().unwrap_or_default().is_empty(), "no window but its own and the harness's");
    // macOS refuses to list even the displays.
    for display in platform::displays().unwrap_or_default() {
        assert!(platform::screenshot(&display.id).is_err(), "a picture of {}", display.name);
        let request = VideoRequest {
            source: Source::Display(display.id),
            quality: Quality::Automatic,
            resolution: Default::default(),
            fps: 30,
            cursor: false,
            software: true,
            codec: Default::default(),
        };
        assert!(platform::open_video(&request).is_err(), "a recording of {}", display.name);
    }
}
