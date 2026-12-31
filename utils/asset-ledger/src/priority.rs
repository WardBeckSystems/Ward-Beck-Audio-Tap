// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Puts the scrubber behind everything else that uses the processor and the disk. Only Linux has what this needs; elsewhere the
//! limit of bytes for each second (`Settings`) is all that holds it back.

use std::fs::File;

/// Gives the calling thread the lowest processor priority, and the disk only when nobody else wants it. It cannot be taken back:
/// use a thread that only scrubs. An error is the reason why it is not so.
///
/// The disk part works with the BFQ (Budget Fair Queueing) scheduler of the kernel; others ignore it.
pub fn take_lowest_priority() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        /// From linux/ioprio.h: one process or thread, and the class "idle" in the upper bits.
        const ONE_THREAD: libc::c_long = 1;
        const IDLE: libc::c_long = 3 << 13;
        let failed = |result: i64, what: &str| if result < 0 { Err(format!("{what}: {}", std::io::Error::last_os_error())) } else { Ok(()) };
        // On Linux the 0 stands for the calling thread, in both calls.
        failed(i64::from(unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) }), "processor priority")?;
        #[allow(clippy::useless_conversion)] // the type is another one on a computer of 32 bits
        failed(i64::from(unsafe { libc::syscall(libc::SYS_ioprio_set, ONE_THREAD, 0 as libc::c_long, IDLE) }), "disk priority")?;
    }
    Ok(())
}

/// Asks the system to drop what it keeps of the file in memory. It is a wish: what is not on the disk yet stays, and a disk of its
/// own memory (a controller, a network drive) can still answer from there.
pub(crate) fn forget_cached(file: &File) {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    #[cfg(not(target_os = "linux"))]
    let _ = file;
}
