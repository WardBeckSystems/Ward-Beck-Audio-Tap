// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The named thread: each thread of the Tap starts with a name `<module>-<job>`.
//!
//! Why a separate file: to start a named thread is one job. The CM444 COMPUTER SPREAD (Computer.WBSps.ca) groups the
//! threads by name. A thread without a name shows as `ward-beck-audio`, and its load cannot be told apart
//! (Computer.WBSps.ca#2). host/tests/thread_names.rs runs the Tap and fails when more than 2 threads carry the process
//! name (Ward-Beck-Audio-Tap#29).

use std::thread::JoinHandle;

/// The longest name that Linux keeps (`/proc/<process identifier>/task/<thread identifier>/comm` holds 15 bytes and a
/// NUL (the null character)).
pub const NAME_MAXIMUM: usize = 15;

/// Starts `body` on a new thread with the name `name`, as `std::thread::spawn` does.
/// A name longer than 15 bytes is cut at a character boundary, so that the SPREAD shows the same name that we give.
/// If the thread cannot start, it writes an error to the log and panics (as `std::thread::spawn`).
///
/// Why: the SPREAD groups the threads by name. Use it in place of `std::thread::spawn`.
pub fn spawn_named<Body, Output>(name: &str, body: Body) -> JoinHandle<Output>
where
    Body: FnOnce() -> Output + Send + 'static,
    Output: Send + 'static,
{
    let name = short_name(name);
    match std::thread::Builder::new().name(name.clone()).spawn(body) {
        Ok(handle) => handle,
        Err(spawn_error) => {
            wbs_log::error("thread", &format!("the thread {name} did not start: {spawn_error}"));
            panic!("failed to spawn thread {name}: {spawn_error}");
        }
    }
}

/// Gives the name cut to 15 bytes at a character boundary.
/// Why: Linux cuts the name itself at 15 bytes, and could cut a character in two.
pub fn short_name(name: &str) -> String {
    let mut end = name.len().min(NAME_MAXIMUM);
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
        let handle = spawn_named("test-named", || std::thread::current().name().map(str::to_string));
        assert_eq!(handle.join().unwrap().as_deref(), Some("test-named"));
    }

    #[test]
    fn a_long_name_is_cut_to_15_bytes() {
        assert_eq!(short_name("discovery-nmos-registrar"), "discovery-nmos-");
        assert_eq!(short_name("mxl-meter"), "mxl-meter");
        assert_eq!(short_name("ééééééééé"), "ééééééé");
    }
}
