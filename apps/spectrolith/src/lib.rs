// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The spectrolith: the BS.1770 meters (momentary, short-term, integrated, peak) of every MXL (Media eXchange Layer) flow and the spectra of
//! the first flows, every 20 milliseconds grain, from one batch on the GPU (Graphics Processing Unit). A Tap plugin and an install option.
//!
//! Why: GPU audit R.1 (Tap #36; docs/GPU.md §5.6). The analysis of many flows is the one job where the GPU wins and a
//! late result is not heard: "read N rings per 20 milliseconds grain, one upload, write spectra + meter values back as a data
//! ring". The deadline rule (docs/GPU.md §6) allows the GPU here and nowhere in a 1 millisecond path.
//!
//! How:
//! - The work runs in a child process, `ward-beck-spectrolith` (apps/spectrolith/worker), not in the Tap: it links
//!   wgpu, and no graphics library may be in the Tap's build (host/tests/modular.rs). With no GPU (or no driver) the
//!   worker runs the CPU (Central Processing Unit) path of the same kernels.
//! - The worker writes `spectrolith.ring` + `flows.json` (format.rs) into `wbs-spectrolith` beside the shared memory folder
//!   (`/dev/shm/wbs-spectrolith`). This plugin starts the worker, starts it again when it stops, and serves the ring.
//! - The Tap runs it only when the user chose it: `"spectrolith": true` in tap.json; WBS_SPECTROLITH=1 / 0 overrides
//!   it. Not installed: nothing starts, and /api/spectrolith says so.
//!
//! API (Application Programming Interface):
//! - GET /api/spectrolith: {installed, worker, path, grain, every flow's M / S / I / peak}; `?flows=0` without the
//!   flows; `?flow=<id>` that one flow, with its spectrum in decibels when it has one.
//! - GET /api/spectrolith/ring: the newest slot as bytes (a page draws the spectra from it on WebGL): the headers
//!   X-Spectrolith-Flows, -Spectra, -Bins, -Record, -Seq, -Gen give its layout (format.rs).
//!
//! Files: lib.rs (the install switch, the worker, the reading of the ring), format.rs (the ring; the worker includes it
//! too), plugin.rs (the routes).

pub mod format;
pub mod plugin;
pub use plugin::plug;

use format::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// True when the spectrolith is installed: WBS_SPECTROLITH=1 / 0, else tap.json "spectrolith" (false when it is not
/// there). Why: an install option; without it nothing starts.
pub fn installed() -> bool {
    match std::env::var("WBS_SPECTROLITH").ok().as_deref().map(str::trim) {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") => false,
        _ => wbs_common::profile::configuration().rest.get("spectrolith").and_then(|value| value.as_bool()).unwrap_or(false),
    }
}

/// The folder of the data ring: WBS_SPECTROLITH_OUT, else `wbs-spectrolith` beside the shared memory folder.
/// Why: a dry-run Tap with its own WBS_SHM_BASE gets its own ring too.
pub fn out_directory() -> PathBuf {
    if let Some(path) = std::env::var_os("WBS_SPECTROLITH_OUT").filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    let shared_memory_base = PathBuf::from(wbs_common::shared_memory_base());
    shared_memory_base.parent().map(|parent| parent.to_path_buf()).unwrap_or_else(std::env::temp_dir).join("wbs-spectrolith")
}

/// The worker's file name on this system.
fn worker_name() -> &'static str {
    if cfg!(windows) {
        "ward-beck-spectrolith.exe"
    } else {
        "ward-beck-spectrolith"
    }
}

/// The folder of the split Tap's named links (host/src/racks/supervisor.rs LINK_DIR). Why: `ward-beck-spectrolith`
/// there is the Tap itself (the bucket named spectrolith), never the worker.
const LINK_DIRECTORY: &str = "ward-beck.processes";

/// Finds the worker: WBS_SPECTROLITH_BIN, else beside the Tap's binary (or one folder up, for the process names of a
/// split Tap), else on the PATH. Why: the installers put it beside the Tap.
pub fn worker_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WBS_SPECTROLITH_BIN").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    pick_worker(&std::env::current_exe().ok()?, std::env::var_os("PATH").as_deref())
}

/// Gives the first real worker for the Tap binary `executable`: beside it, one folder up, then on `path`. Skips a candidate
/// that is the Tap itself: in a `ward-beck.processes` folder, or the same file (device + inode) as `executable`.
///
/// Why: Tap #70. In a split Tap the bucket runs from `ward-beck.processes/ward-beck-spectrolith`, a hard link of the
/// Tap; found first, it started a second Tap every 5 s (which could not bind and stopped) and the GPU worker never ran.
fn pick_worker(executable: &Path, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let own_metadata = std::fs::metadata(executable).ok();
    let here = executable.ancestors().skip(1).take(2).map(|directory| directory.join(worker_name()));
    let on_path = path.into_iter().flat_map(std::env::split_paths).map(|directory| directory.join(worker_name()));
    here.chain(on_path).find(|candidate| candidate.is_file() && !is_the_tap(candidate, own_metadata.as_ref()))
}

/// True when `p` is the Tap and not a worker: it sits in the links folder, or is the same file as `me` (the Tap).
fn is_the_tap(path: &Path, own_metadata: Option<&std::fs::Metadata>) -> bool {
    if path.parent().and_then(Path::file_name).is_some_and(|name| name == LINK_DIRECTORY) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Some(own), Ok(metadata)) = (own_metadata, std::fs::metadata(path)) {
            return metadata.dev() == own.dev() && metadata.ino() == own.ino();
        }
    }
    #[cfg(not(unix))]
    let _ = own_metadata;
    false
}

/// Gives (the pause before the worker is started again, the pause after that) for a worker that ran `ran`: 5 s, doubled
/// after each short run (under 60 s) up to 5 minutes, back to 5 s after a run of 60 s or more.
/// Why: a worker that cannot start must not fill the log (Tap #70: 720 starts an hour).
fn next_pause(pause: Duration, ran: Duration) -> (Duration, Duration) {
    let wait = if ran >= Duration::from_secs(60) { FIRST_PAUSE } else { pause };
    (wait, (wait * 2).min(Duration::from_secs(300)))
}

const FIRST_PAUSE: Duration = Duration::from_secs(5);

/// The worker as this plugin sees it. Why: the API shows it.
#[derive(Default)]
struct Worker {
    process_id: Option<u32>,
    starts: u64,
    error: Option<String>,
    path: Option<PathBuf>,
    last: Vec<String>,
}

fn worker() -> &'static Mutex<Worker> {
    static WORKER: OnceLock<Mutex<Worker>> = OnceLock::new();
    WORKER.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Worker> {
    worker().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts the worker and keeps it running (started again 5 s after it stops, longer when it keeps stopping:
/// next_pause), when installed.
///
/// Why: the plugin's start. The worker dies with the Tap (Linux: PR_SET_PDEATHSIG from this thread, which never ends).
pub fn start() {
    if !installed() {
        return;
    }
    wbs_common::spawn_named("spectrolith", || {
        let mut pause = FIRST_PAUSE;
        loop {
            let Some(path) = worker_path() else {
                lock().error =
                    Some(format!("{} not found beside the Tap (WBS_SPECTROLITH_BIN names it)", worker_name()));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            };
            // The worker writes its ring here: a folder that another user made could lead the writes anywhere.
            let out = out_directory();
            if !wbs_common::claim_private_folder(&out) {
                lock().error = Some(format!("{} is not this user's own folder", out.display()));
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            let mut command = Command::new(&path);
            // The worker reads the same flows as the Tap (the private folder may not be /dev/shm/mxl).
            if std::env::var_os("WBS_SPECTROLITH_SHM").is_none() {
                command.arg("--shm").arg(wbs_common::shared_memory_base());
            }
            command.arg("--out").arg(out).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            #[cfg(target_os = "linux")]
            unsafe {
                use std::os::unix::process::CommandExt;
                command.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
            let began = std::time::Instant::now();
            let wait = match command.spawn() {
                Ok(mut child) => {
                    {
                        let mut state = lock();
                        state.process_id = Some(child.id());
                        state.starts += 1;
                        state.error = None;
                        state.path = Some(path.clone());
                    }
                    wbs_log::information("spectrolith", &format!("worker {} started (pid {})", path.display(), child.id()));
                    if let Some(standard_error) = child.stderr.take() {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(standard_error).lines().map_while(Result::ok) {
                            wbs_log::information("spectrolith", &line);
                            let mut state = lock();
                            state.last.push(line);
                            let count = state.last.len();
                            if count > 8 {
                                state.last.drain(..count - 8);
                            }
                        }
                    }
                    let exit_status = child.wait();
                    let wait;
                    (wait, pause) = next_pause(pause, began.elapsed());
                    let mut state = lock();
                    state.process_id = None;
                    state.error = Some(format!("worker stopped: {exit_status:?}"));
                    wbs_log::warn(
                        "spectrolith",
                        &format!("worker stopped ({exit_status:?}); starting it again in {} s", wait.as_secs()),
                    );
                    wait
                }
                Err(error) => {
                    let wait;
                    (wait, pause) = next_pause(pause, Duration::ZERO);
                    lock().error = Some(format!("{}: {error}", path.display()));
                    wait
                }
            };
            std::thread::sleep(wait);
        }
    });
}

/// The newest whole slot of the ring: (header bytes, flows.json, slot bytes). None when there is no ring (yet), or
/// the list and the ring are of different generations (the worker is making new ones).
///
/// Why: the API and the raw route read the same copy, checked by its sequence before and after.
pub fn newest() -> Option<(Vec<u8>, Value, Vec<u8>)> {
    let directory = out_directory();
    for _ in 0..3 {
        let bytes = std::fs::read(directory.join("spectrolith.ring")).ok()?;
        if bytes.len() < HEADER || read_unsigned_32(&bytes, HEADER_MAGIC) != MAGIC || read_unsigned_32(&bytes, HEADER_VERSION) != VERSION {
            return None;
        }
        let list: Value = serde_json::from_slice(&std::fs::read(directory.join("flows.json")).ok()?).ok()?;
        if list["gen"].as_u64() != Some(read_unsigned_64(&bytes, HEADER_GENERATION)) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let (flow_count, spectrum_count) = (read_unsigned_32(&bytes, HEADER_FLOWS) as usize, read_unsigned_32(&bytes, HEADER_SPECTRA) as usize);
        let sequence = read_unsigned_64(&bytes, HEADER_SEQUENCE);
        if bytes.len() < file_bytes(flow_count, spectrum_count) {
            return None;
        }
        let at = slot_at((sequence % SLOTS as u64) as usize, flow_count, spectrum_count);
        // the file was read whole at once; the slot is whole when its own sequence is the header's
        if read_unsigned_64(&bytes, at) != sequence {
            continue;
        }
        let slot = bytes[at..at + slot_bytes(flow_count, spectrum_count)].to_vec();
        return Some((bytes[..HEADER].to_vec(), list, slot));
    }
    None
}

/// Rounds to 0.1 (a meter reading), None for no reading. Why: the JSON (JavaScript Object Notation) stays short for 1,000 flows.
fn rounded_to_tenth(value: f32) -> Value {
    if value <= NONE || !value.is_finite() {
        Value::Null
    } else {
        json!((value as f64 * 10.0).round() / 10.0)
    }
}

/// Gives the flows of the list that have a record in the ring (its first `flow_count`). Why: after a restart of the worker
/// the list can be longer than the ring, and a record after the end of the slot cannot be read.
fn listed(list: &Value, flow_count: usize) -> Vec<Value> {
    list["flows"].as_array().into_iter().flatten().take(flow_count).cloned().collect()
}

/// GET /api/spectrolith. Why: see the file comment.
pub fn status(query: &str) -> Value {
    if !installed() {
        return json!({"installed": false, "hint": "the spectrolith is an install option: install the Tap again with --spectrolith (Windows: -Spectrolith), or WBS_SPECTROLITH=1"});
    }
    let state = lock();
    let worker = json!({"running": state.process_id.is_some(), "pid": state.process_id, "starts": state.starts, "error": state.error, "path": state.path, "last": state.last});
    drop(state);
    let Some((header, list, slot)) = newest() else {
        return json!({"installed": true, "worker": worker, "ring": null, "dir": out_directory()});
    };
    let (flow_count, spectrum_count) = (read_unsigned_32(&header, HEADER_FLOWS) as usize, read_unsigned_32(&header, HEADER_SPECTRA) as usize);
    let grains = read_unsigned_64(&header, HEADER_GRAINS);
    let milliseconds_at = |offset: usize| (read_unsigned_64(&header, offset) as f64 / 1e4).round() / 100.0;
    let name = String::from_utf8_lossy(&header[HEADER_NAME..HEADER]).trim_end_matches('\0').to_string();
    let mut answer = json!({
        "installed": true,
        "worker": worker,
        "dir": out_directory(),
        "path": {"gpu": read_unsigned_32(&header, HEADER_BACKEND) == 1, "name": name},
        "grain_ms": read_unsigned_32(&header, HEADER_GRAIN_MICROSECONDS) as f64 / 1000.0,
        "seq": read_unsigned_64(&header, HEADER_SEQUENCE),
        "grains": grains,
        "dropped": read_unsigned_64(&header, HEADER_DROPS),
        "late": read_unsigned_64(&header, HEADER_LATE),
        "work_ms": {"last": milliseconds_at(HEADER_BUSY_LAST), "mean": if grains > 0 { (read_unsigned_64(&header, HEADER_BUSY_SUM) as f64 / grains as f64 / 1e4).round() / 100.0 } else { 0.0 }, "max": milliseconds_at(HEADER_BUSY_MAXIMUM)},
        "lag_max_ms": read_unsigned_64(&header, HEADER_LAG_MAXIMUM) as f64 / 1000.0,
        "skipped_samples": read_unsigned_64(&header, HEADER_SKIPPED),
        "count": flow_count,
        "spectra": spectrum_count,
    });
    let record_of = |index: usize| read_floats(&slot, 16 + index * RECORD * 4, RECORD);
    let flows = listed(&list, flow_count);
    let one = |index: usize, flow: &Value| {
        let record = record_of(index);
        json!({"id": flow["id"], "domain": flow["domain"], "channels": flow["channels"], "m": rounded_to_tenth(record[0]), "s": rounded_to_tenth(record[1]), "i": rounded_to_tenth(record[2]), "peak": rounded_to_tenth(record[3]), "tp": rounded_to_tenth(record[7])})
    };
    if let Some(id) = wbs_plugin::reply::query_value(query, "flow") {
        let Some(index) = flows.iter().position(|flow| flow["id"].as_str() == Some(id.as_str())) else {
            answer["flow"] = Value::Null;
            return answer;
        };
        let mut flow_answer = one(index, &flows[index]);
        if let Some(spectrum_index) = flows[index]["spectrum"].as_u64().map(|value| value as usize).filter(|index| *index < spectrum_count) {
            let amplitudes = read_floats(&slot, 16 + flow_count * RECORD * 4 + spectrum_index * BINS * 4, BINS);
            flow_answer["spectrum_db"] = amplitudes.iter().map(|amplitude| if *amplitude > 1e-7 { (20.0 * (*amplitude as f64).log10() * 10.0).round() / 10.0 } else { -140.0 }).collect();
            flow_answer["bin_hz"] = json!(read_unsigned_32(&header, HEADER_RATE) as f64 / 1024.0);
        }
        answer["flow"] = flow_answer;
    } else if wbs_plugin::reply::query_value(query, "flows").as_deref() != Some("0") {
        answer["flows"] = flows.iter().enumerate().map(|(index, flow)| one(index, flow)).collect();
    }
    answer
}

/// GET /api/spectrolith/ring: the newest slot as bytes and its layout in headers. None: no ring.
pub fn raw() -> Option<(Vec<(String, String)>, Vec<u8>)> {
    let (header, list, slot) = newest()?;
    let header_pair = |key: &str, value: String| (format!("X-Spectrolith-{key}"), value);
    Some((
        vec![
            ("Content-Type".into(), "application/octet-stream".into()),
            header_pair("Flows", read_unsigned_32(&header, HEADER_FLOWS).to_string()),
            header_pair("Spectra", read_unsigned_32(&header, HEADER_SPECTRA).to_string()),
            header_pair("Bins", BINS.to_string()),
            header_pair("Record", RECORD.to_string()),
            header_pair("Seq", read_unsigned_64(&header, HEADER_SEQUENCE).to_string()),
            header_pair("Gen", list["gen"].to_string()),
        ],
        slot,
    ))
}

/// The spectrolith as one device, when installed. Why: GET /api/plugins lists it.
pub fn devices() -> Vec<wbs_plugin::Device> {
    if !installed() {
        return Vec::new();
    }
    let state = lock();
    vec![wbs_plugin::Device {
        id: "spectrolith".into(),
        label: "SPECTROLITH".into(),
        kind: "analyzer".into(),
        on: state.process_id.is_some(),
        writes: Vec::new(),
        reads: vec!["all MXL flows".into()],
        endpoints: vec!["/api/spectrolith".into()],
        extra: json!({"pid": state.process_id, "dir": out_directory()}),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder beside the test binary (same file system, so a hard link of it can be made).
    fn scratch(tag: &str) -> PathBuf {
        let executable = std::env::current_exe().unwrap();
        let directory = executable.parent().unwrap().join(format!("spectrolith-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    /// Tap #70: a hard link of the Tap named like the worker is skipped; the separate worker one folder up is chosen.
    #[cfg(unix)]
    #[test]
    fn a_flow_without_a_record_is_not_listed() {
        let list = json!({"flows": [{"id": "one"}, {"id": "two"}, {"id": "three"}]});
        assert_eq!(listed(&list, 2), [json!({"id": "one"}), json!({"id": "two"})]);
        assert!(listed(&json!({}), 2).is_empty());
    }

    #[test]
    fn the_worker_is_never_the_tap_itself() {
        let own_executable = std::env::current_exe().unwrap();
        let directory = scratch("inode");
        let sub = directory.join("links");
        std::fs::create_dir_all(&sub).unwrap();
        let tap = sub.join("tap");
        std::fs::hard_link(&own_executable, &tap).unwrap();
        std::fs::hard_link(&own_executable, sub.join(worker_name())).unwrap();
        // only the Tap's own link: nothing beside it, nothing on the (empty) PATH
        assert_eq!(pick_worker(&tap, None), None);
        let real = directory.join(worker_name());
        std::fs::write(&real, b"worker").unwrap();
        assert_eq!(pick_worker(&tap, None), Some(real.clone()));
        // and on the PATH: the link folder is skipped there too, the real one found
        let path = std::env::join_paths([&sub, &directory]).unwrap();
        assert_eq!(pick_worker(&directory.join("elsewhere/tap"), Some(&path)), Some(real));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// A file in `ward-beck.processes/` is a bucket's link, never the worker, even when it is another file.
    #[test]
    fn the_links_folder_is_skipped() {
        let directory = scratch("links");
        let links = directory.join(LINK_DIRECTORY);
        std::fs::create_dir_all(&links).unwrap();
        std::fs::write(links.join(worker_name()), b"old tap").unwrap();
        let tap = links.join("ward-beck-supervisor");
        assert_eq!(pick_worker(&tap, None), None);
        std::fs::write(directory.join(worker_name()), b"worker").unwrap();
        assert_eq!(pick_worker(&tap, None), Some(directory.join(worker_name())));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn restarts_back_off_to_five_minutes_and_reset_after_a_minute() {
        let seconds = Duration::from_secs;
        let mut pause = FIRST_PAUSE;
        let mut waits = Vec::new();
        for _ in 0..9 {
            let wait;
            (wait, pause) = next_pause(pause, seconds(1));
            waits.push(wait.as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(next_pause(pause, seconds(60)), (seconds(5), seconds(10)));
        assert_eq!(next_pause(pause, Duration::ZERO).0, seconds(300));
    }

    #[test]
    fn slots_follow_the_header_and_stay_aligned() {
        assert_eq!(slot_at(0, 1000, 16), HEADER);
        assert_eq!(slot_bytes(1000, 16) % 64, 0);
        assert!(slot_bytes(1000, 16) >= 16 + 1000 * RECORD * 4 + 16 * BINS * 4);
        assert_eq!(file_bytes(3, 0), HEADER + SLOTS * slot_bytes(3, 0));
    }

    #[test]
    fn a_missing_reading_is_null_and_a_reading_is_rounded() {
        assert_eq!(rounded_to_tenth(NONE), Value::Null);
        assert_eq!(rounded_to_tenth(-23.04), json!(-23.0));
    }
}
