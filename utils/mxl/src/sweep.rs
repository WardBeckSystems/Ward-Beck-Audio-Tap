// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sweep of idle flows (Ward-Beck-Audio-Tap#79): a flow's shared memory goes when no writer has touched it for a
//! day and no process holds it. A reader that holds a flow never loses it.
//!
//! Why: every new flow id (a stream, a bucket, a placement) left its ring in /dev/shm for good: 1.5 GB in 404 flows on
//! 2026-12-18, 67 of them untouched for more than 10 hours, from runs before.
//!
//! The rules, for each Ward-Beck flow folder (ring.header / ring.data / flow_def.json) under the shared memory base:
//! - Touched: the newest of the writer's TAI (International Atomic Time) stamp in ring.header (bytes 24 … 31, written at every commit) and the
//!   files' change times. The file times alone are not enough: a write through a map does not change them on tmpfs.
//! - Held, by a writer: the process named in flow_def.json (`writer`, claim.rs) still runs, also when it writes
//!   nothing (an unrouted output, a sleeping Tap).
//! - Held, by anyone: a shared lock (flock) on ring.header. The writer's maps (files.rs) and every reader's commit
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
pub fn sweep_idle_from_environment() -> Option<Duration> {
    let hours = std::env::var("WBS_MXL_SWEEP_HOURS").ok().and_then(|value| value.trim().parse::<f64>().ok()).unwrap_or(24.0);
    (hours.is_finite() && hours > 0.0).then(|| Duration::from_secs_f64(hours * 3600.0))
}

/// Gives the time between two sweeps: WBS_MXL_SWEEP_EVERY_S seconds (at least 1), or SWEEP_EVERY (an hour) when it
/// is not set or not a number. Why: a test Tap measures the sweep in minutes, not in hours.
pub fn sweep_every_from_environment() -> Duration {
    every_from_text(std::env::var("WBS_MXL_SWEEP_EVERY_S").ok().as_deref())
}

/// The parse of sweep_every_from_environment. Why: the test reads it without setting the process's environment.
fn every_from_text(value: Option<&str>) -> Duration {
    value.and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
        .map(|seconds| Duration::from_secs_f64(seconds.max(1.0)))
        .unwrap_or(SWEEP_EVERY)
}

/// Takes a shared lock on the open ring.header `f` at `path`, and gives the file back while it holds the lock. Gives
/// None when the sweep removed the file meanwhile (the open file is no longer the one at `path`).
///
/// Why: a holder keeps this file as long as it maps the ring, and the sweep removes only a flow it can lock alone.
/// The wait is for a sweep that holds the lock: a few unlinks, and only of a flow idle for a day.
/// Unix only: a Windows lock is mandatory (it would refuse the writer's own header write), and Windows refuses to
/// delete a mapped file anyway, so there the sweep does nothing.
pub(crate) fn hold(file: File, path: &Path) -> Option<File> {
    #[cfg(unix)]
    file.lock_shared().ok()?;
    same_file(&file, path).then_some(file)
}

/// Opens (makes) ring.header at `path` and holds it (`hold`). Tries again when the sweep removed it meanwhile.
/// Why: the writer holds the header before it writes the flow's files (files.rs `FlowFiles::create`).
pub(crate) fn hold_new(path: &Path) -> Option<File> {
    if !cfg!(unix) {
        return None;
    }
    (0..4).find_map(|_| {
        fs::create_dir_all(path.parent()?).ok()?;
        let file = wbs_common::open_options_without_links().read(true).write(true).create(true).truncate(false).open(path).ok()?;
        hold(file, path)
    })
}

#[cfg(unix)]
fn same_file(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), fs::metadata(path)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(_file: &File, path: &Path) -> bool {
    path.exists()
}

/// The bytes a file takes (its blocks on Unix, as `du` counts them). Why: the log tells the memory freed.
fn size_on_disk(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks() * 512
    }
    #[cfg(not(unix))]
    {
        metadata.len()
    }
}

/// The files of a Ward-Beck flow folder. Why: the sweep removes these and no other file.
const FLOW_FILES: [&str; 4] = ["ring.data", "ring.data.new", "flow_def.json", "ring.header"];

/// Removes the new ring files that a writer left half made in the flow folder `dir` (`ring.data.new`, and
/// `ring.data.new.<pid>-<n>` since each writer names its own: files.rs `FlowFiles::create`). Gives their bytes on disk.
/// Why: a writer that stopped between the make and the rename leaves one; the folder must still empty.
pub(crate) fn remove_new_data(folder: &Path) -> u64 {
    let mut bytes = 0;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with("ring.data.new")) {
            if let Ok(metadata) = fs::symlink_metadata(entry.path()) {
                if fs::remove_file(entry.path()).is_ok() {
                    bytes += size_on_disk(&metadata);
                }
            }
        }
    }
    bytes
}

/// Gives how long ago the flow in `dir` was touched: the newest of the header's TAI stamp and the files' times.
/// Why: see the file comment (a map write does not change a file's time).
fn idle_for(folder: &Path) -> Duration {
    let now = SystemTime::now();
    let mut idle = FLOW_FILES
        .iter()
        .filter_map(|name| fs::metadata(folder.join(name)).ok()?.modified().ok())
        .map(|modified_time| now.duration_since(modified_time).unwrap_or_default())
        .min()
        .unwrap_or(Duration::MAX);
    let mut header_bytes = [0u8; HEADER_SIZE];
    if File::open(folder.join("ring.header")).and_then(|mut file| file.read_exact(&mut header_bytes)).is_ok() {
        let header = unpack_header(&header_bytes);
        if header.magic == HEADER_MAGIC && header.tai_timestamp_ns != 0 {
            idle = idle.min(Duration::from_nanos(current_tai_ns().saturating_sub(header.tai_timestamp_ns)));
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
fn sweep_flow(folder: &Path, idle: Duration) -> Fate {
    let (definition, header) = (folder.join("flow_def.json"), folder.join("ring.header"));
    if idle_for(folder) < idle {
        return Fate::Kept;
    }
    if claim::writer_runs(&definition) {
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
    if idle_for(folder) < idle || claim::writer_runs(&definition) {
        return Fate::Held;
    }
    let mut bytes = 0;
    for name in FLOW_FILES {
        let path = folder.join(name);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if fs::remove_file(&path).is_ok() {
                bytes += size_on_disk(&metadata);
            }
        }
    }
    bytes += remove_new_data(folder);
    drop(lock);
    let _ = fs::remove_dir(folder);
    Fate::Removed(bytes)
}

/// Walks a domain folder (nested domains too, 3 levels at the most) and sweeps each Ward-Beck flow in it.
fn sweep_folder(folder: &Path, idle: Duration, depth: usize, out: &mut Swept) {
    let Ok(rd) = fs::read_dir(folder) else { return };
    for entry in rd.flatten() {
        // Never follow a link (the convenience links point at flows that are swept where they are).
        if !entry.file_type().map(|modified_time| modified_time.is_dir()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        if path.join("data").exists() {
            continue; // The libmxl layout: not ours (file comment).
        }
        if path.join("ring.header").exists() || path.join("flow_def.json").exists() {
            match sweep_flow(&path, idle) {
                Fate::Removed(b) => {
                    out.flows += 1;
                    out.bytes += b;
                }
                Fate::Held => out.held += 1,
                Fate::Kept => {}
            }
        } else if depth < 3 {
            sweep_folder(&path, idle, depth + 1, out);
        }
    }
}

/// Sweeps every domain under `base`: removes each Ward-Beck flow that no writer touched for `idle` and that no
/// process holds. Why: see the file comment; apps/mxl calls it at start and each hour.
pub fn sweep_idle_flows(base: &Path, idle: Duration) -> Swept {
    let mut out = Swept::default();
    // Not on Windows: see `hold`.
    if cfg!(unix) {
        sweep_folder(base, idle, 1, &mut out);
    }
    out
}

/// Gives the log line of one sweep. Why: one line, the count and the bytes freed, the same at start and each hour.
pub fn sweep_line(seconds: &Swept, idle: Duration) -> String {
    format!(
        "sweep: {} idle flow{} removed, {:.1} MB freed (untouched {} h, no holder); {} idle kept, held",
        seconds.flows,
        if seconds.flows == 1 { "" } else { "s" },
        seconds.bytes as f64 / 1e6,
        (idle.as_secs_f64() / 3600.0 * 10.0).round() / 10.0,
        seconds.held
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn base(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("wbs-mxl-sweep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    /// A born flow with one write, and no live writer: its flow_def.json names no process (an older Tap's, or a
    /// writer that ended), as the flows of the runs before.
    fn orphan(base_folder: &Path, id: &str) -> MxlFlow {
        let flow = MxlFlow::new(&base_folder.to_string_lossy(), "dom", id, id, 48000, 2, 4800, 256, "generator");
        flow.set_clock_locked(false);
        flow.birth();
        write_planar(&flow, &[vec![0.25; 120], vec![0.25; 120]]);
        let mut definition = read_json_file(Path::new(&flow.files.definition_path)).unwrap();
        definition.as_object_mut().unwrap().remove("writer");
        write_json_file(Path::new(&flow.files.definition_path), &definition).unwrap();
        flow
    }

    const DAY: Duration = Duration::from_secs(24 * 3600);
    const OLD: Duration = Duration::from_secs(25 * 3600);

    #[test]
    fn an_old_untouched_flow_is_removed() {
        let base_folder = base("old");
        let flow = orphan(&base_folder, "wbs-flow-old");
        let folder = std::path::PathBuf::from(flow.flow_dir());
        drop(flow); // the writer is gone: its maps and its lock go with it
        age_folder(&folder, OLD);
        // Another test of this binary (claim.rs) starts processes: between its fork and the start of its program, the new process holds a
        // copy of every lock of this one, so the flow can show as held for a moment. Sweep again while it does.
        let mut swept = sweep_idle_flows(&base_folder, DAY);
        for _ in 0..100 {
            if swept.held == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            swept = sweep_idle_flows(&base_folder, DAY);
        }
        assert_eq!((swept.flows, swept.held), (1, 0));
        assert!(swept.bytes >= 2 * 4800 * 4, "the ring's bytes are counted: {}", swept.bytes);
        assert!(!folder.exists(), "the folder is gone");
        assert!(base_folder.join("dom").exists(), "the domain stays");
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn an_old_flow_with_a_reader_is_kept() {
        let base_folder = base("reader");
        let flow = orphan(&base_folder, "wbs-flow-read");
        let folder = std::path::PathBuf::from(flow.flow_dir());
        drop(flow);
        age_folder(&folder, OLD);
        // A bucket module reads it (another process in the Tap): its commit watch maps the header and holds it.
        let external = ExtFlow::native("wbs-flow-read", "READ", "dom", folder.clone()).unwrap();
        let watch = CommitWatch::open(&folder.join("ring.header")).expect("a reader's watch");
        let swept = sweep_idle_flows(&base_folder, DAY);
        assert_eq!((swept.flows, swept.held), (0, 1));
        assert!(folder.join("ring.data").exists() && folder.join("ring.header").exists() && folder.join("flow_def.json").exists());
        assert_eq!(external.read_planar(0, 120)[0][0], 0.25, "the reader still reads the ring");
        // The reader lets go: the next sweep frees it.
        drop(watch);
        assert_eq!(sweep_idle_flows(&base_folder, DAY).flows, 1);
        assert!(!folder.exists());
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn an_old_flow_whose_writer_still_maps_it_is_kept() {
        let base_folder = base("writer");
        let flow = orphan(&base_folder, "wbs-flow-idle-writer");
        let folder = std::path::PathBuf::from(flow.flow_dir());
        age_folder(&folder, OLD);
        // The writer (this process) still has its maps, and its flow_def.json names no process: its lock keeps it.
        let swept = sweep_idle_flows(&base_folder, DAY);
        assert_eq!((swept.flows, swept.held), (0, 1));
        assert!(folder.join("ring.data").exists());
        // A writer named in flow_def.json that still runs keeps it too, with no lock.
        drop(flow);
        let mut definition = json!({"flow_id": "wbs-flow-idle-writer"});
        claim::claim(&mut definition);
        write_json_file(&folder.join("flow_def.json"), &definition).unwrap();
        age_folder(&folder, OLD);
        let swept = sweep_idle_flows(&base_folder, DAY);
        assert_eq!((swept.flows, swept.held), (0, 1));
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn a_fresh_flow_is_kept() {
        let base_folder = base("fresh");
        let flow = orphan(&base_folder, "wbs-flow-fresh");
        let folder = std::path::PathBuf::from(flow.flow_dir());
        drop(flow);
        // Written an hour ago: kept, and not counted as held.
        age_folder(&folder, Duration::from_secs(3600));
        assert_eq!(sweep_idle_flows(&base_folder, DAY), Swept::default());
        assert!(folder.join("ring.data").exists());
        // Old files but a fresh header stamp (a writer that writes through its map): kept.
        age_folder(&folder, OLD);
        let mut header_bytes = fs::read(folder.join("ring.header")).unwrap();
        header_bytes[24..32].copy_from_slice(&current_tai_ns().to_le_bytes());
        let header_file = OpenOptions::new().write(true).open(folder.join("ring.header")).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&header_file, &header_bytes, 0).unwrap();
        header_file.set_modified(SystemTime::now() - OLD).unwrap();
        assert_eq!(sweep_idle_flows(&base_folder, DAY), Swept::default());
        assert!(folder.join("ring.data").exists());
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn a_libmxl_flow_and_a_link_are_left_alone() {
        let base_folder = base("libmxl");
        let sdk = base_folder.join("dom").join("4d584c68.mxl-flow");
        fs::create_dir_all(sdk.join("grains")).unwrap();
        fs::write(sdk.join("data"), [0u8; 64]).unwrap();
        fs::write(sdk.join("flow_def.json"), "{}").unwrap();
        for name in ["data", "flow_def.json"] {
            OpenOptions::new().write(true).open(sdk.join(name)).unwrap().set_modified(SystemTime::now() - OLD).unwrap();
        }
        assert_eq!(sweep_idle_flows(&base_folder, DAY), Swept::default());
        assert!(sdk.join("data").exists());
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn a_writer_born_again_after_a_sweep_writes_a_fresh_ring() {
        let base_folder = base("reborn");
        let flow = orphan(&base_folder, "wbs-flow-again");
        let folder = std::path::PathBuf::from(flow.flow_dir());
        drop(flow);
        age_folder(&folder, OLD);
        assert_eq!(sweep_idle_flows(&base_folder, DAY).flows, 1);
        let again = orphan(&base_folder, "wbs-flow-again");
        assert!(again.is_born() && folder.join("ring.data").exists());
        let external = ExtFlow::native("wbs-flow-again", "AGAIN", "dom", folder.clone()).unwrap();
        assert_eq!(external.read_planar(0, 120)[1][0], 0.25);
        let _ = fs::remove_dir_all(&base_folder);
    }

    #[test]
    fn the_environment_sets_or_stops_the_sweep() {
        // Not set in the test run: one day.
        if std::env::var("WBS_MXL_SWEEP_HOURS").is_err() {
            assert_eq!(sweep_idle_from_environment(), Some(SWEEP_IDLE));
        }
        assert_eq!(every_from_text(None), SWEEP_EVERY);
        assert_eq!(every_from_text(Some("60")), Duration::from_secs(60));
        assert_eq!(every_from_text(Some("0.2")), Duration::from_secs(1), "one second at the least");
        assert_eq!(every_from_text(Some("0")), SWEEP_EVERY);
        assert_eq!(every_from_text(Some("soon")), SWEEP_EVERY);
        let line = sweep_line(&Swept { flows: 2, bytes: 23_040_000, held: 1 }, SWEEP_IDLE);
        assert_eq!(line, "sweep: 2 idle flows removed, 23.0 MB freed (untouched 24 h, no holder); 1 idle kept, held");
    }

    /// Ages the flow folder `dir` (see `age`). Why: most tests drop the flow first, as a run that ended.
    fn age_folder(folder: &Path, by: Duration) {
        let mut header_bytes = fs::read(folder.join("ring.header")).unwrap();
        let tai_time = current_tai_ns() - by.as_nanos() as u64;
        header_bytes[24..32].copy_from_slice(&tai_time.to_le_bytes());
        // In place: a holder's map of the header must stay valid.
        let header_file = OpenOptions::new().write(true).open(folder.join("ring.header")).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&header_file, &header_bytes, 0).unwrap();
        let then = SystemTime::now() - by;
        for name in FLOW_FILES {
            if let Ok(header_file) = OpenOptions::new().write(true).open(folder.join(name)) {
                header_file.set_modified(then).unwrap();
            }
        }
    }
}
