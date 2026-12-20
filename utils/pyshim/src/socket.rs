// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The socket and OS (operating system) error helpers with Python semantics: the exception names, the Python string
//! conversion of an OSError, if_nameindex,
//! inet_ntop and Event.wait.
//!
//! Why: the JSON (JavaScript Object Notation) and the messages of aoip / testpoint must be byte-identical to the Python. Why a separate file:
//! the socket helpers are one job. The Python value helpers that aoip / testpoint also use are in values.rs, and
//! this file re-exports them.

use std::io;

pub use crate::values::{
    decode_ascii, float_repr, format_general, fsum_neumaier, integer_of, is_digits, is_space, maximum_of, maximum_of_two, minimum_of,
    parse_float, parse_int, round, split_whitespace, split_whitespace_once, str_of, strip, truthy,
};

/// Gives the Python exception class name of an OSError with this errno. Why: the listener reports errors as Python did.
pub fn exception_class(error: &io::Error) -> &'static str {
    #[cfg(windows)]
    return match error.kind() {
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
    match error.raw_os_error() {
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
        None if error.kind() == io::ErrorKind::TimedOut => "TimeoutError",
        _ => "OSError",
    }
}

/// Gives the Python string of an OSError: "[Errno 98] Address already in use" (or "timed out" for socket timeouts).
/// Why: the listener reports errors as Python did.
pub fn os_error(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(error_number) => {
            let text = io::Error::from_raw_os_error(error_number).to_string();
            let message = text.split(" (os error").next().unwrap_or(&text).to_string();
            format!("[Errno {}] {}", error_number, message)
        }
        None => {
            if error.kind() == io::ErrorKind::TimedOut || error.kind() == io::ErrorKind::WouldBlock {
                return "timed out".into();
            }
            let text = error.to_string();
            if let Some(rest) = text.strip_prefix("failed to lookup address information: ") {
                let code = match rest {
                    "Temporary failure in name resolution" => -3,
                    "Name or service not known" => -2,
                    "No address associated with hostname" => -5,
                    _ => -2,
                };
                return format!("[Errno {}] {}", code, rest);
            }
            text
        }
    }
}

/// Tells if Python reports the error as socket.timeout on a socket with a timeout. Why: a timeout is not a fault.
pub fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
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
        let list = libc::if_nameindex();
        if list.is_null() {
            return out;
        }
        let mut entry = list;
        while (*entry).if_index != 0 && !(*entry).if_name.is_null() {
            let name = std::ffi::CStr::from_ptr((*entry).if_name).to_string_lossy().into_owned();
            out.push(((*entry).if_index, name));
            entry = entry.add(1);
        }
        libc::if_freenameindex(list);
    }
    out
}

// The C inet_ntop: ntop gives the same text as Python socket.inet_ntop.
#[cfg(unix)]
extern "C" {
    fn inet_ntop(address_family: libc::c_int, source: *const libc::c_void, destination: *mut libc::c_char, size: libc::socklen_t) -> *const libc::c_char;
}

/// Gives socket.inet_ntop for a 4- or 16-byte address. Why: the PTP (Precision Time Protocol) and SAP (Session Announcement Protocol) reports show
/// addresses as Python did.
#[cfg(windows)]
pub fn ntop(raw: &[u8]) -> String {
    match raw.len() {
        4 => std::net::Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]).to_string(),
        16 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(raw);
            std::net::Ipv6Addr::from(octets).to_string()
        }
        _ => String::new(),
    }
}

/// Gives socket.inet_ntop for a 4- or 16-byte address. Why: the PTP and SAP reports show addresses as Python did.
#[cfg(unix)]
pub fn ntop(raw: &[u8]) -> String {
    let (address_family, address_length) = if raw.len() == 16 { (libc::AF_INET6, 16) } else { (libc::AF_INET, 4) };
    let mut text_buffer = [0 as libc::c_char; 64];
    unsafe {
        let written = inet_ntop(address_family, raw.as_ptr() as *const libc::c_void, text_buffer.as_mut_ptr(), text_buffer.len() as _);
        if written.is_null() {
            let _ = address_length;
            return String::new();
        }
        std::ffi::CStr::from_ptr(text_buffer.as_ptr()).to_string_lossy().into_owned()
    }
}

/// Sleeps at most `seconds`. It stops early and gives true when `stop` is set (Python Event.wait).
/// Why: a listener loop must stop at once when the Tap stops.
pub fn wait(stop: &std::sync::atomic::AtomicBool, seconds: f64) -> bool {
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
