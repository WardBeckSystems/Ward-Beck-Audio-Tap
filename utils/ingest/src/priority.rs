// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The lowest priority for the thread that imports. Why: the audio of the Tap runs on the same processors and disks.

/// Gives this thread the lowest share of the processors, and the disk only when nobody else wants it.
#[cfg(target_os = "linux")]
pub fn lower_this_thread() {
    /// `ioprio_set`: this one thread, and the class "idle".
    const THIS_THREAD: libc::c_int = 1;
    const IDLE_CLASS: libc::c_int = 3 << 13;
    // SAFETY: both calls take numbers only. Zero is the calling thread. A refusal changes nothing.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, THIS_THREAD, 0, IDLE_CLASS);
    }
}

/// Other systems: the priority of a single thread is not changed.
#[cfg(not(target_os = "linux"))]
pub fn lower_this_thread() {}
