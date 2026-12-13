// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The named thread: each thread of the Tap starts with a name `<module>-<job>`.
//!
//! Why a separate file: to start a named thread is one job. The CM444 COMPUTER SPREAD (Computer.WBSps.ca) groups the
//! threads by name. A thread without a name shows as `ward-beck-audio`, and its load cannot be told apart
//! (Computer.WBSps.ca#2). host/tests/thread_names.rs runs the Tap and fails when more than 2 threads carry the process
//! name (Ward-Beck-Audio-Tap#29).

use std::thread::JoinHandle;

/// The longest name that Linux keeps (`/proc/<pid>/task/<tid>/comm` holds 15 bytes and a NUL).
pub const NAME_MAX: usize = 15;

/// Starts `f` on a new thread with the name `name`, as `std::thread::spawn` does.
/// A name longer than 15 bytes is cut at a character boundary, so that the SPREAD shows the same name that we give.
/// If the thread cannot start, it writes an error to the log and panics (as `std::thread::spawn`).
///
/// Why: the SPREAD groups the threads by name. Use it in place of `std::thread::spawn`.
pub fn spawn_named<F, T>(name: &str, f: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let name = short_name(name);
    match std::thread::Builder::new().name(name.clone()).spawn(f) {
        Ok(h) => h,
        Err(e) => {
            wbs_log::error("thread", &format!("the thread {name} did not start: {e}"));
            panic!("failed to spawn thread {name}: {e}");
        }
    }
}

/// Gives the name cut to 15 bytes at a character boundary.
/// Why: Linux cuts the name itself at 15 bytes, and could cut a character in two.
pub fn short_name(name: &str) -> String {
    let mut end = name.len().min(NAME_MAX);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_has_its_name() {
        let h = spawn_named("test-named", || std::thread::current().name().map(str::to_string));
        assert_eq!(h.join().unwrap().as_deref(), Some("test-named"));
    }

    #[test]
    fn a_long_name_is_cut_to_15_bytes() {
        assert_eq!(short_name("discovery-nmos-registrar"), "discovery-nmos-");
        assert_eq!(short_name("mxl-meter"), "mxl-meter");
        assert_eq!(short_name("ééééééééé"), "ééééééé");
    }
}
