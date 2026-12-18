// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The spectrolith: the BS.1770 meters (momentary, short-term, integrated, peak) of every MXL flow and the spectra of
//! the first flows, every 20 ms grain, from one batch on the GPU. A Tap plugin and an install option.
//!
//! Why: GPU audit R.1 (Tap #36; docs/GPU.md §5.6). The analysis of many flows is the one job where the GPU wins and a
//! late result is not heard: "read N rings per 20 ms grain, one upload, write spectra + meter values back as a data
//! ring". The deadline rule (docs/GPU.md §6) allows the GPU here and nowhere in a 1 ms path.
//!
//! How:
//! - The work runs in a child process, `ward-beck-spectrolith` (apps/spectrolith/worker), not in the Tap: it links
//!   wgpu, and no graphics library may be in the Tap's build (host/tests/modular.rs). With no GPU (or no driver) the
//!   worker runs the CPU path of the same kernels.
//! - The worker writes `spectrolith.ring` + `flows.json` (format.rs) into `wbs-spectrolith` beside the shm folder
//!   (`/dev/shm/wbs-spectrolith`). This plugin starts the worker, starts it again when it stops, and serves the ring.
//! - The Tap runs it only when the user chose it: `"spectrolith": true` in tap.json; WBS_SPECTROLITH=1 / 0 overrides
//!   it. Not installed: nothing starts, and /api/spectrolith says so.
//!
//! API:
//! - GET /api/spectrolith: {installed, worker, path, grain, every flow's M / S / I / peak}; `?flows=0` without the
//!   flows; `?flow=<id>` that one flow, with its spectrum in dB when it has one.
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
        _ => wbs_common::profile::config().rest.get("spectrolith").and_then(|v| v.as_bool()).unwrap_or(false),
    }
}

/// The folder of the data ring: WBS_SPECTROLITH_OUT, else `wbs-spectrolith` beside the shm folder.
/// Why: a dry-run Tap with its own WBS_SHM_BASE gets its own ring too.
pub fn out_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("WBS_SPECTROLITH_OUT").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let shm = PathBuf::from(wbs_common::shm_base());
    shm.parent().map(|p| p.to_path_buf()).unwrap_or_else(std::env::temp_dir).join("wbs-spectrolith")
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
const LINK_DIR: &str = "ward-beck.processes";

/// Finds the worker: WBS_SPECTROLITH_BIN, else beside the Tap's binary (or one folder up, for the process names of a
/// split Tap), else on the PATH. Why: the installers put it beside the Tap.
pub fn worker_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("WBS_SPECTROLITH_BIN").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    pick_worker(&std::env::current_exe().ok()?, std::env::var_os("PATH").as_deref())
}

/// Gives the first real worker for the Tap binary `exe`: beside it, one folder up, then on `path`. Skips a candidate
/// that is the Tap itself: in a `ward-beck.processes` folder, or the same file (device + inode) as `exe`.
///
/// Why: Tap #70. In a split Tap the bucket runs from `ward-beck.processes/ward-beck-spectrolith`, a hard link of the
/// Tap; found first, it started a second Tap every 5 s (which could not bind and stopped) and the GPU worker never ran.
fn pick_worker(exe: &Path, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let me = std::fs::metadata(exe).ok();
    let here = exe.ancestors().skip(1).take(2).map(|d| d.join(worker_name()));
    let on_path = path.into_iter().flat_map(std::env::split_paths).map(|d| d.join(worker_name()));
    here.chain(on_path).find(|p| p.is_file() && !is_the_tap(p, me.as_ref()))
}

/// True when `p` is the Tap and not a worker: it sits in the links folder, or is the same file as `me` (the Tap).
fn is_the_tap(p: &Path, me: Option<&std::fs::Metadata>) -> bool {
    if p.parent().and_then(Path::file_name).is_some_and(|n| n == LINK_DIR) {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Some(me), Ok(m)) = (me, std::fs::metadata(p)) {
            return m.dev() == me.dev() && m.ino() == me.ino();
        }
    }
    #[cfg(not(unix))]
    let _ = me;
    false
}

/// Gives (the pause before the worker is started again, the pause after that) for a worker that ran `ran`: 5 s, doubled
/// after each short run (under 60 s) up to 5 min, back to 5 s after a run of 60 s or more.
/// Why: a worker that cannot start must not fill the log (Tap #70: 720 starts an hour).
fn next_pause(pause: Duration, ran: Duration) -> (Duration, Duration) {
    let wait = if ran >= Duration::from_secs(60) { FIRST_PAUSE } else { pause };
    (wait, (wait * 2).min(Duration::from_secs(300)))
}

const FIRST_PAUSE: Duration = Duration::from_secs(5);

/// The worker as this plugin sees it. Why: the API shows it.
#[derive(Default)]
struct Worker {
    pid: Option<u32>,
    starts: u64,
    error: Option<String>,
    path: Option<PathBuf>,
    last: Vec<String>,
}

fn worker() -> &'static Mutex<Worker> {
    static W: OnceLock<Mutex<Worker>> = OnceLock::new();
    W.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Worker> {
    worker().lock().unwrap_or_else(|e| e.into_inner())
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
            let mut cmd = Command::new(&path);
            cmd.arg("--out").arg(out_dir()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
            #[cfg(target_os = "linux")]
            unsafe {
                use std::os::unix::process::CommandExt;
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
            let began = std::time::Instant::now();
            let wait = match cmd.spawn() {
                Ok(mut child) => {
                    {
                        let mut w = lock();
                        w.pid = Some(child.id());
                        w.starts += 1;
                        w.error = None;
                        w.path = Some(path.clone());
                    }
                    wbs_log::info("spectrolith", &format!("worker {} started (pid {})", path.display(), child.id()));
                    if let Some(err) = child.stderr.take() {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                            wbs_log::info("spectrolith", &line);
                            let mut w = lock();
                            w.last.push(line);
                            let n = w.last.len();
                            if n > 8 {
                                w.last.drain(..n - 8);
                            }
                        }
                    }
                    let st = child.wait();
                    let wait;
                    (wait, pause) = next_pause(pause, began.elapsed());
                    let mut w = lock();
                    w.pid = None;
                    w.error = Some(format!("worker stopped: {st:?}"));
                    wbs_log::warn(
                        "spectrolith",
                        &format!("worker stopped ({st:?}); starting it again in {} s", wait.as_secs()),
                    );
                    wait
                }
                Err(e) => {
                    let wait;
                    (wait, pause) = next_pause(pause, Duration::ZERO);
                    lock().error = Some(format!("{}: {e}", path.display()));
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
/// Why: the API and the raw route read the same copy, checked by its seq before and after.
pub fn newest() -> Option<(Vec<u8>, Value, Vec<u8>)> {
    let dir = out_dir();
    for _ in 0..3 {
        let bytes = std::fs::read(dir.join("spectrolith.ring")).ok()?;
        if bytes.len() < HEADER || u32_at(&bytes, H_MAGIC) != MAGIC || u32_at(&bytes, H_VERSION) != VERSION {
            return None;
        }
        let list: Value = serde_json::from_slice(&std::fs::read(dir.join("flows.json")).ok()?).ok()?;
        if list["gen"].as_u64() != Some(u64_at(&bytes, H_GEN)) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let (n, s) = (u32_at(&bytes, H_FLOWS) as usize, u32_at(&bytes, H_SPECTRA) as usize);
        let seq = u64_at(&bytes, H_SEQ);
        if bytes.len() < file_bytes(n, s) {
            return None;
        }
        let at = slot_at((seq % SLOTS as u64) as usize, n, s);
        // the file was read whole at once; the slot is whole when its own seq is the header's
        if u64_at(&bytes, at) != seq {
            continue;
        }
        let slot = bytes[at..at + slot_bytes(n, s)].to_vec();
        return Some((bytes[..HEADER].to_vec(), list, slot));
    }
    None
}

/// Rounds to 0.1 (a meter reading), None for no reading. Why: the JSON stays short for 1,000 flows.
fn r1(v: f32) -> Value {
    if v <= NONE || !v.is_finite() {
        Value::Null
    } else {
        json!((v as f64 * 10.0).round() / 10.0)
    }
}

/// GET /api/spectrolith. Why: see the file comment.
pub fn status(query: &str) -> Value {
    if !installed() {
        return json!({"installed": false, "hint": "the spectrolith is an install option: install the Tap again with --spectrolith (Windows: -Spectrolith), or WBS_SPECTROLITH=1"});
    }
    let w = lock();
    let worker = json!({"running": w.pid.is_some(), "pid": w.pid, "starts": w.starts, "error": w.error, "path": w.path, "last": w.last});
    drop(w);
    let Some((h, list, slot)) = newest() else {
        return json!({"installed": true, "worker": worker, "ring": null, "dir": out_dir()});
    };
    let (n, s) = (u32_at(&h, H_FLOWS) as usize, u32_at(&h, H_SPECTRA) as usize);
    let grains = u64_at(&h, H_GRAINS);
    let ms = |o: usize| (u64_at(&h, o) as f64 / 1e4).round() / 100.0;
    let name = String::from_utf8_lossy(&h[H_NAME..HEADER]).trim_end_matches('\0').to_string();
    let mut v = json!({
        "installed": true,
        "worker": worker,
        "dir": out_dir(),
        "path": {"gpu": u32_at(&h, H_BACKEND) == 1, "name": name},
        "grain_ms": u32_at(&h, H_GRAIN_US) as f64 / 1000.0,
        "seq": u64_at(&h, H_SEQ),
        "grains": grains,
        "dropped": u64_at(&h, H_DROPS),
        "late": u64_at(&h, H_LATE),
        "work_ms": {"last": ms(H_BUSY_LAST), "mean": if grains > 0 { (u64_at(&h, H_BUSY_SUM) as f64 / grains as f64 / 1e4).round() / 100.0 } else { 0.0 }, "max": ms(H_BUSY_MAX)},
        "lag_max_ms": u64_at(&h, H_LAG_MAX) as f64 / 1000.0,
        "skipped_samples": u64_at(&h, H_SKIPPED),
        "count": n,
        "spectra": s,
    });
    let rec = |i: usize| f32s_at(&slot, 16 + i * RECORD * 4, RECORD);
    let flows = list["flows"].as_array().cloned().unwrap_or_default();
    let one = |i: usize, f: &Value| {
        let r = rec(i);
        json!({"id": f["id"], "domain": f["domain"], "channels": f["channels"], "m": r1(r[0]), "s": r1(r[1]), "i": r1(r[2]), "peak": r1(r[3]), "tp": r1(r[7])})
    };
    if let Some(id) = wbs_plugin::reply::qs_first(query, "flow") {
        let Some(i) = flows.iter().position(|f| f["id"].as_str() == Some(id.as_str())) else {
            v["flow"] = Value::Null;
            return v;
        };
        let mut f = one(i, &flows[i]);
        if let Some(j) = flows[i]["spectrum"].as_u64().map(|j| j as usize).filter(|j| *j < s) {
            let amp = f32s_at(&slot, 16 + n * RECORD * 4 + j * BINS * 4, BINS);
            f["spectrum_db"] = amp.iter().map(|a| if *a > 1e-7 { (20.0 * (*a as f64).log10() * 10.0).round() / 10.0 } else { -140.0 }).collect();
            f["bin_hz"] = json!(u32_at(&h, H_RATE) as f64 / 1024.0);
        }
        v["flow"] = f;
    } else if wbs_plugin::reply::qs_first(query, "flows").as_deref() != Some("0") {
        v["flows"] = flows.iter().take(n).enumerate().map(|(i, f)| one(i, f)).collect();
    }
    v
}

/// GET /api/spectrolith/ring: the newest slot as bytes and its layout in headers. None: no ring.
pub fn raw() -> Option<(Vec<(String, String)>, Vec<u8>)> {
    let (h, list, slot) = newest()?;
    let hdr = |k: &str, v: String| (format!("X-Spectrolith-{k}"), v);
    Some((
        vec![
            ("Content-Type".into(), "application/octet-stream".into()),
            hdr("Flows", u32_at(&h, H_FLOWS).to_string()),
            hdr("Spectra", u32_at(&h, H_SPECTRA).to_string()),
            hdr("Bins", BINS.to_string()),
            hdr("Record", RECORD.to_string()),
            hdr("Seq", u64_at(&h, H_SEQ).to_string()),
            hdr("Gen", list["gen"].to_string()),
        ],
        slot,
    ))
}

/// The spectrolith as one device, when installed. Why: GET /api/plugins lists it.
pub fn devices() -> Vec<wbs_plugin::Device> {
    if !installed() {
        return Vec::new();
    }
    let w = lock();
    vec![wbs_plugin::Device {
        id: "spectrolith".into(),
        label: "SPECTROLITH".into(),
        kind: "analyzer".into(),
        on: w.pid.is_some(),
        writes: Vec::new(),
        reads: vec!["all MXL flows".into()],
        endpoints: vec!["/api/spectrolith".into()],
        extra: json!({"pid": w.pid, "dir": out_dir()}),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder beside the test binary (same file system, so a hard link of it can be made).
    fn scratch(tag: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let d = exe.parent().unwrap().join(format!("spectrolith-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Tap #70: a hard link of the Tap named like the worker is skipped; the separate worker one folder up is chosen.
    #[cfg(unix)]
    #[test]
    fn the_worker_is_never_the_tap_itself() {
        let me = std::env::current_exe().unwrap();
        let d = scratch("inode");
        let sub = d.join("links");
        std::fs::create_dir_all(&sub).unwrap();
        let tap = sub.join("tap");
        std::fs::hard_link(&me, &tap).unwrap();
        std::fs::hard_link(&me, sub.join(worker_name())).unwrap();
        // only the Tap's own link: nothing beside it, nothing on the (empty) PATH
        assert_eq!(pick_worker(&tap, None), None);
        let real = d.join(worker_name());
        std::fs::write(&real, b"worker").unwrap();
        assert_eq!(pick_worker(&tap, None), Some(real.clone()));
        // and on the PATH: the link folder is skipped there too, the real one found
        let path = std::env::join_paths([&sub, &d]).unwrap();
        assert_eq!(pick_worker(&d.join("elsewhere/tap"), Some(&path)), Some(real));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A file in `ward-beck.processes/` is a bucket's link, never the worker, even when it is another file.
    #[test]
    fn the_links_folder_is_skipped() {
        let d = scratch("links");
        let links = d.join(LINK_DIR);
        std::fs::create_dir_all(&links).unwrap();
        std::fs::write(links.join(worker_name()), b"old tap").unwrap();
        let tap = links.join("ward-beck-supervisor");
        assert_eq!(pick_worker(&tap, None), None);
        std::fs::write(d.join(worker_name()), b"worker").unwrap();
        assert_eq!(pick_worker(&tap, None), Some(d.join(worker_name())));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn restarts_back_off_to_five_minutes_and_reset_after_a_minute() {
        let s = Duration::from_secs;
        let mut pause = FIRST_PAUSE;
        let mut waits = Vec::new();
        for _ in 0..9 {
            let wait;
            (wait, pause) = next_pause(pause, s(1));
            waits.push(wait.as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(next_pause(pause, s(60)), (s(5), s(10)));
        assert_eq!(next_pause(pause, Duration::ZERO).0, s(300));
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
        assert_eq!(r1(NONE), Value::Null);
        assert_eq!(r1(-23.04), json!(-23.0));
    }
}
