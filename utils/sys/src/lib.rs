// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The operating-system calls of the Tap, in one place for each OS (crate wbs-sys): signals to its own child
//! processes, a new session for a child, file locks on MXL (Media eXchange Layer) rings, symlinks, SO_REUSEPORT and the interface list.
//!
//! Why: the Tap runs on Linux, macOS and Windows. Linux and macOS use the POSIX (Portable Operating System Interface) calls. Windows has its own
//! equivalent, or does without it and tells so in the log. The applications call this crate and have no `cfg` of
//! their own. On Windows, [`loopback`] captures the audio that the computer plays (WASAPI (Windows Audio Session Application Programming Interface) loopback) for the meters;
//! on macOS, [`process_tap`] does the same with a Core Audio process tap. Both give the bytes of `parec` (convert.rs).

use std::fs::File;
use std::io;
use std::process::Command;
#[cfg(windows)]
use std::process::Stdio;

/// The POSIX SIGTERM number. Why: the callers ask a child to stop with it.
pub const SIGTERM: i32 = 15;
/// The POSIX SIGKILL number. Why: the callers stop a child that does not stop.
pub const SIGKILL: i32 = 9;

/// Sends a signal to one of the children of the Tap. Gives true on success.
///
/// Why: the Tap stops its own capture and helper processes. Windows has no SIGTERM for console programs, so both
/// signals end the process tree there (taskkill /T /F).
pub fn kill(process_id: u32, signal: i32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: a plain kill(2) on a process identifier.
        unsafe { libc::kill(process_id as libc::pid_t, signal) == 0 }
    }
    #[cfg(windows)]
    {
        let _ = signal;
        Command::new("taskkill")
            .args(["/PID", &process_id.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
}

/// Starts a child in its own session / process group. Why: a signal to the child never reaches the Tap.
pub fn new_session(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe (Python: preexec_fn=os.setsid).
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// Makes a long-running program stop when the Tap stops, also when the Tap is killed: Linux sends it SIGTERM when the
/// thread that starts it ends (PR_SET_PDEATHSIG). Start it from a thread that lives as long as the program must.
///
/// Why: `pactl subscribe` ignores a closed pipe, so it ran on after its Tap and held a client of the sound server for
/// days; each restart of a Tap left one more.
pub fn die_with_parent(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // SAFETY: prctl and getppid are async-signal-safe; nothing else runs between the fork and the execute call.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 || libc::getppid() as u32 != parent {
                    libc::_exit(0);
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// Gives the user id that `ps -u` takes (empty on Windows, which has no ps). Why: the Tap finds its own processes.
pub fn user_id() -> String {
    #[cfg(unix)]
    {
        unsafe { libc::getuid() }.to_string()
    }
    #[cfg(windows)]
    {
        String::new()
    }
}

/// Takes an exclusive, non-blocking lock on an MXL ring file (flock on Unix, LockFileEx on Windows).
/// Gives true when it has the lock. Why: two writers must not write the same ring.
pub fn try_lock_exclusive(ring_file: &File) -> bool {
    ring_file.try_lock().is_ok()
}

/// Releases the lock of an MXL ring file. Why: the writer frees the ring when it stops.
pub fn unlock(ring_file: &File) {
    let _ = ring_file.unlock();
}

/// Makes a convenience symlink. Windows needs developer mode or admin for one, so the call skips it there.
/// Why: the MXL engine links the flow folders by name.
pub fn symlink(target: &str, link: &str) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let _ = (target, link);
        Err(io::Error::new(io::ErrorKind::Unsupported, "symlinks are skipped on Windows"))
    }
}

/// Sets SO_REUSEPORT where it exists (Windows shares a multicast port through SO_REUSEADDR alone).
/// Why: many listeners share one multicast port.
pub fn reuse_port(socket: &socket2::Socket) {
    #[cfg(unix)]
    {
        let _ = socket.set_reuse_port(true);
    }
    #[cfg(windows)]
    {
        let _ = socket;
    }
}

/// Gives [(index, name)] of the network interfaces. Why: the listeners join multicast on each interface.
#[cfg(windows)]
pub fn interfaces() -> Vec<(u32, String)> {
    apkaudio_ptp::net::list_interfaces()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, index, _, _)| (index, name))
        .collect()
}

/// Gives [(index, name)] of the network interfaces, with or without an address. Why: the listeners join multicast on
/// each interface.
#[cfg(unix)]
pub fn interfaces() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    // SAFETY: if_nameindex gives a list that ends with an index of 0, and if_freenameindex frees it once.
    unsafe {
        let list = libc::if_nameindex();
        if list.is_null() {
            return found;
        }
        let mut entry = list;
        while (*entry).if_index != 0 && !(*entry).if_name.is_null() {
            let name = std::ffi::CStr::from_ptr((*entry).if_name).to_string_lossy().into_owned();
            found.push(((*entry).if_index, name));
            entry = entry.add(1);
        }
        libc::if_freenameindex(list);
    }
    found
}

/// Tells if a socket error is only its read time limit. Why: a time-out is not a fault.
pub fn is_timeout(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

/// Sleeps at most `seconds`. It stops early and gives true when `stop` is set.
/// Why: a listener loop must stop at once when the Tap stops.
pub fn wait_or_stopped(stop: &std::sync::atomic::AtomicBool, seconds: f64) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds.max(0.0));
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= end {
            return false;
        }
        std::thread::sleep((end - now).min(std::time::Duration::from_millis(50)));
    }
}

mod multicast_interface;
pub use multicast_interface::{find_interface, interface_setting, version_4_interfaces, ChosenInterface};

/// The conversion of captured frames to s16le at 48 kHz (Windows and macOS use it; built on all OSes for its test).
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod convert;

/// The WASAPI loopback capture (Windows only).
#[cfg(windows)]
pub mod loopback;

/// The Core Audio process-tap capture (macOS 14.2 or later only).
#[cfg(target_os = "macos")]
pub mod process_tap;

/// The unit test of `die_with_parent`.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    /// Checks that the program gets SIGTERM when the thread that started it ends.
    #[test]
    fn the_program_ends_with_its_starter() {
        let mut child = std::thread::spawn(|| {
            let mut command = Command::new("sleep");
            command.arg("30");
            die_with_parent(&mut command);
            command.spawn().expect("sleep")
        })
        .join()
        .expect("the starter");
        assert_eq!(child.wait().expect("its end").signal(), Some(SIGTERM));
    }
}
