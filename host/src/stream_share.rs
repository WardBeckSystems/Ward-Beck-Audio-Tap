// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One answer, made one time and shared by all the subscribers of the streams (the flows and the meter stream).
//!
//! Why a separate file: stream.rs serves the streams; this file makes sure that N open pages cost one `do_get` for each
//! target and one meter line for each frame, not N (Ward-Beck-Audio-Tap#20: http-stream at 131 % of a core). stream.rs
//! uses it.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One value with the time it was made. The first subscriber that finds it too old makes it again; the others wait on
/// the lock and then use the new value.
///
/// Why: two subscribers that ask at the same time must not both make the value (one `do_get` for each period).
pub(crate) struct Shared<T> {
    cell: Mutex<Option<(Instant, T)>>,
}

impl<T: Clone> Shared<T> {
    /// Makes an empty value. Why: the first `get` then always makes it.
    pub(crate) const fn new() -> Self {
        Shared { cell: Mutex::new(None) }
    }

    /// Gives the value when it is younger than `max_age`; else calls `make`, keeps the result and gives it.
    ///
    /// Why: the flows and the meter stream call it in place of their own `do_get` or `state_lock`. The lock stays held
    /// while `make` runs, so a second subscriber waits and reuses the answer.
    pub(crate) fn get(&self, max_age: Duration, make: impl FnOnce() -> T) -> T {
        let mut g = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < max_age {
                return v.clone();
            }
        }
        let v = make();
        *g = Some((Instant::now(), v.clone()));
        v
    }

    /// Gives true when the value is older than `age`, or when it is empty. A value that is in use (locked) is not old.
    ///
    /// Why: `answer` removes the targets that no flow asked for in a long time.
    fn older_than(&self, age: Duration) -> bool {
        match self.cell.try_lock() {
            Ok(g) => g.as_ref().is_none_or(|(at, _)| at.elapsed() >= age),
            Err(_) => false,
        }
    }
}

/// One answer of a GET: status, content type, body and the hash of status + body.
///
/// Why: the flows send an answer only when its hash changed. Each flow keeps the 8-byte hash, not a copy of the body.
#[derive(Clone)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) ty: Arc<str>,
    pub(crate) body: Arc<Vec<u8>>,
    pub(crate) hash: u64,
}

impl Answer {
    /// Makes an answer and its hash. Why: the hash is made one time, by the subscriber that made the answer.
    pub(crate) fn new(status: u16, ty: String, body: Vec<u8>) -> Self {
        let mut h = DefaultHasher::new();
        status.hash(&mut h);
        body.hash(&mut h);
        Answer { status, ty: ty.into(), body: Arc::new(body), hash: h.finish() }
    }
}

/// A target that no flow asked for in this time leaves the cache (60 s). Why: the cache must not grow without a limit.
const FORGET_AFTER: Duration = Duration::from_secs(60);

/// The cached answers by target (path + query). Why: all the flow threads share them.
fn answers() -> &'static Mutex<HashMap<String, Arc<Shared<Answer>>>> {
    static A: OnceLock<Mutex<HashMap<String, Arc<Shared<Answer>>>>> = OnceLock::new();
    A.get_or_init(Default::default)
}

/// Gives the answer of `target`: the cached one when it is younger than `every`, else a new one from `get`.
///
/// Why: before, each flow ran its own `do_get` for each target, so two XTM windows cost two times the CPU. Now the first
/// flow that finds the answer older than its own pace makes it, and the other flows reuse it.
pub(crate) fn answer(target: &str, every: Duration, get: impl FnOnce() -> Answer) -> Answer {
    let cell = {
        let mut map = answers().lock().unwrap_or_else(|e| e.into_inner());
        if !map.contains_key(target) {
            map.retain(|_, c| !c.older_than(FORGET_AFTER));
        }
        map.entry(target.to_string()).or_insert_with(|| Arc::new(Shared::new())).clone()
    };
    cell.get(every, get)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn two_subscribers_to_one_target_cost_one_get_per_period() {
        static GETS: AtomicUsize = AtomicUsize::new(0);
        let get = || {
            GETS.fetch_add(1, Ordering::SeqCst);
            Answer::new(200, "application/json".into(), b"{\"a\":1}".to_vec())
        };
        let every = Duration::from_millis(200);
        // Two flows, each with its own thread, ask for the same target at the same time.
        let a = std::thread::spawn(move || answer("/api/test-share", every, get));
        let b = std::thread::spawn(move || answer("/api/test-share", every, get));
        let (a, b) = (a.join().unwrap(), b.join().unwrap());
        assert_eq!(GETS.load(Ordering::SeqCst), 1, "the second flow reuses the first flow's answer");
        assert_eq!(a.hash, b.hash);
        assert!(Arc::ptr_eq(&a.body, &b.body), "one body in memory, not a copy for each flow");
        std::thread::sleep(every);
        answer("/api/test-share", every, get);
        answer("/api/test-share", every, get);
        assert_eq!(GETS.load(Ordering::SeqCst), 2, "one new get when the period is over");
    }

    #[test]
    fn the_hash_follows_status_and_body() {
        let a = Answer::new(200, String::new(), b"x".to_vec());
        assert_eq!(a.hash, Answer::new(200, "text/plain".into(), b"x".to_vec()).hash);
        assert_ne!(a.hash, Answer::new(500, String::new(), b"x".to_vec()).hash);
        assert_ne!(a.hash, Answer::new(200, String::new(), b"y".to_vec()).hash);
    }

    #[test]
    fn a_shared_value_is_made_again_when_old() {
        let s: Shared<u32> = Shared::new();
        assert_eq!(s.get(Duration::from_secs(9), || 1), 1);
        assert_eq!(s.get(Duration::from_secs(9), || 2), 1, "young: kept");
        assert_eq!(s.get(Duration::ZERO, || 3), 3, "old: made again");
        assert!(!s.older_than(Duration::from_secs(9)));
        assert!(Shared::<u32>::new().older_than(Duration::from_secs(9)), "empty is old");
    }
}
