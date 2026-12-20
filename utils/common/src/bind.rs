// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The control ports bind again: a module port that is taken when the Tap starts is tried again each 30 seconds, until it is
//! free.
//!
//! Why: Ember+ (:9000), IS-12 (:9014), ST 2138 (:9015), RPC (Remote Procedure Call) (:9016) and OSC (Open Sound Control) (:9017) each bound once at the start. When a
//! test Tap or the old instance still held a port for a moment, the protocol stayed off all day (business case audit
//! 2026-12-18, R2 and F7; Ward-Beck-Audio-Tap#74). Each module now binds through `keep_bound`, and its API (Application Programming Interface) shows
//! `serving` and `port_taken` (its face says PORT TAKEN meanwhile).
//!
//! The log gets one line for each change: the port off (with the reason), and the module's own line when it serves.

use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The time between two tries. 30 seconds: not faster, so that a port that stays taken costs nothing (#74, review).
pub const RETRY: Duration = Duration::from_secs(30);

/// Where a port stands.
#[derive(Debug, Clone, PartialEq)]
enum Stand {
    /// Bound and served.
    Serving,
    /// Not bound yet: the error of the last try, and if it was "Address already in use".
    Off { error: String, taken: bool },
}

/// One port of a module, bound or tried again. Why: the module's status reads it.
#[derive(Debug)]
pub struct Binding {
    port: u16,
    local: bool,
    stand: Mutex<Stand>,
}

impl Binding {
    fn stand(&self) -> Stand {
        self.stand.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    /// Gives (port, this machine only) while served, else None. Why: the modules' `serving()`.
    pub fn served(&self) -> Option<(u16, bool)> {
        (self.stand() == Stand::Serving).then_some((self.port, self.local))
    }

    /// True while bound. Why: the status and the devices list.
    pub fn serving(&self) -> bool {
        self.served().is_some()
    }

    /// True while the last try found the port in use. Why: the face says PORT TAKEN.
    pub fn port_taken(&self) -> bool {
        matches!(self.stand(), Stand::Off { taken: true, .. })
    }

    /// The error of the last try, while off. Why: the status says why.
    pub fn error(&self) -> Option<String> {
        match self.stand() {
            Stand::Off { error, .. } => Some(error),
            Stand::Serving => None,
        }
    }

    /// `{"serving", "port_taken", "port_error"}` for a module's status. Why: each module shows the same three.
    pub fn json(&self) -> Value {
        json!({"serving": self.serving(), "port_taken": self.port_taken(), "port_error": self.error()})
    }
}

/// Binds with `bind` now, and hands what it bound to `serve` (which starts the module's server threads and logs its
/// own "on :port" line). When `bind` fails, it logs one line and tries again each `RETRY` on a thread of its own, until
/// it binds; a new reason is logged again, the same reason is not.
///
/// - `tag`: the log tag ("OSC"); `what`: the name in the log line ("OSC").
/// - `port`, `local`: what `Binding::served` gives (this machine only, or every interface).
///
/// Why: the five control ports bind through it (Tap #74).
pub fn keep_bound<Bound, Binder, Server>(tag: &'static str, what: &str, port: u16, local: bool, bind: Binder, serve: Server) -> Arc<Binding>
where
    Bound: Send + 'static,
    Binder: FnMut() -> std::io::Result<Bound> + Send + 'static,
    Server: FnOnce(Bound) + Send + 'static,
{
    keep_bound_every(RETRY, tag, what, port, local, bind, serve)
}

/// `keep_bound` with another period. Why: the tests do not wait 30 seconds.
pub fn keep_bound_every<Bound, Binder, Server>(every: Duration, tag: &'static str, what: &str, port: u16, local: bool, mut bind: Binder, serve: Server) -> Arc<Binding>
where
    Bound: Send + 'static,
    Binder: FnMut() -> std::io::Result<Bound> + Send + 'static,
    Server: FnOnce(Bound) + Send + 'static,
{
    let off = |bind_error: &std::io::Error| Stand::Off { error: bind_error.to_string(), taken: bind_error.kind() == std::io::ErrorKind::AddrInUse };
    let first = bind();
    let binding = Arc::new(Binding {
        port,
        local,
        stand: Mutex::new(match &first {
            Ok(_) => Stand::Serving,
            Err(bind_error) => off(bind_error),
        }),
    });
    let bind_error = match first {
        Ok(bound) => {
            serve(bound);
            return binding;
        }
        Err(bind_error) => bind_error,
    };
    let what = what.to_string();
    let say = move |bind_error: &std::io::Error| wbs_log::warn(tag, &format!("{what} off: :{port}: {bind_error}; trying again each {} s", every.as_secs_f64()));
    say(&bind_error);
    let mut last = bind_error.to_string();
    let me = binding.clone();
    crate::spawn_named(&format!("{}-bind", tag.to_ascii_lowercase().replace(' ', "")), move || loop {
        std::thread::sleep(every);
        match bind() {
            Ok(bound) => {
                *me.stand.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Stand::Serving;
                serve(bound);
                return;
            }
            Err(bind_error) => {
                if bind_error.to_string() != last {
                    say(&bind_error);
                    last = bind_error.to_string();
                }
                *me.stand.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = off(&bind_error);
            }
        }
    });
    binding
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    /// A port taken at the start serves soon after it is freed, and says PORT TAKEN until then.
    #[test]
    fn a_taken_port_binds_when_freed() {
        let holder = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = holder.local_addr().unwrap().port();
        let binding = keep_bound_every(
            Duration::from_millis(50),
            "TEST",
            "test",
            port,
            true,
            move || TcpListener::bind(("127.0.0.1", port)),
            |listener| {
                std::thread::spawn(move || for _ in listener.incoming() {});
            },
        );
        assert!(!binding.serving() && binding.port_taken() && binding.served().is_none());
        assert_eq!(binding.json()["port_taken"], true);
        std::thread::sleep(Duration::from_millis(200));
        assert!(binding.port_taken(), "still taken");
        drop(holder);
        let started = Instant::now();
        while !binding.serving() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(binding.served(), Some((port, true)));
        assert!(!binding.port_taken() && binding.error().is_none());
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    }

    /// A free port serves at once, on the caller's thread.
    #[test]
    fn a_free_port_serves_at_once() {
        let served = Arc::new(Mutex::new(false));
        let served_flag = served.clone();
        let binding = keep_bound("TEST", "test", 0, true, || TcpListener::bind("127.0.0.1:0"), move |_| *served_flag.lock().unwrap() = true);
        assert!(binding.serving() && *served.lock().unwrap());
        assert_eq!(binding.json(), json!({"serving": true, "port_taken": false, "port_error": null}));
    }
}
