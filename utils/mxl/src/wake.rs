// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The commit wake of a ring (Ward-Beck-Audio-Tap#30): the writer counts each commit in the ring header and wakes
//! the readers that wait for it; a reader sleeps until the next commit, or 20 milliseconds at the most.
//!
//! Why a separate file: the wake rule is one job, the same for every ring, apart from the header layout (header.rs)
//! and the writers (flow.rs, multichannel.rs). Before it, each reader slept 2 … 5 milliseconds and looked at the head again:
//! the Tap made approximately 40,000 voluntary context switches a second, most of them for nothing. With it, a reader
//! wakes when audio comes, so silence and unrouted modules cost no wakes. The 20 milliseconds timeout bounds a missed wake
//! (a writer that made its ring again, a header that was written over): it costs one block, not silence.
//!
//! The two words are in the reserved bytes of the 64-byte ring.header, so that readers that do not know them are
//! not changed:
//! - bytes 12 … 15: the commit counter (u32, little-endian). The writer adds 1 at each commit, after the head.
//! - bytes 56 … 59: the waiter count (u32). A reader adds 1 while it waits; the writer calls the kernel only when it
//!   is not 0, so a ring that no one waits for costs no system call.
//!
//! The futex is shared (not FUTEX_PRIVATE), because the readers can be in other processes (one process per rack).
//! On other systems than Linux, `CommitWatch::open` gives None and the readers sleep-poll as before.

use super::*;
use std::time::Duration;

/// The byte offset of the commit counter in the ring.header (reserved1). Why: the writer and the readers agree on it.
pub const COMMIT_OFFSET: usize = 12;
/// The byte offset of the waiter count in the ring.header (in the reserved tail). Why: the writer and the readers agree on it.
pub const WAITERS_OFFSET: usize = 56;
/// The longest wait of a reader for one commit. Why: a missed wake costs one block (Kathy's amendment of S14), not silence.
pub const WAKE_TIMEOUT: Duration = Duration::from_millis(20);

/// Gives the atomic u32 at `off` of a header map.
///
/// Why: the counter and the waiter count are shared words; the writer and the readers use them atomically.
/// Safety: `hdr` points to a live map of at least HEADER_SIZE bytes (page-aligned, so the words are 4-aligned).
unsafe fn word<'a>(header: *const u8, offset: usize) -> &'a AtomicU32 {
    &*(header.add(offset) as *const AtomicU32)
}

/// Counts one commit in the header at `hdr` and wakes the readers that wait for it. The writer calls it after it
/// wrote the head, so that a woken reader sees the new head.
///
/// Why: this is the writer's half of the wake rule; flow.rs and multichannel.rs call it at the end of each write.
pub(crate) fn commit(header: *mut u8) {
    // SAFETY: the writer's maps live while it holds the maps lock; the header is HEADER_SIZE bytes.
    let (count, waiters) = unsafe { (word(header, COMMIT_OFFSET), word(header, WAITERS_OFFSET)) };
    count.fetch_add(1, Ordering::SeqCst);
    if waiters.load(Ordering::SeqCst) != 0 {
        futex_wake(count);
    }
}

#[cfg(target_os = "linux")]
fn futex_wake(word: &AtomicU32) {
    // SAFETY: a FUTEX_WAKE on a valid shared word. It wakes all waiters: each reader of the ring needs the commit.
    unsafe {
        libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAKE, i32::MAX, std::ptr::null::<libc::timespec>(), 0usize, 0u32);
    }
}

#[cfg(not(target_os = "linux"))]
fn futex_wake(_word: &AtomicU32) {}

/// A reader's own map of a ring.header, to wait for the writer's next commit.
///
/// Why: a reader keeps its own map, so that it can wait without a lock of the writer's maps, and so that it works
/// the same for a ring of this process and a ring of another process.
pub struct CommitWatch {
    map: MmapMut,
    /// The shared lock on ring.header while the watch lives. Why: the sweep never removes a ring that a reader
    /// holds (sweep.rs, Tap #79).
    _lock: File,
}

impl CommitWatch {
    /// Maps `header` (a ring.header file) read and write. Gives None when it cannot, when the file is not an MXL1
    /// header, or on other systems than Linux.
    ///
    /// Why: the reader adds itself to the waiter count, so it needs a writable map.
    pub fn open(header: &Path) -> Option<CommitWatch> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let held_file = sweep::hold(OpenOptions::new().read(true).write(true).open(header).ok()?, header)?;
        if held_file.metadata().ok()?.len() < HEADER_SIZE as u64 {
            return None;
        }
        // SAFETY: a shared map of a ring.header; the writer changes it only through the atomic words and the head.
        let map = unsafe { memmap2::MmapOptions::new().len(HEADER_SIZE).map_mut(&held_file).ok()? };
        (unpack_header(&map).magic == HEADER_MAGIC).then_some(CommitWatch { map, _lock: held_file })
    }

    /// Gives the commit counter now. Read it before the head: a commit after it then ends the next wait at once.
    ///
    /// Why: the reader passes it to `wait`, so that no commit between the look and the wait is lost.
    pub fn seen(&self) -> u32 {
        // SAFETY: the map is HEADER_SIZE bytes and lives as long as self.
        unsafe { word(self.map.as_ptr(), COMMIT_OFFSET) }.load(Ordering::SeqCst)
    }

    /// Waits until the commit counter is no longer `seen`, or `timeout` passes. Gives true when a commit came.
    ///
    /// Why: this is the reader's half of the wake rule; it sleeps in the kernel, not in a poll loop.
    pub fn wait(&self, seen: u32, timeout: Duration) -> bool {
        // SAFETY: as in `seen`.
        let (count, waiters) = unsafe { (word(self.map.as_ptr(), COMMIT_OFFSET), word(self.map.as_ptr(), WAITERS_OFFSET)) };
        waiters.fetch_add(1, Ordering::SeqCst);
        if count.load(Ordering::SeqCst) == seen {
            futex_wait(count, seen, timeout);
        }
        // A writer that made its header again set the count to 0: do not go below 0.
        let _ = waiters.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |waiter_count| waiter_count.checked_sub(1));
        count.load(Ordering::SeqCst) != seen
    }
}

impl MxlFlow {
    /// Gives a watch of this flow's commits, or None while the flow is unborn (it has no ring.header file yet).
    ///
    /// Why: a reader of an engine flow waits for its commits as a reader in another process does.
    pub fn watch(&self) -> Option<CommitWatch> {
        if self.is_born() { CommitWatch::open(Path::new(&self.header_path)) } else { None }
    }
}

impl ExtFlow {
    /// Gives a watch of this flow's commits: only a Ward-Beck ring (ring.header) has them, not the CBC (Canadian Broadcasting Corporation) layout.
    ///
    /// Why: a rack reads the rings of the other racks (one process per rack) and waits for their commits.
    pub fn watch(&self) -> Option<CommitWatch> {
        if self.is_native() { CommitWatch::open(&self.dir.join("ring.header")) } else { None }
    }
}

#[cfg(target_os = "linux")]
fn futex_wait(word: &AtomicU32, seen: u32, timeout: Duration) {
    let relative_timeout = libc::timespec { tv_sec: timeout.as_secs() as libc::time_t, tv_nsec: timeout.subsec_nanos() as libc::c_long };
    // SAFETY: a FUTEX_WAIT on a valid shared word with a relative timeout. EAGAIN (the word changed), EINTR and
    // ETIMEDOUT all end the wait; the caller looks at the head again.
    unsafe {
        libc::syscall(libc::SYS_futex, word.as_ptr(), libc::FUTEX_WAIT, seen, &relative_timeout as *const libc::timespec, 0usize, 0u32);
    }
}

#[cfg(not(target_os = "linux"))]
fn futex_wait(_word: &AtomicU32, _seen: u32, timeout: Duration) {
    std::thread::sleep(timeout);
}

// Linux only: CommitWatch::open gives None on other systems, and the count uses getrusage(RUSAGE_THREAD) (Tap #56).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::Instant;

    fn ring(tag: &str) -> (std::path::PathBuf, MxlFlow) {
        let base = std::env::temp_dir().join(format!("wbs-mxl-wake-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let flow = MxlFlow::new(&base.to_string_lossy(), "dom", "wbs-flow-wake", "WAKE", 48000, 2, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        (base, flow)
    }

    /// A commit wakes a waiting reader at once; with no commit the wait ends at its timeout.
    /// Why: this is the whole contract of S14: wakes follow the audio, and a missed wake costs one block.
    #[test]
    fn a_commit_wakes_the_reader_and_silence_times_out() {
        let (base, flow) = ring("wake");
        let watch = flow.watch().expect("map of ring.header");
        let external = ExtFlow::native("wbs-flow-wake", "WAKE", "dom", std::path::PathBuf::from(flow.flow_dir())).expect("ring.header");
        assert!(external.watch().is_some(), "a ring of another process has a watch too");
        let seen = watch.seen();
        let start = Instant::now();
        assert!(!watch.wait(seen, Duration::from_millis(30)));
        assert!(start.elapsed() >= Duration::from_millis(25), "silence waits the whole timeout");
        let flow = Arc::new(flow);
        let writer = flow.clone();
        let writer_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            write_planar(&writer, &[vec![0.1; 48], vec![0.1; 48]]);
        });
        let start = Instant::now();
        assert!(watch.wait(seen, Duration::from_secs(2)));
        assert!(start.elapsed() < Duration::from_millis(500), "the commit woke the reader");
        writer_thread.join().unwrap();
        assert_eq!(flow.header().write_head, 48);
        // A commit before the wait ends it at once (no lost wake).
        let seen = watch.seen();
        write_planar(&flow, &[vec![0.1; 48], vec![0.1; 48]]);
        let start = Instant::now();
        assert!(watch.wait(seen, Duration::from_secs(2)));
        assert!(start.elapsed() < Duration::from_millis(50));
        let _ = fs::remove_dir_all(&base);
    }

    /// The wakes of a reader follow the commits: one wake for each block of audio, 50 a second in silence (the
    /// 20 milliseconds timeout), against 200 a second for the old 5 milliseconds poll in both. Run with --nocapture for the numbers.
    /// Why: the measure of S14 (voluntary context switches follow the audio), counted with getrusage(RUSAGE_THREAD).
    #[test]
    fn wakes_follow_the_audio() {
        fn nvcsw() -> i64 {
            // SAFETY: getrusage fills the zeroed struct.
            let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
            unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut usage) };
            usage.ru_nvcsw
        }
        let (base, flow) = ring("count");
        let flow = Arc::new(flow);
        let commit_watch = flow.watch().expect("map of ring.header");
        let span = Duration::from_millis(500);
        // One reader pass: `watch` waits for the commit, else the old 5 milliseconds sleep-poll. Gives (wakes, frames read).
        let pass = |watch: bool| {
            let (switches_before, start) = (nvcsw(), Instant::now());
            let mut cursor = flow.write_head();
            let mut frames = 0usize;
            while start.elapsed() < span {
                let seen = commit_watch.seen();
                let head = flow.write_head();
                let avail = (head + flow.buffer_length - cursor) % flow.buffer_length;
                if avail == 0 {
                    if watch { commit_watch.wait(seen, WAKE_TIMEOUT); } else { std::thread::sleep(Duration::from_millis(5)); }
                    continue;
                }
                frames += avail;
                cursor = head;
            }
            ((nvcsw() - switches_before) as f64 / span.as_secs_f64(), frames)
        };
        let (old_quiet, _) = pass(false);
        let (new_quiet, _) = pass(true);
        // A writer of 1024-frame blocks at 48 kHz (approximately 47 commits a second).
        let stop = Arc::new(AtomicBool::new(false));
        let (writer, st) = (flow.clone(), stop.clone());
        let th = std::thread::spawn(move || {
            let start = Instant::now();
            let mut sent = 0usize;
            while !st.load(Ordering::Relaxed) {
                let due = (start.elapsed().as_secs_f64() * 48000.0) as usize;
                if due >= sent + 1024 {
                    write_planar(&writer, &[vec![0.1; 1024], vec![0.1; 1024]]);
                    sent += 1024;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let (old_audio, old_frames) = pass(false);
        let (new_audio, new_frames) = pass(true);
        stop.store(true, Ordering::Relaxed);
        th.join().unwrap();
        println!("wakes/s  silence: poll {old_quiet:.0}, watch {new_quiet:.0}  |  1024-frame blocks: poll {old_audio:.0} ({old_frames} frames), watch {new_audio:.0} ({new_frames} frames)");
        assert!(new_quiet <= 60.0, "{new_quiet} wakes/s in silence");
        assert!(new_audio < old_audio, "watch {new_audio} vs poll {old_audio} wakes/s with audio");
        assert!(new_frames >= 1024 * 15, "the watch read the audio ({new_frames} frames)");
        let _ = fs::remove_dir_all(&base);
    }
}
