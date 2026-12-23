// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Real-time priority for the Tap's 1 millisecond audio threads, with a limit (Ward-Beck-Audio-Tap#34, GPU (graphics
//! processing unit) audit 3.6).
//!
//! Why: on a loaded machine (all 12 cores at 100 %, 7.5 GB swapped) the COMS mix lost 35,964 passes in 73 minutes. Its
//! thread ran SCHED_OTHER, so it waited its turn behind every page, build and indexer. A real-time thread runs first.
//! The limit: a thread that holds a core for 200 milliseconds without a pause is a runaway; it drops back to SCHED_OTHER
//! (`RLIMIT_RTTIME` soft, SIGXCPU, `on_xcpu`), long before the hard limit (500 milliseconds), where the kernel kills the process.
//!
//! Two rules of the kernel made the hard limit kill the Tap all the same (a one-process Tap under load, 3 s after its
//! start; COMS in a split Tap, #38), in a release build as in a debug one. `on_xcpu` keeps both:
//! - A user who is not root may not clear SCHED_RESET_ON_FORK, which the FIFO (first in, first out) request and rtkit set. The drop to
//!   SCHED_OTHER must carry the flag, else it is refused (EPERM) and the thread runs on to the hard limit.
//! - The kernel raises the soft limit of the whole process by 1 s each time it sends SIGXCPU (`check_thread_timers`).
//!   It is then over the hard one, and the next thread that runs away gets no SIGXCPU. `on_xcpu` puts it back.
//!
//! How (Linux), in order: (1) `sched_setscheduler(SCHED_FIFO | SCHED_RESET_ON_FORK, priority)`, which works where the
//! user has an `rtprio` limit (the `pipewire` group's `@pipewire rtprio 95`, or `@audio rtprio`); (2) else ask
//! rtkit over D-Bus (`MakeThreadRealtimeWithPID`, through `busctl`), which gives SCHED_RR at its own top priority
//! (20 by default) when the hard `RLIMIT_RTTIME` is at most its `RTTimeUSecMax` (200 milliseconds), for the four mixes of
//! `RTKIT_THREADS` only (rtkit's budget is 25 threads per user, shared with PipeWire); (3) else log once
//! "real-time refused: <errno>" and go on as SCHED_OTHER. CM444 COMPUTER sees the policy of these threads in /proc
//! (field 41) and shows the bottleneck `tap-rt` with the fix (Computer.WBSps.ca `tap_rt.rs`).
//!
//! `WBS_RT`: `off` = no request; `fifo` = the direct request only, no rtkit (to test the refused path); else both.
//! Windows and macOS: no request yet (the issue is Linux only); `promote` gives `Err`.
//!
//! Used by: the router worker, the COMS mix and its endpoints, MICROCOM's mix, the faders, each rack module, STAGE,
//! each venue mix and each AES67 transmitter: each calls `promote(PRIO)` as its first line.

/// The priority that the 1 millisecond threads ask for. Why: under PipeWire's data loop (88) and its clients (`rt.prio`
/// 83), so the sound server still comes first; over every SCHED_OTHER thread. rtkit caps it at its own top (20).
pub const PRIO: i32 = 30;

/// The soft and hard `RLIMIT_RTTIME` in µs (the issue: 200,000 soft / 500,000 hard). Why: a 1 millisecond loop that runs
/// 200 milliseconds without a pause has lost its way; the soft limit sends SIGXCPU (the thread drops to SCHED_OTHER), the hard
/// limit kills the process (the supervisor or systemd starts it again): no Tap thread gets there (file comment).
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

/// Asks real-time priority `priority` (1..=99) for the calling thread. Logs once per process when it is refused.
///
/// Why: call it as the first line of a 1 millisecond audio thread; the rest of the thread does not change.
pub fn promote(priority: i32) -> Result<Way, String> {
    let mode = std::env::var("WBS_RT").unwrap_or_default().to_ascii_lowercase();
    if mode == "off" {
        return Err("WBS_RT=off".into());
    }
    let core = std::thread::current().name().is_some_and(|thread_name| RTKIT_THREADS.contains(&thread_name));
    let result = imp::promote(priority.clamp(1, 99), mode != "fifo" && core);
    if let Err(reason) = &result {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            wbs_log::warn(
                "rt",
                &format!(
                    "real-time refused: {reason}; the audio threads run SCHED_OTHER. Fix: add the user to the pipewire group (or give @audio rtprio) and log in again"
                ),
            )
        });
    }
    result
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::Duration;

    pub(super) static DEMOTED: AtomicU64 = AtomicU64::new(0);

    /// The soft limit in µs that this process runs with. Why: `on_xcpu` puts it back after the kernel raised it.
    static SOFT_US: AtomicU64 = AtomicU64::new(RTTIME_SOFT_US);

    /// The soft limit reached: the kernel sends SIGXCPU to the thread that ran (it is `current` when the tick sees
    /// the limit). It drops itself to SCHED_OTHER, and puts back the soft limit that the kernel raised (file comment).
    /// Why: a runaway must not hold a core, and neither it nor the next one may kill the Tap.
    extern "C" fn on_xcpu(_: libc::c_int) {
        // SAFETY: sched_getscheduler, sched_setscheduler, getrlimit and setrlimit are plain system calls here: no lock,
        // no allocation. The errno of the interrupted code is put back.
        unsafe {
            let errno = *libc::__errno_location();
            let scheduling_policy = libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK;
            if scheduling_policy == libc::SCHED_FIFO || scheduling_policy == libc::SCHED_RR {
                let parameter = libc::sched_param { sched_priority: 0 };
                // With the flag: a user who is not root may not clear it, and without it the kernel says EPERM and the
                // thread runs on to the hard limit.
                if libc::sched_setscheduler(0, libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK, &parameter) == 0 {
                    DEMOTED.fetch_add(1, Ordering::Relaxed);
                }
            }
            set_rttime(SOFT_US.load(Ordering::Relaxed), u64::MAX);
            *libc::__errno_location() = errno;
        }
    }

    /// Sets `RLIMIT_RTTIME` (never above the hard limit there is) and the SIGXCPU handler, once per process.
    fn limits() {
        static DONE: OnceLock<()> = OnceLock::new();
        DONE.get_or_init(|| {
            set_rttime(RTTIME_SOFT_US, RTTIME_HARD_US);
            // SAFETY: a plain handler, installed once; it touches only an atomic and two system calls.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = on_xcpu as *const () as usize;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(libc::SIGXCPU, &action, std::ptr::null_mut());
            }
        });
    }

    /// Lowers `RLIMIT_RTTIME` to `soft` / `hard` µs (a user may lower a hard limit, not raise it).
    #[allow(clippy::unnecessary_cast)] // rlim_t is u64 on Linux x86_64, not on every target
    fn set_rttime(soft: u64, hard: u64) {
        // SAFETY: get/setrlimit on a local struct.
        unsafe {
            let mut current: libc::rlimit = std::mem::zeroed();
            libc::getrlimit(libc::RLIMIT_RTTIME, &mut current);
            let hard = hard.min(current.rlim_max as u64);
            let new = libc::rlimit { rlim_cur: soft.min(hard) as libc::rlim_t, rlim_max: hard as libc::rlim_t };
            libc::setrlimit(libc::RLIMIT_RTTIME, &new);
        }
    }

    fn policy() -> i32 {
        // SAFETY: a system call on the calling thread.
        unsafe { libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK }
    }

    fn thread_id() -> i64 {
        // SAFETY: gettid has no arguments.
        unsafe { libc::syscall(libc::SYS_gettid) as i64 }
    }

    /// Reads one rtkit property (an integer) from `busctl get-property` ("i 20" / "x 200000").
    fn rtkit_property(name: &str) -> Option<i64> {
        let out = crate::run_cmd(
            &["busctl", "--system", "get-property", "org.freedesktop.RealtimeKit1", "/org/freedesktop/RealtimeKit1", "org.freedesktop.RealtimeKit1", name],
            Duration::from_secs(2),
        )?;
        out.split_whitespace().nth(1)?.parse().ok()
    }

    /// Asks rtkit to make this thread real time. Why: it works for a desktop user with no `rtprio` limit.
    fn rtkit(priority: i32) -> Result<(), String> {
        (|| {
            let maximum_priority = rtkit_property("MaxRealtimePriority").ok_or("rtkit not on the system bus")?;
            let maximum_rttime = rtkit_property("RTTimeUSecMax").unwrap_or(200_000).max(1) as u64;
            // rtkit refuses a process whose hard RLIMIT_RTTIME is over its RTTimeUSecMax.
            SOFT_US.store((maximum_rttime / 2).min(RTTIME_SOFT_US), Ordering::Relaxed);
            set_rttime(SOFT_US.load(Ordering::Relaxed), maximum_rttime.min(RTTIME_HARD_US));
            let (process_id, thread_id, priority) =
                (std::process::id().to_string(), thread_id().to_string(), priority.min(maximum_priority as i32).to_string());
            let arguments = [
                "busctl", "--system", "call", "org.freedesktop.RealtimeKit1", "/org/freedesktop/RealtimeKit1",
                "org.freedesktop.RealtimeKit1", "MakeThreadRealtimeWithPID", "ttu", &process_id, &thread_id, &priority,
            ];
            match crate::run_cmd_full(&arguments, Duration::from_secs(3)) {
                Some((_, 0)) => Ok(()),
                Some((_, code)) => Err(format!("rtkit said no (busctl exit {code})")),
                None => Err("busctl did not run".into()),
            }
        })()
    }

    pub(super) fn promote(priority: i32, try_rtkit: bool) -> Result<Way, String> {
        let current_policy = policy();
        if current_policy == libc::SCHED_FIFO || current_policy == libc::SCHED_RR {
            return Ok(Way::Already);
        }
        limits();
        let parameter = libc::sched_param { sched_priority: priority };
        // SAFETY: a system call on the calling thread (process identifier 0 = this thread on Linux).
        if unsafe { libc::sched_setscheduler(0, libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK, &parameter) } == 0 {
            return Ok(Way::Fifo);
        }
        let errno = std::io::Error::last_os_error();
        let mut why = format!("SCHED_FIFO {priority}: {errno}");
        if try_rtkit {
            match rtkit(priority) {
                Ok(()) if matches!(policy(), libc::SCHED_FIFO | libc::SCHED_RR) => return Ok(Way::Rtkit),
                Ok(()) => why.push_str("; rtkit answered but the thread is still SCHED_OTHER"),
                Err(reason) => why.push_str(&format!("; {reason}")),
            }
        }
        Err(why)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    pub(super) static DEMOTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    pub(super) fn promote(_priority: i32, _try_rtkit: bool) -> Result<Way, String> {
        Err("real-time request is Linux only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Either answer is fine on this machine; what must hold: Ok leaves the thread real time, Err leaves it as it was
    /// (SCHED_OTHER, or SCHED_IDLE when the test runs at a low priority) with the errno in the reason. (No rtkit here: the test must not change the user's session.)
    #[cfg(target_os = "linux")]
    #[test]
    fn promote_is_true_to_the_kernel() {
        let (before, result, after) = std::thread::spawn(|| {
            let scheduling_policy = || unsafe { libc::sched_getscheduler(0) } & !libc::SCHED_RESET_ON_FORK;
            (scheduling_policy(), imp::promote(PRIO, false), scheduling_policy())
        })
        .join()
        .unwrap();
        match result {
            Ok(_) => assert!(after == libc::SCHED_FIFO || after == libc::SCHED_RR),
            Err(reason) => {
                assert_eq!(after, before);
                assert!(reason.starts_with("SCHED_FIFO 30:"), "{reason}");
            }
        }
    }

    /// Held by each test that reads or moves `RLIMIT_RTTIME`. Why: the limit is one per process, and the SIGXCPU test
    /// raises the soft limit for a moment.
    #[cfg(target_os = "linux")]
    static LIMIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The limit is set once and never above 500 milliseconds hard.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_runaway_limit_is_set() {
        let _limit = LIMIT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::thread::spawn(|| {
            let _ = imp::promote(PRIO, false);
        })
        .join()
        .unwrap();
        let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
        unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) };
        assert!(limit.rlim_max <= RTTIME_HARD_US && limit.rlim_cur <= RTTIME_SOFT_US, "{} / {}", limit.rlim_cur, limit.rlim_max);
    }

    /// Starts `thread_count` real-time threads, then each in its turn runs for 1 second with no pause. Why: the test below.
    #[cfg(target_os = "linux")]
    fn runaways(thread_count: usize) -> Result<u64, String> {
        use std::sync::{Arc, Barrier, Mutex};
        // All are real time before the first one runs away: a later request to rtkit would set the limits again.
        let (ready, turn) = (Arc::new(Barrier::new(thread_count)), Arc::new(Mutex::new(())));
        let threads: Vec<_> = (0..thread_count)
            .map(|_| {
                let (ready, turn) = (ready.clone(), turn.clone());
                let run = move || {
                    let result = imp::promote(PRIO, std::env::var("RT_TEST").as_deref() == Ok("rtkit"));
                    ready.wait();
                    let _turn = turn.lock().unwrap();
                    let started = std::time::Instant::now();
                    while result.is_ok() && started.elapsed() < std::time::Duration::from_secs(1) {
                        std::hint::spin_loop();
                    }
                    result
                };
                std::thread::Builder::new().name("router".into()).spawn(run).unwrap()
            })
            .collect();
        for thread in threads {
            thread.join().unwrap()?;
        }
        Ok(demotions())
    }

    /// Three runaway real-time threads in one process: each drops to SCHED_OTHER, and the process lives. The threads run in a process of their
    /// own, this test binary again. Where real time is refused there is no runaway to test; RT_TEST=rtkit also
    /// asks rtkit (by hand: it takes the user's real-time budget for some seconds).
    #[cfg(target_os = "linux")]
    #[test]
    fn runaways_do_not_kill_the_process() {
        const CHILD: &str = "RT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            match runaways(3) {
                Ok(demoted) => println!("demoted {demoted}"),
                Err(reason) => println!("refused {reason}"),
            }
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["runaways_do_not_kill_the_process", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "the process of the runaways died: {} {text}", out.status);
        if text.contains("refused") {
            eprintln!("not tested, real time is refused here: {text}");
        } else {
            assert!(text.contains("demoted 3"), "{text}");
        }
    }

    /// SIGXCPU puts the soft limit back. Why: the part of the fix that a test can check with no real-time permission.
    #[cfg(target_os = "linux")]
    #[test]
    fn sigxcpu_puts_the_soft_limit_back() {
        let _limit = LIMIT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        std::thread::spawn(|| {
            let _ = imp::promote(PRIO, false);
        })
        .join()
        .unwrap();
        let get = || {
            let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
            unsafe { libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) };
            limit
        };
        let mut limit = get();
        let soft = limit.rlim_cur;
        limit.rlim_cur = limit.rlim_max; // as far as a user can raise it; the kernel goes over the hard limit
        assert!(soft < limit.rlim_cur);
        unsafe {
            libc::setrlimit(libc::RLIMIT_RTTIME, &limit);
            libc::raise(libc::SIGXCPU);
        }
        assert_eq!(get().rlim_cur, soft);
    }
}
