// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The control ports bind again: a module port that is taken when the Tap starts is tried again each 30 s, until it is
//! free.
//!
//! Why: Ember+ (:9000), IS-12 (:9014), ST 2138 (:9015), RPC (:9016) and OSC (:9017) each bound once at the start. When a
//! test Tap or the old instance still held a port for a moment, the protocol stayed off all day (business case audit
//! 2026-12-18, R2 and F7; Ward-Beck-Audio-Tap#74). Each module now binds through `keep_bound`, and its API shows
//! `serving` and `port_taken` (its face says PORT TAKEN meanwhile).
//!
//! The log gets one line for each change: the port off (with the reason), and the module's own line when it serves.

use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The time between two tries. 30 s: not faster, so that a port that stays taken costs nothing (#74, review).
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
        self.stand.lock().unwrap_or_else(|e| e.into_inner()).clone()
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
pub fn keep_bound<T, B, S>(tag: &'static str, what: &str, port: u16, local: bool, bind: B, serve: S) -> Arc<Binding>
where
    T: Send + 'static,
    B: FnMut() -> std::io::Result<T> + Send + 'static,
    S: FnOnce(T) + Send + 'static,
{
    keep_bound_every(RETRY, tag, what, port, local, bind, serve)
}

/// `keep_bound` with another period. Why: the tests do not wait 30 s.
pub fn keep_bound_every<T, B, S>(every: Duration, tag: &'static str, what: &str, port: u16, local: bool, mut bind: B, serve: S) -> Arc<Binding>
where
    T: Send + 'static,
    B: FnMut() -> std::io::Result<T> + Send + 'static,
    S: FnOnce(T) + Send + 'static,
{
    let off = |e: &std::io::Error| Stand::Off { error: e.to_string(), taken: e.kind() == std::io::ErrorKind::AddrInUse };
    let first = bind();
    let b = Arc::new(Binding {
        port,
        local,
        stand: Mutex::new(match &first {
            Ok(_) => Stand::Serving,
            Err(e) => off(e),
        }),
    });
    let e = match first {
        Ok(t) => {
            serve(t);
            return b;
        }
        Err(e) => e,
    };
    let what = what.to_string();
    let say = move |e: &std::io::Error| wbs_log::warn(tag, &format!("{what} off: :{port}: {e}; trying again each {} s", every.as_secs_f64()));
    say(&e);
    let mut last = e.to_string();
    let me = b.clone();
    crate::spawn_named(&format!("{}-bind", tag.to_ascii_lowercase().replace(' ', "")), move || loop {
        std::thread::sleep(every);
        match bind() {
            Ok(t) => {
                *me.stand.lock().unwrap_or_else(|e| e.into_inner()) = Stand::Serving;
                serve(t);
                return;
            }
            Err(e) => {
                if e.to_string() != last {
                    say(&e);
                    last = e.to_string();
                }
                *me.stand.lock().unwrap_or_else(|e| e.into_inner()) = off(&e);
            }
        }
    });
    b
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
        let p = holder.local_addr().unwrap().port();
        let b = keep_bound_every(
            Duration::from_millis(50),
            "TEST",
            "test",
            p,
            true,
            move || TcpListener::bind(("127.0.0.1", p)),
            |l| {
                std::thread::spawn(move || for _ in l.incoming() {});
            },
        );
        assert!(!b.serving() && b.port_taken() && b.served().is_none());
        assert_eq!(b.json()["port_taken"], true);
        std::thread::sleep(Duration::from_millis(200));
        assert!(b.port_taken(), "still taken");
        drop(holder);
        let t = Instant::now();
        while !b.serving() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(b.served(), Some((p, true)));
        assert!(!b.port_taken() && b.error().is_none());
        assert!(TcpStream::connect(("127.0.0.1", p)).is_ok());
    }

    /// A free port serves at once, on the caller's thread.
    #[test]
    fn a_free_port_serves_at_once() {
        let served = Arc::new(Mutex::new(false));
        let s = served.clone();
        let b = keep_bound("TEST", "test", 0, true, || TcpListener::bind("127.0.0.1:0"), move |_| *s.lock().unwrap() = true);
        assert!(b.serving() && *served.lock().unwrap());
        assert_eq!(b.json(), json!({"serving": true, "port_taken": false, "port_error": null}));
    }
}
