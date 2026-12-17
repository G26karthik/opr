//! A recording starts threads that join the Windows multimedia scheduler. Leaving that registration
//! open when the thread ends costs the process one handle each time, a slow climb over a long session.
#![cfg(windows)]

use opr_engine::{
    camera::CameraLayout,
    platform::{self, Quality, Resolution, Source, VideoRequest},
    session::{Config, Recorder},
};
use std::{collections::BTreeMap, thread, time::Duration};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessHandleCount(process: isize, count: *mut u32) -> i32;
    fn GetCurrentProcessId() -> u32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buf: *mut u8, len: u32, needed: *mut u32) -> i32;
    fn NtQueryObject(handle: isize, class: u32, buf: *mut u8, len: u32, needed: *mut u32) -> i32;
}

fn handles() -> u32 {
    let mut count = 0;
    assert_ne!(unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) }, 0);
    count
}

#[test]
fn threads_that_prioritize_themselves_leave_no_handle_behind() {
    // The first registrations also start the scheduler's own connection.
    thread::spawn(opr_engine::platform::prioritize_thread).join().unwrap();
    let before = handles();
    for _ in 0..40 {
        thread::spawn(opr_engine::platform::prioritize_thread).join().unwrap();
    }
    let grown = handles().saturating_sub(before);
    assert!(grown < 5, "40 threads left {grown} handles open");
}

/// This process's open handles by object type, for the failure message of a count that grows.
fn by_type() -> BTreeMap<String, u32> {
    const EXTENDED_HANDLES: u32 = 64;
    const OBJECT_TYPE: u32 = 2;
    let mut table = vec![0u8; 1 << 24];
    // The table lists the handles of every process; it grows between calls.
    while unsafe { NtQuerySystemInformation(EXTENDED_HANDLES, table.as_mut_ptr(), table.len() as u32, &mut 0) } < 0 {
        table.resize(table.len() * 2, 0);
    }
    let word = |at: usize| usize::from_ne_bytes(table[at..at + 8].try_into().unwrap());
    let pid = unsafe { GetCurrentProcessId() } as usize;
    let mut kinds = BTreeMap::new();
    // 16 byte header, then entries of 40 bytes: object, process id, handle value, ...
    for entry in 0..word(0) {
        let at = 16 + entry * 40;
        if word(at + 8) != pid {
            continue;
        }
        let mut info = [0u8; 512];
        let status = unsafe { NtQueryObject(word(at + 16) as isize, OBJECT_TYPE, info.as_mut_ptr(), 512, &mut 0) };
        let name = if status < 0 {
            "closed meanwhile".into()
        } else {
            // A UNICODE_STRING: length, capacity, padding, pointer into the same buffer.
            let len = u16::from_ne_bytes([info[0], info[1]]) as usize / 2;
            let text = usize::from_ne_bytes(info[8..16].try_into().unwrap()) as *const u16;
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
        };
        *kinds.entry(name).or_insert(0) += 1;
    }
    kinds
}

fn record_a_moment() {
    let request = VideoRequest {
        source: Source::Display(platform::displays().unwrap().remove(0).id),
        quality: Quality::Automatic,
        resolution: Resolution::P720,
        fps: 30,
        cursor: false,
        software: false,
    };
    let output = std::env::temp_dir().join(format!("opr-handles-{}.mp4", std::process::id()));
    let _ = std::fs::remove_file(&output);
    let recorder = Recorder::start(Config {
        output,
        fps: 30,
        quality: Quality::Automatic,
        audio_bitrate: None,
        countdown: Default::default(),
        video: Box::new(move || platform::open_video(&request)),
        camera: None,
        layout: CameraLayout::default(),
        microphone: None,
        system_audio: Some(Box::new(platform::open_system_audio)),
        aac: Box::new(platform::aac_encoder),
        cancel: Default::default(),
    })
    .unwrap();
    thread::sleep(Duration::from_millis(300));
    for file in recorder.stop().unwrap().files {
        let _ = std::fs::remove_file(file);
    }
}

#[test]
#[ignore = "records the screen and the system sound 55 times"]
fn recordings_leave_at_most_one_alpc_port_each() {
    // The Windows capture API opens one ALPC port per capture item and keeps it until the process
    // ends (measured: 150 recordings, 150 ports; creating the item alone does the same). Anything
    // beyond that is ours. The first recordings also load the drivers, with their own ports.
    for _ in 0..5 {
        record_a_moment();
    }
    let before = by_type();
    for _ in 0..50 {
        record_a_moment();
    }
    let ports = |kinds: &BTreeMap<String, u32>| kinds.get("ALPC Port").copied().unwrap_or(0);
    let (before, after) = (ports(&before), ports(&by_type()));
    assert!(after <= before + 50, "50 recordings left {} ports open", after - before);
}
