//! A recording starts threads that join the Windows multimedia scheduler. Leaving that registration
//! open when the thread ends costs the process one handle each time, a slow climb over a long session.
#![cfg(windows)]

use std::thread;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn GetProcessHandleCount(process: isize, count: *mut u32) -> i32;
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
