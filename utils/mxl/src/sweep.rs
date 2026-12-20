// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sweep of idle flows (Ward-Beck-Audio-Tap#79): a flow's shared memory goes when no writer has touched it for a
//! day and no process holds it. A reader that holds a flow never loses it.
//!
//! Why: every new flow id (a stream, a bucket, a placement) left its ring in /dev/shm for good: 1.5 GB in 404 flows on
//! 2026-12-18, 67 of them untouched for more than 10 h, from runs before.
//!
//! The rules, for each Ward-Beck flow folder (ring.header / ring.data / flow_def.json) under the shared memory base:
//! - Touched: the newest of the writer's TAI (International Atomic Time) stamp in ring.header (bytes 24 … 31, written at every commit) and the
//!   files' change times. The file times alone are not enough: a write through a map does not change them on tmpfs.
//! - Held, by a writer: the process named in flow_def.json (`writer`, claim.rs) still runs, also when it writes
//!   nothing (an unrouted output, a sleeping Tap).
//! - Held, by anyone: a shared lock (flock) on ring.header. The writer's maps (flow.rs) and every reader's commit
//!   watch (wake.rs, so every bucket module's input) take it for as long as they map the ring. The sweep removes a
//!   flow only with the exclusive lock in hand, so a holder and the sweep never overlap.
//! - Why a lock and not /proc/<pid>/maps: the Tap's processes are not dumpable (setcap), so their maps cannot be read,
//!   not even by the Tap itself. A lock works across them, and it ends by itself when a process crashes.
//! - Not swept: the libmxl layout (a `data` file and `grains/`). Its writers and readers are other programs that do
//!   not take this lock; libmxl has its own rules for them.
//! - A reader that maps a Ward-Beck ring without this crate (another program) is not seen. It keeps its own map,
//!   the pages stay until it unmaps them, so it never faults; it only stops seeing a ring that stood still for a day.
//!
//! - Unix only (Linux, macOS): on Windows the sweep does nothing (see `hold`).
//!
//! Where: apps/mxl runs it at the start of the engine process and every hour (WBS_MXL_SWEEP_HOURS sets the idle
//! time, 24 by default; 0 turns the sweep off; WBS_MXL_SWEEP_EVERY_S sets the time between sweeps, 3600 s by default). One log line each time: the count and the bytes freed.

use super::*;
use std::time::{Duration, SystemTime};

/// The idle time after which a flow that no one holds is removed. Why: the agreed rule of #79 is one day.
pub const SWEEP_IDLE: Duration = Duration::from_secs(24 * 3600);
/// The time between two sweeps. Why: the agreed rule of #79 is a sweep at start and each hour.
pub const SWEEP_EVERY: Duration = Duration::from_secs(3600);

/// What one sweep did. Why: the log line and the tests read it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Swept {
    /// The flows removed.
    pub flows: usize,
    /// The bytes of shared memory freed (the blocks the files had).
    pub bytes: u64,
    /// The idle flows kept because a process holds them (the lock, or a writer that still runs).
    pub held: usize,
}

/// Gives the idle time of WBS_MXL_SWEEP_HOURS (24 by default), or None when it is 0 (the sweep is off).
/// Why: an operator can measure the sweep with a shorter time, or turn it off.
pub fn sweep_idle_from_env() -> Option<Duration> {
    let h = std::env::var("WBS_MXL_SWEEP_HOURS").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(24.0);
    (h.is_finite() && h > 0.0).then(|| Duration::from_secs_f64(h * 3600.0))
}

/// Gives the time between two sweeps: WBS_MXL_SWEEP_EVERY_S seconds (at least 1), or SWEEP_EVERY (an hour) when it
/// is not set or not a number. Why: a test Tap measures the sweep in minutes, not in hours.
pub fn sweep_every_from_env() -> Duration {
    every_from(std::env::var("WBS_MXL_SWEEP_EVERY_S").ok().as_deref())
}

/// The parse of sweep_every_from_env. Why: the test reads it without setting the process's environment.
fn every_from(v: Option<&str>) -> Duration {
    v.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(|s| Duration::from_secs_f64(s.max(1.0)))
        .unwrap_or(SWEEP_EVERY)
}

/// Takes a shared lock on the open ring.header `f` at `path`, and gives the file back while it holds the lock. Gives
/// None when the sweep removed the file meanwhile (the open file is no longer the one at `path`).
///
/// Why: a holder keeps this file as long as it maps the ring, and the sweep removes only a flow it can lock alone.
/// The wait is for a sweep that holds the lock: a few unlinks, and only of a flow idle for a day.
/// Unix only: a Windows lock is mandatory (it would refuse the writer's own header write), and Windows refuses to
/// delete a mapped file anyway, so there the sweep does nothing.
pub(crate) fn hold(f: File, path: &Path) -> Option<File> {
    #[cfg(unix)]
    f.lock_shared().ok()?;
    same_file(&f, path).then_some(f)
}

/// Opens (makes) ring.header at `path` and holds it (`hold`). Tries again when the sweep removed it meanwhile.
/// Why: the writer holds the header before it writes the flow's files (flow.rs `initialise_files`).
pub(crate) fn hold_new(path: &Path) -> Option<File> {
    if !cfg!(unix) {
        return None;
    }
    (0..4).find_map(|_| {
        fs::create_dir_all(path.parent()?).ok()?;
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).ok()?;
        hold(f, path)
    })
}

#[cfg(unix)]
fn same_file(f: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (f.metadata(), fs::metadata(path)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(_f: &File, path: &Path) -> bool {
    path.exists()
}

/// The bytes a file takes (its blocks on Unix, as `du` counts them). Why: the log tells the memory freed.
fn size_on_disk(m: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.blocks() * 512
    }
    #[cfg(not(unix))]
    {
        m.len()
    }
}

/// The files of a Ward-Beck flow folder. Why: the sweep removes these and no other file.
const FLOW_FILES: [&str; 4] = ["ring.data", "ring.data.new", "flow_def.json", "ring.header"];

/// Removes the new ring files that a writer left half made in the flow folder `dir` (`ring.data.new`, and
/// `ring.data.new.<pid>-<n>` since each writer names its own: flow.rs initialise_files). Gives their bytes on disk.
/// Why: a writer that stopped between the make and the rename leaves one; the folder must still empty.
pub(crate) fn remove_new_data(dir: &Path) -> u64 {
    let mut bytes = 0;
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n.starts_with("ring.data.new")) {
            if let Ok(m) = fs::symlink_metadata(e.path()) {
                if fs::remove_file(e.path()).is_ok() {
                    bytes += size_on_disk(&m);
                }
            }
        }
    }
    bytes
}

/// Gives how long ago the flow in `dir` was touched: the newest of the header's TAI stamp and the files' times.
/// Why: see the file comment (a map write does not change a file's time).
fn idle_for(dir: &Path) -> Duration {
    let now = SystemTime::now();
    let mut idle = FLOW_FILES
        .iter()
        .filter_map(|n| fs::metadata(dir.join(n)).ok()?.modified().ok())
        .map(|t| now.duration_since(t).unwrap_or_default())
        .min()
        .unwrap_or(Duration::MAX);
    let mut h = [0u8; HEADER_SIZE];
    if File::open(dir.join("ring.header")).and_then(|mut f| f.read_exact(&mut h)).is_ok() {
        let r = unpack_header(&h);
        if r.magic == HEADER_MAGIC && r.tai_timestamp_ns != 0 {
            idle = idle.min(Duration::from_nanos(current_tai_ns().saturating_sub(r.tai_timestamp_ns)));
        }
    }
    idle
}

/// What the sweep did with one flow folder.
#[derive(Debug, PartialEq, Eq)]
enum Fate {
    Kept,
    Held,
    Removed(u64),
}

/// Removes the flow in `dir` when it is idle for `idle` and no one holds it. Why: the rules of the file comment.
fn sweep_flow(dir: &Path, idle: Duration) -> Fate {
    let (def, header) = (dir.join("flow_def.json"), dir.join("ring.header"));
    if idle_for(dir) < idle {
        return Fate::Kept;
    }
    if claim::writer_runs(&def) {
        return Fate::Held;
    }
    // The exclusive lock: refused while a writer or a reader holds the ring. An unborn listing has no header yet;
    // the lock file made here keeps a writer that is born just now from losing its files to the sweep.
    let Ok(lock) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&header) else {
        return Fate::Kept;
    };
    if lock.try_lock().is_err() {
        return Fate::Held;
    }
    // Look again with the lock in hand: a writer may have taken the flow between the first look and the lock.
    if idle_for(dir) < idle || claim::writer_runs(&def) {
        return Fate::Held;
    }
    let mut bytes = 0;
    for n in FLOW_FILES {
        let p = dir.join(n);
        if let Ok(m) = fs::symlink_metadata(&p) {
            if fs::remove_file(&p).is_ok() {
                bytes += size_on_disk(&m);
            }
        }
    }
    bytes += remove_new_data(dir);
    drop(lock);
    let _ = fs::remove_dir(dir);
    Fate::Removed(bytes)
}

/// Walks a domain folder (nested domains too, 3 levels at the most) and sweeps each Ward-Beck flow in it.
fn sweep_dir(dir: &Path, idle: Duration, depth: usize, out: &mut Swept) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        // Never follow a link (the convenience links point at flows that are swept where they are).
        if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let p = e.path();
        if p.join("data").exists() {
            continue; // The libmxl layout: not ours (file comment).
        }
        if p.join("ring.header").exists() || p.join("flow_def.json").exists() {
            match sweep_flow(&p, idle) {
                Fate::Removed(b) => {
                    out.flows += 1;
                    out.bytes += b;
                }
                Fate::Held => out.held += 1,
                Fate::Kept => {}
            }
        } else if depth < 3 {
            sweep_dir(&p, idle, depth + 1, out);
        }
    }
}

/// Sweeps every domain under `base`: removes each Ward-Beck flow that no writer touched for `idle` and that no
/// process holds. Why: see the file comment; apps/mxl calls it at start and each hour.
pub fn sweep_idle_flows(base: &Path, idle: Duration) -> Swept {
    let mut out = Swept::default();
    // Not on Windows: see `hold`.
    if cfg!(unix) {
        sweep_dir(base, idle, 1, &mut out);
    }
    out
}

/// Gives the log line of one sweep. Why: one line, the count and the bytes freed, the same at start and each hour.
pub fn sweep_line(s: &Swept, idle: Duration) -> String {
    format!(
        "sweep: {} idle flow{} removed, {:.1} MB freed (untouched {} h, no holder); {} idle kept, held",
        s.flows,
        if s.flows == 1 { "" } else { "s" },
        s.bytes as f64 / 1e6,
        (idle.as_secs_f64() / 3600.0 * 10.0).round() / 10.0,
        s.held
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn base(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wbs-mxl-sweep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// A born flow with one write, and no live writer: its flow_def.json names no process (an older Tap's, or a
    /// writer that ended), as the flows of the runs before.
    fn orphan(b: &Path, id: &str) -> MxlFlow {
        let f = MxlFlow::new(&b.to_string_lossy(), "dom", id, id, 48000, 2, 4800, 256, "generator");
        f.set_clock_locked(false);
        f.birth();
        write_planar(&f, &[vec![0.25; 120], vec![0.25; 120]]);
        let mut def = read_json_file(Path::new(&f.definition_path)).unwrap();
        def.as_object_mut().unwrap().remove("writer");
        write_json_file(Path::new(&f.definition_path), &def).unwrap();
        f
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);
    const OLD: Duration = Duration::from_secs(25 * 3600);

    #[test]
    fn an_old_untouched_flow_is_removed() {
        let b = base("old");
        let f = orphan(&b, "wbs-flow-old");
        let dir = std::path::PathBuf::from(f.flow_dir());
        drop(f); // the writer is gone: its maps and its lock go with it
        age_dir(&dir, OLD);
        let s = sweep_idle_flows(&b, DAY);
        assert_eq!((s.flows, s.held), (1, 0));
        assert!(s.bytes >= 2 * 4800 * 4, "the ring's bytes are counted: {}", s.bytes);
        assert!(!dir.exists(), "the folder is gone");
        assert!(b.join("dom").exists(), "the domain stays");
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn an_old_flow_with_a_reader_is_kept() {
        let b = base("reader");
        let f = orphan(&b, "wbs-flow-read");
        let dir = std::path::PathBuf::from(f.flow_dir());
        drop(f);
        age_dir(&dir, OLD);
        // A bucket module reads it (another process in the Tap): its commit watch maps the header and holds it.
        let e = ExtFlow::native("wbs-flow-read", "READ", "dom", dir.clone()).unwrap();
        let w = CommitWatch::open(&dir.join("ring.header")).expect("a reader's watch");
        let s = sweep_idle_flows(&b, DAY);
        assert_eq!((s.flows, s.held), (0, 1));
        assert!(dir.join("ring.data").exists() && dir.join("ring.header").exists() && dir.join("flow_def.json").exists());
        assert_eq!(e.read_planar(0, 120)[0][0], 0.25, "the reader still reads the ring");
        // The reader lets go: the next sweep frees it.
        drop(w);
        assert_eq!(sweep_idle_flows(&b, DAY).flows, 1);
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn an_old_flow_whose_writer_still_maps_it_is_kept() {
        let b = base("writer");
        let f = orphan(&b, "wbs-flow-idle-writer");
        let dir = std::path::PathBuf::from(f.flow_dir());
        age_dir(&dir, OLD);
        // The writer (this process) still has its maps, and its flow_def.json names no process: its lock keeps it.
        let s = sweep_idle_flows(&b, DAY);
        assert_eq!((s.flows, s.held), (0, 1));
        assert!(dir.join("ring.data").exists());
        // A writer named in flow_def.json that still runs keeps it too, with no lock.
        drop(f);
        let mut def = json!({"flow_id": "wbs-flow-idle-writer"});
        claim::claim(&mut def);
        write_json_file(&dir.join("flow_def.json"), &def).unwrap();
        age_dir(&dir, OLD);
        let s = sweep_idle_flows(&b, DAY);
        assert_eq!((s.flows, s.held), (0, 1));
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_fresh_flow_is_kept() {
        let b = base("fresh");
        let f = orphan(&b, "wbs-flow-fresh");
        let dir = std::path::PathBuf::from(f.flow_dir());
        drop(f);
        // Written an hour ago: kept, and not counted as held.
        age_dir(&dir, Duration::from_secs(3600));
        assert_eq!(sweep_idle_flows(&b, DAY), Swept::default());
        assert!(dir.join("ring.data").exists());
        // Old files but a fresh header stamp (a writer that writes through its map): kept.
        age_dir(&dir, OLD);
        let mut h = fs::read(dir.join("ring.header")).unwrap();
        h[24..32].copy_from_slice(&current_tai_ns().to_le_bytes());
        let fh = OpenOptions::new().write(true).open(dir.join("ring.header")).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&fh, &h, 0).unwrap();
        fh.set_modified(SystemTime::now() - OLD).unwrap();
        assert_eq!(sweep_idle_flows(&b, DAY), Swept::default());
        assert!(dir.join("ring.data").exists());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_libmxl_flow_and_a_link_are_left_alone() {
        let b = base("libmxl");
        let sdk = b.join("dom").join("4d584c68.mxl-flow");
        fs::create_dir_all(sdk.join("grains")).unwrap();
        fs::write(sdk.join("data"), [0u8; 64]).unwrap();
        fs::write(sdk.join("flow_def.json"), "{}").unwrap();
        for n in ["data", "flow_def.json"] {
            OpenOptions::new().write(true).open(sdk.join(n)).unwrap().set_modified(SystemTime::now() - OLD).unwrap();
        }
        assert_eq!(sweep_idle_flows(&b, DAY), Swept::default());
        assert!(sdk.join("data").exists());
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn a_writer_born_again_after_a_sweep_writes_a_fresh_ring() {
        let b = base("reborn");
        let f = orphan(&b, "wbs-flow-again");
        let dir = std::path::PathBuf::from(f.flow_dir());
        drop(f);
        age_dir(&dir, OLD);
        assert_eq!(sweep_idle_flows(&b, DAY).flows, 1);
        let g = orphan(&b, "wbs-flow-again");
        assert!(g.is_born() && dir.join("ring.data").exists());
        let e = ExtFlow::native("wbs-flow-again", "AGAIN", "dom", dir.clone()).unwrap();
        assert_eq!(e.read_planar(0, 120)[1][0], 0.25);
        let _ = fs::remove_dir_all(&b);
    }

    #[test]
    fn the_env_sets_or_stops_the_sweep() {
        // Not set in the test run: one day.
        if std::env::var("WBS_MXL_SWEEP_HOURS").is_err() {
            assert_eq!(sweep_idle_from_env(), Some(SWEEP_IDLE));
        }
        assert_eq!(every_from(None), SWEEP_EVERY);
        assert_eq!(every_from(Some("60")), Duration::from_secs(60));
        assert_eq!(every_from(Some("0.2")), Duration::from_secs(1), "one second at the least");
        assert_eq!(every_from(Some("0")), SWEEP_EVERY);
        assert_eq!(every_from(Some("soon")), SWEEP_EVERY);
        let line = sweep_line(&Swept { flows: 2, bytes: 23_040_000, held: 1 }, SWEEP_IDLE);
        assert_eq!(line, "sweep: 2 idle flows removed, 23.0 MB freed (untouched 24 h, no holder); 1 idle kept, held");
    }

    /// Ages the flow folder `dir` (see `age`). Why: most tests drop the flow first, as a run that ended.
    fn age_dir(dir: &Path, by: Duration) {
        let mut h = fs::read(dir.join("ring.header")).unwrap();
        let t = current_tai_ns() - by.as_nanos() as u64;
        h[24..32].copy_from_slice(&t.to_le_bytes());
        // In place: a holder's map of the header must stay valid.
        let fh = OpenOptions::new().write(true).open(dir.join("ring.header")).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&fh, &h, 0).unwrap();
        let then = SystemTime::now() - by;
        for n in FLOW_FILES {
            if let Ok(fh) = OpenOptions::new().write(true).open(dir.join(n)) {
                fh.set_modified(then).unwrap();
            }
        }
    }
}
