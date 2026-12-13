// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU and memory of one process (Linux /proc; on another OS the values are null).
//!
//! Why: GET /api/racks shows the load of each rack, so that CM444 COMPUTER and a person can see which rack is busy
//! and which one grows. Why a separate file: reading the OS's process table is one job.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The CPU time (s) of each pid at its last read. Why: the CPU % is the change since the last read.
fn last() -> &'static Mutex<HashMap<u32, (f64, Instant)>> {
    static L: OnceLock<Mutex<HashMap<u32, (f64, Instant)>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// Gives `{cpu_pct, rss_kb, threads}` of `pid`: the CPU % (100 = one core) since the last call for this pid, the
/// resident memory and the number of threads. Null values when the OS does not tell. Why: see the file comment.
pub fn of(pid: u32) -> serde_json::Value {
    let Some((cpu_s, threads, rss_kb)) = read(pid) else {
        return serde_json::json!({"cpu_pct": null, "rss_kb": null, "threads": null});
    };
    let now = Instant::now();
    let mut l = last().lock().unwrap_or_else(|e| e.into_inner());
    let pct = l.get(&pid).map(|(c, t)| {
        let dt = now.duration_since(*t).as_secs_f64();
        if dt > 0.0 {
            ((cpu_s - c) / dt * 1000.0).round() / 10.0
        } else {
            0.0
        }
    });
    l.insert(pid, (cpu_s, now));
    serde_json::json!({"cpu_pct": pct, "rss_kb": rss_kb, "threads": threads})
}

/// Reads (CPU s, threads, RSS kB) of `pid` from /proc. Why: `of` makes the numbers from it.
#[cfg(target_os = "linux")]
fn read(pid: u32) -> Option<(f64, u64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The fields after the command name (which can hold spaces) start after the last ')'.
    let rest = &stat[stat.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // f[0] is field 3 (state): utime = 14, stime = 15, num_threads = 20.
    let ticks = |i: usize| f.get(i - 3).and_then(|v| v.parse::<f64>().ok());
    // SAFETY: sysconf has no side effects.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    let cpu = (ticks(14)? + ticks(15)?) / if hz > 0.0 { hz } else { 100.0 };
    let threads = ticks(20)? as u64;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let rss = status.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0);
    Some((cpu, threads, rss))
}

/// No process table on this OS yet. Why: the values stay null there (docs/PROCESSES.md §7).
#[cfg(not(target_os = "linux"))]
fn read(_pid: u32) -> Option<(f64, u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn reads_this_process() {
        let v = super::of(std::process::id());
        assert!(v["rss_kb"].as_u64().unwrap() > 0);
        assert!(v["threads"].as_u64().unwrap() >= 1);
    }
}
