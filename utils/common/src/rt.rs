// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Real-time priority for the Tap's 1 ms audio threads, with a limit (Ward-Beck-Audio-Tap#34, GPU audit 3.6).
//!
//! Why: on a loaded machine (all 12 cores at 100 %, 7.5 GB swapped) the COMS mix lost 35,964 passes in 73 min. Its
//! thread ran SCHED_OTHER, so it waited its turn behind every page, build and indexer. A real-time thread runs first.
//! The limit: a thread that holds a core for 200 ms without a pause is a runaway; it drops back to SCHED_OTHER
//! (`RLIMIT_RTTIME` soft, SIGXCPU, `on_xcpu`) and the kernel kills the process only at the hard limit (500 ms).
//!
//! How (Linux), in order: (1) `sched_setscheduler(SCHED_FIFO | SCHED_RESET_ON_FORK, prio)`, which works where the
//! user has an `rtprio` limit (the `pipewire` group's `@pipewire rtprio 95`, or `@audio rtprio`); (2) else ask
//! rtkit over D-Bus (`MakeThreadRealtimeWithPID`, through `busctl`), which gives SCHED_RR at its own top priority
//! (20 by default) when the hard `RLIMIT_RTTIME` is at most its `RTTimeUSecMax` (200 ms), for the four mixes of
//! `RTKIT_THREADS` only (rtkit's budget is 25 threads per user, shared with PipeWire); (3) else log once
//! "real-time refused: <errno>" and go on as SCHED_OTHER. CM444 COMPUTER sees the policy of these threads in /proc
//! (field 41) and shows the bottleneck `tap-rt` with the fix (Computer.WBSps.ca `tap_rt.rs`).
//!
//! `WBS_RT`: `off` = no request; `fifo` = the direct request only, no rtkit (to test the refused path); else both.
//! Windows and macOS: no request yet (the issue is Linux only); `promote` gives `Err`.
//!
//! Used by: the router worker, the COMS mix and its endpoints, MICROCOM's mix, the faders, each rack module, STAGE,
//! each venue mix and each AES67 transmitter: each calls `promote(PRIO)` as its first line.

/// The priority that the 1 ms threads ask for. Why: under PipeWire's data loop (88) and its clients (`rt.prio`
/// 83), so the sound server still comes first; over every SCHED_OTHER thread. rtkit caps it at its own top (20).
pub const PRIO: i32 = 30;

/// The soft and hard `RLIMIT_RTTIME` in µs (the issue: 200,000 soft / 500,000 hard). Why: a 1 ms loop that runs
/// 200 ms without a pause has lost its way; the soft limit sends SIGXCPU (the thread drops to SCHED_OTHER), the hard
/// limit kills the process (the supervisor or systemd starts it again).
pub const RTTIME_SOFT_US: u64 = 200_000;
pub const RTTIME_HARD_US: u64 = 500_000;

/// The threads that may ask rtkit (the others ask only the direct way). Why: rtkit gives a user 25 real-time
/// threads in all (`--max-threads-per-user`); the Tap has 80 and more (racks, venues, endpoints), and on the review
/// machine it took 18 of them before rtkit said "Reached maximum concurrent threads limit". PipeWire's own data loop
/// and the browsers ask rtkit too; the Tap keeps to the mixes that every signal crosses.
pub const RTKIT_THREADS: [&str; 4] = ["router", "coms", "microcom-mix", "faders"];

/// How a thread got real time. Why: the log says which way, and a test checks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// SCHED_FIFO from `sched_setscheduler` (an `rtprio` limit).
    Fifo,
    /// SCHED_RR from rtkit.
    Rtkit,
    /// The thread already ran real time.
    Already,
}

/// The number of threads that dropped back to SCHED_OTHER at the soft limit. Why: a test and the log read it.
pub fn demotions() -> u64 {
    imp::DEMOTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Asks real-time priority `prio` (1..=99) for the calling thread. Logs once per process when it is refused.
///
/// Why: call it as the first line of a 1 ms audio thread; the rest of the thread does not change.
pub fn promote(prio: i32) -> Result<Way, String> {
    let mode = std::env::var("WBS_RT").unwrap_or_default().to_ascii_lowercase();
    if mode == "off" {
        return Err("WBS_RT=off".into());
    }
    let core = std::thread::current().name().is_some_and(|n| RTKIT_THREADS.contains(&n));
    let r = imp::promote(prio.clamp(1, 99), mode != "fifo" && core);
    if let Err(e) = &r {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            wbs_log::warn(
                "rt",
                &format!(
                    "real-time refused: {e}; the audio threads run SCHED_OTHER. Fix: add the user to the pipewire group (or give @audio rtprio) and log in again"
                ),
            )
        });
    }
    r
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::Duration;

    pub(super) static DEMOTED: AtomicU64 = AtomicU64::new(0);

    /// The soft limit reached: the kernel sends SIGXCPU to the thread that ran (it is `current` when the tick sees
    /// the limit). It drops itself to SCHED_OTHER. Why: a runaway must not hold a core, and must not kill the Tap.
    extern "C" fn on_xcpu(_: libc::c_int) {
        // SAFETY: sched_getscheduler / sched_setscheduler are system calls; async-signal-safe.
        unsafe {
            let pol = libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK;
            if pol == libc::SCHED_FIFO || pol == libc::SCHED_RR {
                let p = libc::sched_param { sched_priority: 0 };
                libc::sched_setscheduler(0, libc::SCHED_OTHER, &p);
                DEMOTED.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Sets `RLIMIT_RTTIME` (never above the hard limit there is) and the SIGXCPU handler, once per process.
    fn limits() {
        static DONE: OnceLock<()> = OnceLock::new();
        DONE.get_or_init(|| {
            set_rttime(RTTIME_SOFT_US, RTTIME_HARD_US);
            // SAFETY: a plain handler, installed once; it touches only an atomic and two system calls.
            unsafe {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = on_xcpu as *const () as usize;
                sa.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut sa.sa_mask);
                libc::sigaction(libc::SIGXCPU, &sa, std::ptr::null_mut());
            }
        });
    }

    /// Lowers `RLIMIT_RTTIME` to `soft` / `hard` µs (a user may lower a hard limit, not raise it).
    #[allow(clippy::unnecessary_cast)] // rlim_t is u64 on Linux x86_64, not on every target
    fn set_rttime(soft: u64, hard: u64) {
        // SAFETY: get/setrlimit on a local struct.
        unsafe {
            let mut cur: libc::rlimit = std::mem::zeroed();
            libc::getrlimit(libc::RLIMIT_RTTIME, &mut cur);
            let hard = hard.min(cur.rlim_max as u64);
            let new = libc::rlimit { rlim_cur: soft.min(hard) as libc::rlim_t, rlim_max: hard as libc::rlim_t };
            libc::setrlimit(libc::RLIMIT_RTTIME, &new);
        }
    }

    fn policy() -> i32 {
        // SAFETY: a system call on the calling thread.
        unsafe { libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK }
    }

    fn tid() -> i64 {
        // SAFETY: gettid has no arguments.
        unsafe { libc::syscall(libc::SYS_gettid) as i64 }
    }

    /// Reads one rtkit property (an integer) from `busctl get-property` ("i 20" / "x 200000").
    fn rtkit_prop(name: &str) -> Option<i64> {
        let out = crate::run_cmd(
            &["busctl", "--system", "get-property", "org.freedesktop.RealtimeKit1", "/org/freedesktop/RealtimeKit1", "org.freedesktop.RealtimeKit1", name],
            Duration::from_secs(2),
        )?;
        out.split_whitespace().nth(1)?.parse().ok()
    }

    /// Asks rtkit to make this thread real time. Why: it works for a desktop user with no `rtprio` limit.
    fn rtkit(prio: i32) -> Result<(), String> {
        (|| {
            let max_prio = rtkit_prop("MaxRealtimePriority").ok_or("rtkit not on the system bus")?;
            let max_rttime = rtkit_prop("RTTimeUSecMax").unwrap_or(200_000).max(1) as u64;
            // rtkit refuses a process whose hard RLIMIT_RTTIME is over its RTTimeUSecMax.
            set_rttime((max_rttime / 2).min(RTTIME_SOFT_US), max_rttime.min(RTTIME_HARD_US));
            let (pid, tid, prio) = (std::process::id().to_string(), tid().to_string(), prio.min(max_prio as i32).to_string());
            let args = [
                "busctl", "--system", "call", "org.freedesktop.RealtimeKit1", "/org/freedesktop/RealtimeKit1",
                "org.freedesktop.RealtimeKit1", "MakeThreadRealtimeWithPID", "ttu", &pid, &tid, &prio,
            ];
            match crate::run_cmd_full(&args, Duration::from_secs(3)) {
                Some((_, 0)) => Ok(()),
                Some((_, code)) => Err(format!("rtkit said no (busctl exit {code})")),
                None => Err("busctl did not run".into()),
            }
        })()
    }

    pub(super) fn promote(prio: i32, try_rtkit: bool) -> Result<Way, String> {
        let p = policy();
        if p == libc::SCHED_FIFO || p == libc::SCHED_RR {
            return Ok(Way::Already);
        }
        limits();
        let param = libc::sched_param { sched_priority: prio };
        // SAFETY: a system call on the calling thread (pid 0 = this thread on Linux).
        if unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK, &param) } == 0 {
            return Ok(Way::Fifo);
        }
        let errno = std::io::Error::last_os_error();
        let mut why = format!("SCHED_FIFO {prio}: {errno}");
        if try_rtkit {
            match rtkit(prio) {
                Ok(()) if matches!(policy(), libc::SCHED_FIFO | libc::SCHED_RR) => return Ok(Way::Rtkit),
                Ok(()) => why.push_str("; rtkit answered but the thread is still SCHED_OTHER"),
                Err(e) => why.push_str(&format!("; {e}")),
            }
        }
        Err(why)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    pub(super) static DEMOTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    pub(super) fn promote(_prio: i32, _try_rtkit: bool) -> Result<Way, String> {
        Err("real-time request is Linux only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Either answer is fine on this machine; what must hold: Ok leaves the thread real time, Err leaves it
    /// SCHED_OTHER with the errno in the reason. (No rtkit here: the test must not change the user's session.)
    #[cfg(target_os = "linux")]
    #[test]
    fn promote_is_true_to_proc() {
        let (r, pol) = std::thread::spawn(|| {
            let r = imp::promote(PRIO, false);
            (r, unsafe { libc::sched_getscheduler(0) } & !libc::SCHED_RESET_ON_FORK)
        })
        .join()
        .unwrap();
        match r {
            Ok(_) => assert!(pol == libc::SCHED_FIFO || pol == libc::SCHED_RR),
            Err(e) => {
                assert_eq!(pol, libc::SCHED_OTHER);
                assert!(e.starts_with("SCHED_FIFO 30:"), "{e}");
            }
        }
    }

    /// The limit is set once and never above 500 ms hard.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_runaway_limit_is_set() {
        std::thread::spawn(|| {
            let _ = imp::promote(PRIO, false);
        })
        .join()
        .unwrap();
        let mut l: libc::rlimit = unsafe { std::mem::zeroed() };
        unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut l) };
        assert!(l.rlim_max as u64 <= RTTIME_HARD_US && l.rlim_cur as u64 <= RTTIME_SOFT_US, "{} / {}", l.rlim_cur, l.rlim_max);
    }
}
