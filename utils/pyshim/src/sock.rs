// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The socket and OS-error helpers with Python semantics: the exception names, str(OSError), if_nameindex,
//! inet_ntop and Event.wait.
//!
//! Why: the JSON and the messages of aoip / testpoint must be byte-identical to the Python. Why a separate file:
//! the socket helpers are one job. The Python value helpers that aoip / testpoint also use are in values.rs, and
//! this file re-exports them.

use std::io;

pub use crate::values::{
    decode_ascii, float_repr, fmt_g, fsum_neumaier, int_of, is_digits, is_space, max2, max_of, min_of, parse_float, parse_int, round,
    split_ws, split_ws_once, str_of, strip, truthy,
};

/// Gives the Python exception class name of an OSError with this errno. Why: the listener reports errors as Python did.
pub fn exc_class(e: &io::Error) -> &'static str {
    #[cfg(windows)]
    return match e.kind() {
        io::ErrorKind::PermissionDenied => "PermissionError",
        io::ErrorKind::ConnectionRefused => "ConnectionRefusedError",
        io::ErrorKind::ConnectionReset => "ConnectionResetError",
        io::ErrorKind::ConnectionAborted => "ConnectionAbortedError",
        io::ErrorKind::BrokenPipe => "BrokenPipeError",
        io::ErrorKind::TimedOut => "TimeoutError",
        io::ErrorKind::NotFound => "FileNotFoundError",
        io::ErrorKind::AlreadyExists => "FileExistsError",
        io::ErrorKind::Interrupted => "InterruptedError",
        io::ErrorKind::WouldBlock => "BlockingIOError",
        _ => "OSError",
    };
    #[cfg(unix)]
    match e.raw_os_error() {
        Some(libc::EPERM) | Some(libc::EACCES) => "PermissionError",
        Some(libc::ECONNREFUSED) => "ConnectionRefusedError",
        Some(libc::ECONNRESET) => "ConnectionResetError",
        Some(libc::ECONNABORTED) => "ConnectionAbortedError",
        Some(libc::EPIPE) | Some(libc::ESHUTDOWN) => "BrokenPipeError",
        Some(libc::ETIMEDOUT) => "TimeoutError",
        Some(libc::ENOENT) => "FileNotFoundError",
        Some(libc::EEXIST) => "FileExistsError",
        Some(libc::EINTR) => "InterruptedError",
        Some(libc::EAGAIN) | Some(libc::EALREADY) | Some(libc::EINPROGRESS) => "BlockingIOError",
        Some(libc::ECHILD) => "ChildProcessError",
        Some(libc::EISDIR) => "IsADirectoryError",
        Some(libc::ENOTDIR) => "NotADirectoryError",
        Some(libc::ESRCH) => "ProcessLookupError",
        None if e.kind() == io::ErrorKind::TimedOut => "TimeoutError",
        _ => "OSError",
    }
}

/// Gives str(OSError): "[Errno 98] Address already in use" (or "timed out" for socket timeouts).
/// Why: the listener reports errors as Python did.
pub fn os_error(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(n) => {
            let s = io::Error::from_raw_os_error(n).to_string();
            let msg = s.split(" (os error").next().unwrap_or(&s).to_string();
            format!("[Errno {}] {}", n, msg)
        }
        None => {
            if e.kind() == io::ErrorKind::TimedOut || e.kind() == io::ErrorKind::WouldBlock {
                return "timed out".into();
            }
            let s = e.to_string();
            if let Some(rest) = s.strip_prefix("failed to lookup address information: ") {
                let code = match rest {
                    "Temporary failure in name resolution" => -3,
                    "Name or service not known" => -2,
                    "No address associated with hostname" => -5,
                    _ => -2,
                };
                return format!("[Errno {}] {}", code, rest);
            }
            s
        }
    }
}

/// Tells if Python reports the error as socket.timeout on a socket with a timeout. Why: a timeout is not a fault.
pub fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// Gives socket.if_nameindex(): [(index, name)]. Why: the listener joins multicast on each interface.
#[cfg(windows)]
pub fn if_nameindex() -> Vec<(u32, String)> {
    wbs_sys::interfaces()
}

/// Gives socket.if_nameindex(): [(index, name)]. Why: the listener joins multicast on each interface.
#[cfg(unix)]
pub fn if_nameindex() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let p = libc::if_nameindex();
        if p.is_null() {
            return out;
        }
        let mut q = p;
        while (*q).if_index != 0 && !(*q).if_name.is_null() {
            let name = std::ffi::CStr::from_ptr((*q).if_name).to_string_lossy().into_owned();
            out.push(((*q).if_index, name));
            q = q.add(1);
        }
        libc::if_freenameindex(p);
    }
    out
}

// The C inet_ntop: ntop gives the same text as Python socket.inet_ntop.
#[cfg(unix)]
extern "C" {
    fn inet_ntop(af: libc::c_int, src: *const libc::c_void, dst: *mut libc::c_char, size: libc::socklen_t) -> *const libc::c_char;
}

/// Gives socket.inet_ntop for a 4- or 16-byte address. Why: the PTP and SAP reports show addresses as Python did.
#[cfg(windows)]
pub fn ntop(raw: &[u8]) -> String {
    match raw.len() {
        4 => std::net::Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]).to_string(),
        16 => {
            let mut b = [0u8; 16];
            b.copy_from_slice(raw);
            std::net::Ipv6Addr::from(b).to_string()
        }
        _ => String::new(),
    }
}

/// Gives socket.inet_ntop for a 4- or 16-byte address. Why: the PTP and SAP reports show addresses as Python did.
#[cfg(unix)]
pub fn ntop(raw: &[u8]) -> String {
    let (af, len) = if raw.len() == 16 { (libc::AF_INET6, 16) } else { (libc::AF_INET, 4) };
    let mut buf = [0 as libc::c_char; 64];
    unsafe {
        let r = inet_ntop(af, raw.as_ptr() as *const libc::c_void, buf.as_mut_ptr(), buf.len() as _);
        if r.is_null() {
            let _ = len;
            return String::new();
        }
        std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    }
}

/// Sleeps max. `secs`. It stops early and gives true when `stop` is set (Python Event.wait).
/// Why: a listener loop must stop at once when the Tap stops.
pub fn wait(stop: &std::sync::atomic::AtomicBool, secs: f64) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs.max(0.0));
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
