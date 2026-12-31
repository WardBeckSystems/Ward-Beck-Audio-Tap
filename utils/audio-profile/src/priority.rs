// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lowest priority for the thread that measures. Why: the audio of the Tap goes first, also on the disk.
//!
//! It works as well as the system allows: a refusal is no error, the measurement is then only less polite.

/// Gives the calling thread the lowest priority for the processor and, where the system has one, for the disk.
/// It cannot be raised again, so call it on a thread that only measures.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn lower_this_thread() {
    /// From linux/ioprio.h, which libc does not have: one process or thread, and the class "only when idle".
    const ONE_THREAD: libc::c_long = 1;
    const IDLE_CLASS: libc::c_long = 3 << 13;
    // SAFETY: both calls take plain numbers. On Linux, 0 is the calling thread for both.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, ONE_THREAD, 0 as libc::c_long, IDLE_CLASS);
    }
}

#[cfg(target_os = "macos")]
pub fn lower_this_thread() {
    // SAFETY: the call takes plain numbers. 0 is the calling thread for PRIO_DARWIN_THREAD.
    unsafe {
        libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG);
    }
}

#[cfg(windows)]
pub fn lower_this_thread() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
    }
    /// From winbase.h: the lowest priority for the processor and the disk.
    const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
    // SAFETY: the handle that GetCurrentThread gives is always valid for the calling thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", windows)))]
pub fn lower_this_thread() {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn only_the_calling_thread_gets_the_lowest_priority() {
        // SAFETY: the call takes plain numbers; 0 is the calling thread.
        let priority = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let before = priority();
        let lowered = std::thread::spawn(move || {
            super::lower_this_thread();
            priority()
        });
        assert_eq!(lowered.join().unwrap(), 19);
        assert_eq!(priority(), before);
    }
}
