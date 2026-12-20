// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU (Central Processing Unit) and memory of one process (Linux /proc; on another operating system the values
//! are null).
//!
//! Why: GET /api/racks shows the load of each rack, so that CM444 COMPUTER and a person can see which rack is busy
//! and which one grows. Why a separate file: reading the operating system's process table is one job.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The CPU time (seconds) of each process id at its last read, when, and the CPU percent given then. Why: the CPU
/// percent is the change since the last read.
fn last() -> &'static Mutex<HashMap<u32, (f64, Instant, f64)>> {
    static LAST: OnceLock<Mutex<HashMap<u32, (f64, Instant, f64)>>> = OnceLock::new();
    LAST.get_or_init(Default::default)
}

/// Gives `{cpu_pct, rss_kb, threads}` of `process_id`: the CPU percent (100 = one core) since the last call for this
/// process id (on the first call: the average since the process started), the resident memory and the number of
/// threads. Null values when the operating system does not tell. Why: see the file comment.
///
/// Why the first call has a number: CM444 COMPUTER and a person read GET /api/processes once; a null there meant
/// "no CPU" for every process (Tap #61). Why calls under half a second apart give the last value again: two readers
/// a few milliseconds apart would each see a window too short to mean anything.
pub fn of(process_id: u32) -> serde_json::Value {
    let Some((cpu_seconds, threads, resident_kibibytes, age_seconds)) = read(process_id) else {
        return serde_json::json!({"cpu_pct": null, "rss_kb": null, "threads": null});
    };
    let now = Instant::now();
    let mut last_reads = last().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let round = |fraction: f64| (fraction.max(0.0) * 1000.0).round() / 10.0;
    let percent = match last_reads.get(&process_id) {
        Some((_, read_at, given_percent)) if now.duration_since(*read_at).as_secs_f64() < 0.5 => return serde_json::json!({"cpu_pct": given_percent, "rss_kb": resident_kibibytes, "threads": threads}),
        // A process id seen before but now a new process (the id reused) has less CPU time: the average since its start.
        Some((last_cpu_seconds, read_at, _)) if cpu_seconds >= *last_cpu_seconds => round((cpu_seconds - last_cpu_seconds) / now.duration_since(*read_at).as_secs_f64()),
        _ => age_seconds.filter(|age| *age > 0.0).map(|age| round(cpu_seconds / age)).unwrap_or(0.0),
    };
    last_reads.insert(process_id, (cpu_seconds, now, percent));
    serde_json::json!({"cpu_pct": percent, "rss_kb": resident_kibibytes, "threads": threads})
}

/// Reads (CPU seconds, threads, RSS (Resident Set Size) in kibibytes, age in seconds) of `process_id` from /proc. Why:
/// `of` makes the numbers from it. The `stat` and `status` files of a process stay readable for the same user when the
/// process is not dumpable (prctl PR_SET_DUMPABLE 0).
#[cfg(target_os = "linux")]
fn read(process_id: u32) -> Option<(f64, u64, u64, Option<f64>)> {
    let statistics = std::fs::read_to_string(format!("/proc/{process_id}/stat")).ok()?;
    // The fields after the command name (which can hold spaces) start after the last ')'.
    let rest = &statistics[statistics.rfind(')')? + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] is field 3 (state): user time = 14, system time = 15, thread count = 20.
    let ticks = |field_number: usize| fields.get(field_number - 3).and_then(|field| field.parse::<f64>().ok());
    // SAFETY: sysconf has no side effects.
    let ticks_per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    let cpu = (ticks(14)? + ticks(15)?) / if ticks_per_second > 0.0 { ticks_per_second } else { 100.0 };
    let threads = ticks(20)? as u64;
    // Field 22: the start time in ticks after boot; /proc/uptime: the seconds since boot.
    let uptime = std::fs::read_to_string("/proc/uptime").ok().and_then(|uptime_text| uptime_text.split_whitespace().next()?.parse::<f64>().ok());
    let age = uptime.zip(ticks(22)).map(|(uptime_seconds, start_ticks)| uptime_seconds - start_ticks / if ticks_per_second > 0.0 { ticks_per_second } else { 100.0 });
    let status = std::fs::read_to_string(format!("/proc/{process_id}/status")).ok()?;
    let resident = status.lines().find(|line| line.starts_with("VmRSS:")).and_then(|line| line.split_whitespace().nth(1)).and_then(|kibibytes| kibibytes.parse().ok()).unwrap_or(0);
    Some((cpu, threads, resident, age))
}

/// No process table on this operating system yet. Why: the values stay null there (docs/PROCESSES.md §7).
#[cfg(not(target_os = "linux"))]
fn read(_process_id: u32) -> Option<(f64, u64, u64, Option<f64>)> {
    None
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_this_process() {
        let load = super::of(std::process::id());
        assert!(load["rss_kb"].as_u64().unwrap() > 0);
        assert!(load["threads"].as_u64().unwrap() >= 1);
        // The first call already has a number (the average since the start), Tap #61.
        assert!(load["cpu_pct"].as_f64().is_some());
    }
}
