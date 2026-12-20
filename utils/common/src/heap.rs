// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The heap of the process: gives the memory that malloc holds free back to the OS, and tells how much it holds.
//!
//! Why: Ward-Beck-Audio-Tap#20. The Tap held 9.7 GB of anonymous memory (RssAnon) on the live machine. A dry-run
//! Tap under the load of 4 pages (the flows of the big answers: /api/params, /api/is07, /api/mxl/rings, 2-3.5 MB of
//! JSON (JavaScript Object Notation) each) showed why: glibc malloc held 705 MB, of which 175 MB was in use. The rest was freed memory in the
//! middle of the arenas of the approximately 300 threads (one arena per thread, up to 8 per core). glibc gives back only the top
//! of an arena by itself; malloc_trim(0) gives back the free pages in the middle too. One malloc_trim took the test
//! Tap from 682 MB to 215 MB. A smaller M_ARENA_MAX and a fixed M_MMAP_THRESHOLD did not help (720 MB, the same
//! load): the free space is in small blocks (the serde_json trees of the answers), not in the big buffers.
//! The MALLOC_* environment variables cannot do this either: the installed Tap has file capabilities
//! (cap_net_bind_service, cap_net_raw), so glibc runs it in secure mode and ignores them.
//!
//! A separate file, because the heap of the process is one job, apart from the threads that fill it.
//!
//! Linux with glibc only. Elsewhere (macOS, Windows, musl) `stats` gives None and `start` starts nothing.
//! Settings: WBS_HEAP_TRIM_MB (default 64): the free memory in the heap that starts a trim; 0 turns the trim off.

use std::time::Duration;

/// The time between two looks at the heap. Why: mallinfo2 and malloc_trim lock each arena; each 10 s is cheap, and
/// the heap does not grow by gigabytes in 10 s.
const EVERY: Duration = Duration::from_secs(10);
/// The default free memory (MB) in the heap that starts a trim. Why: below it, a trim gives back too little to be
/// worth the arena locks.
const TRIM_MB_DEFAULT: u64 = 64;

/// What malloc holds now, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heap {
    /// All memory that malloc took from the OS: its arenas and its own mmap blocks.
    pub held: u64,
    /// The memory in the blocks that the program uses now.
    pub in_use: u64,
    /// The freed memory that malloc keeps in its arenas (a part of it is given back already, if it was trimmed).
    pub free: u64,
}

/// Gives what malloc holds now. None where the C library cannot tell (not glibc).
/// Why: the trim decides by it, and the log line names it.
pub fn stats() -> Option<Heap> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallinfo2 takes no argument and only reads the counters of malloc (glibc 2.33 or later).
        let malloc_counters = unsafe { libc::mallinfo2() };
        Some(Heap {
            held: (malloc_counters.arena + malloc_counters.hblkhd) as u64,
            in_use: (malloc_counters.uordblks + malloc_counters.hblkhd) as u64,
            free: malloc_counters.fordblks as u64,
        })
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// Gives the free pages of all arenas back to the OS. Gives true when malloc gave some back.
/// Why: glibc does not do it by itself for the middle of an arena (see the head of this file).
pub fn trim() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: malloc_trim(0) only releases free memory of malloc; it is thread-safe (it locks each arena).
        unsafe { libc::malloc_trim(0) == 1 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// The size from which the supervisor of a split Tap gets each block from the OS by itself (mmap) and gives it back
/// at its free (munmap): 128 KiB, glibc's own start value, but fixed.
///
/// Why: Ward-Beck-Audio-Tap#31. The supervisor only passes the racks' answers on (forward.rs, client.rs): its big
/// blocks are the bodies (/api/mxl/rings 0.6 MB, /api/aes67 0.4 MB, /api/params 2-3.5 MB), each copied two or three
/// times by one of its approximately 200 HTTP (Hypertext Transfer Protocol) workers. glibc raises its mmap threshold to the size of each mmap block that is
/// freed (up to 32 MB), so after the first big answer every body came from an arena, and each of the 95 arenas kept
/// the pages of the biggest bodies its threads had seen: a dry-run supervisor grew from 49 MB to 218 MB in 3 minutes
/// of 8 polling pages, the live one from 0.99 to 1.42 GB in 30 minutes. A fixed threshold stops the raise.
pub const SUPERVISOR_MMAP_THRESHOLD: usize = 128 << 10;

/// Fixes the mmap threshold of malloc at `bytes`: each block of that size or more is its own mapping, given back to
/// the OS at its free. Gives true when malloc took the setting (glibc only).
///
/// Why: the supervisor calls it at its start (SUPERVISOR_MMAP_THRESHOLD). Not the racks: their audio threads must
/// not make a system call for a block, and their free space is in small blocks (see the head of this file).
pub fn fix_mmap_threshold(bytes: usize) -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: mallopt only changes a setting of malloc; it is thread-safe.
        unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, bytes.min(i32::MAX as usize) as libc::c_int) == 1 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = bytes;
        false
    }
}

/// Gives the anonymous resident memory of this process in MB (RssAnon of /proc/self/status). None if it is not there.
/// Why: the log line tells what a trim gave back, as the CM444 and `ps` see it.
pub fn rss_anon_mb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_rss_anon_kibibytes(&status).map(|kibibytes| kibibytes / 1024)
}

/// Reads the RssAnon line (in kibibytes) of a /proc/<process identifier>/status text. Why: rss_anon_mb and the test
/// read it.
fn parse_rss_anon_kibibytes(status: &str) -> Option<u64> {
    let line = status.lines().find(|status_line| status_line.starts_with("RssAnon:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Gives the free memory (bytes) that starts a trim, from WBS_HEAP_TRIM_MB (default 64). 0: no trim.
/// Why: a machine with little memory can trim sooner, and a test can turn the trim off to see the heap grow.
fn trim_at(variable: Option<String>) -> u64 {
    variable.and_then(|value| value.trim().parse::<u64>().ok()).unwrap_or(TRIM_MB_DEFAULT) * 1024 * 1024
}

/// Tells if the heap must be trimmed now: the free memory in it is at least `at` bytes (`at` 0: never).
/// Why: one place for the rule, so that the test checks the same rule as the thread.
fn should_trim(heap: &Heap, at: u64) -> bool {
    at > 0 && heap.free >= at
}

/// Starts the thread `heap-trim`: each 10 s it looks at the heap, and trims it when it holds WBS_HEAP_TRIM_MB or more
/// free. A trim that gave back 64 MB or more writes one log line (at most one each 10 minutes).
///
/// Why: see the head of this file. The host calls it once in each process (the supervisor and each rack).
pub fn start() {
    let at = trim_at(std::env::var("WBS_HEAP_TRIM_MB").ok());
    if at == 0 || stats().is_none() {
        return;
    }
    crate::spawn_named("heap-trim", move || {
        while !crate::is_shutting_down() {
            std::thread::sleep(EVERY);
            let Some(heap) = stats() else { return };
            if !should_trim(&heap, at) {
                continue;
            }
            let before = rss_anon_mb();
            trim();
            let after = rss_anon_mb();
            if let (Some(before_megabytes), Some(after_megabytes)) = (before, after) {
                if before_megabytes >= after_megabytes + 64 {
                    let message = format!(
                        "trim gave back {} MB (RssAnon {before_megabytes} → {after_megabytes} MB; malloc held {} MB, {} MB in use)",
                        before_megabytes - after_megabytes,
                        heap.held >> 20,
                        heap.in_use >> 20
                    );
                    wbs_log::log_limited(wbs_log::Level::Info, "heap", "trim", Duration::from_secs(600), &message);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One heap test at a time. Why: the tests measure the heap of the one test process.
    static HEAP_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_threshold_comes_from_the_variable() {
        assert_eq!(trim_at(None), 64 << 20);
        assert_eq!(trim_at(Some("16".into())), 16 << 20);
        assert_eq!(trim_at(Some("0".into())), 0);
        assert_eq!(trim_at(Some("many".into())), 64 << 20);
    }

    #[test]
    fn a_trim_needs_enough_free_memory() {
        let heap = Heap { held: 900 << 20, in_use: 200 << 20, free: 700 << 20 };
        assert!(should_trim(&heap, 64 << 20));
        assert!(!should_trim(&heap, 0), "0 turns the trim off");
        assert!(!should_trim(&Heap { free: 10 << 20, ..heap }, 64 << 20));
    }

    #[test]
    fn rss_anon_is_read_from_the_status_text() {
        assert_eq!(parse_rss_anon_kibibytes("VmRSS:\t 12428524 kB\nRssAnon:\t 9748268 kB\n"), Some(9748268));
        assert_eq!(parse_rss_anon_kibibytes("VmRSS:\t 1 kB\n"), None);
    }

    /// With a fixed threshold, a big block that was freed goes back to the OS at once, also after malloc saw a bigger
    /// one. Why: the supervisor's bodies must not stay in the arenas (Tap #31).
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn a_fixed_threshold_gives_big_bodies_back_at_once() {
        let _one = HEAP_TEST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(fix_mmap_threshold(SUPERVISOR_MMAP_THRESHOLD));
        let held = || stats().unwrap().held;
        // The heap is the whole test process's: the other tests of this crate allocate and free on their own threads
        // meanwhile, so one round can be off by their blocks (the release gate failed so, 2026-12-19). A round that
        // shows both halves proves the rule; five rounds that all miss do not happen by chance.
        let mut last = String::new();
        for _ in 0..5 {
            // A 4 MB body, freed: with the dynamic threshold, malloc would now keep blocks up to 4 MB in the arena.
            drop(std::hint::black_box(vec![1u8; 4 << 20]));
            let before = held();
            let bodies: Vec<Vec<u8>> = (0..8).map(|body_index| std::hint::black_box(vec![body_index as u8; 1 << 20])).collect();
            let live = held();
            drop(bodies);
            let after = held();
            if live >= before + (8 << 20) && after < before + (1 << 20) {
                return;
            }
            last = format!("before {before}, while the bodies live {live}, after their free {after}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the bodies are mapped while they live and unmapped at their free, not kept in an arena: {last}");
    }

    /// Freed blocks in the middle of the heap come back to the OS after a trim. Why: this is the whole point of
    /// the file; it fails if glibc stops honouring malloc_trim(0).
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn a_trim_gives_freed_blocks_back() {
        let _one = HEAP_TEST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // 200 MB in 1 kibibyte blocks (the size of the parts of a JSON tree); free all but each 64th, so that the heap
        // cannot shrink from its top alone.
        let mut blocks: Vec<Vec<u8>> = (0..200_000).map(|block_index| vec![(block_index % 251) as u8; 1024]).collect();
        let mut keep = Vec::new();
        for (block_index, block) in blocks.drain(..).enumerate() {
            if block_index % 64 == 0 {
                keep.push(block);
            }
        }
        let before = rss_anon_mb().unwrap();
        assert!(stats().unwrap().free > 100 << 20, "the freed blocks stay in the heap");
        trim();
        let after = rss_anon_mb().unwrap();
        assert!(before >= after + 100, "RssAnon {before} → {after} MB");
        assert_eq!(keep.len(), 3125);
    }
}
