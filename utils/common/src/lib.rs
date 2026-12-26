// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shared helpers of all Tap crates (crate wbs-common): the process settings (port, MXL (Media eXchange Layer) root, dry run), the
//! shutdown flag, the panic guard and small number helpers. The other jobs are in their own files, re-exported here.
//!
//! Why: each application and module needs the same settings and helpers. One crate gives them, so that no
//! application depends on another (DOCUMENTATION.md section 4).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::OnceLock;

mod clock;
mod command;
mod folder;
mod lock;
mod pwdump;

/// Work only while something needs the Tap: the request of a page, a LOGIC program, a transmitter on (XTM (Ward-Beck XTM console) #36).
pub mod demand;

/// Which callers can talk to the Tap: the Origin and Host checks, the CORS (Cross-Origin Resource Sharing) headers (the Tap port and the
/// RPC (Remote Procedure Call) port, Tap #53).
pub mod guard;

/// pactl and the other audio-graph commands: 2.5 seconds timeout, (code, stdout, stderr).
pub mod pactl;

/// The install profile and its gates (listen / local / full / lab), `tap.json`, `--profile`, `WBS_PROFILE`.
pub mod profile;

/// The heap of the process: malloc_trim of the freed memory that glibc keeps, `heap-trim` thread (Tap #20).
pub mod heap;

/// The request head of the module ports' small HTTP (Hypertext Transfer Protocol) servers, with its size limit, and the one percent-decoder (Tap #76).
pub mod request;

/// The response writer of those servers.
pub mod response;

/// A control port that is taken at the start is tried again each 30 seconds (`keep_bound`, Tap #74).
pub mod bind;

/// The connection limit of the servers with a thread for each connection (`ConnectionLimit`).
pub mod limit;

/// Real-time priority for the 1 millisecond audio threads, with the runaway limit (`rt::promote`, Tap #34).
pub mod rt;

/// The named thread (`spawn_named`): each thread starts with a name `<module>-<job>`, for the CM444 SPREAD.
pub mod thread;

/// The site (an XTM `dist/`) that the Tap serves: `--site`, `WBS_SITE`, `site/` beside the binary, `site-version.json`.
pub mod site;

/// Which Tap page the host has embedded ("xtm" or "built-in"): set by the host, shown by /api/status (Tap #14).
pub mod tap_page;

/// Exit holds: the exit waits for the threads that owe the wire a last word (the end of the sACN streams, Tap #120).
pub mod exit_hold;

/// Which running processes are a Tap: the rule for every place that may stop one.
pub mod tap_process;

// Which modules this Tap carries (the install choice, linux/tap-modules.tsv).
pub mod modules;

pub use clock::{current_tai_ns, now_f64, TAI_OFFSET_SEC};
pub use command::{run_cmd, run_cmd_full, which};
pub use folder::{claim_private_folder, is_private_folder, open_options_without_links, private_base};
pub use lock::{state_lock, ReentrantLock, ReentrantLockGuard};
pub use pwdump::parse_pipewire_dump;
pub use request::pct_decode;
pub use thread::spawn_named;

/// Gives the HTTP port (Python: PORT = 8467). WBS_PORT changes it, for a test Tap beside the real one.
/// Why: the host binds it, and the plugins write it in their URLs.
pub fn port() -> u16 {
    std::env::var("WBS_PORT").ok().and_then(|configured| configured.parse().ok()).unwrap_or(8467)
}

/// Gives the MXL shared-memory root (Python: SHM_BASE_DIR = "/dev/shm/mxl"). WBS_SHM_BASE changes it; a test has its own
/// (`wbs_log::test_folder`), unless it sets WBS_SHM_BASE.
///
/// Why: Linux keeps the rings in RAM under /dev/shm. macOS and Windows have no /dev/shm, so the rings are
/// memory-mapped files in the temporary folder (the page cache of the OS holds them).
///
/// The folder is made now and used only when it is private (folder.rs). A default folder that another user holds gives
/// this user's own `mxl-<user number>` beside it; a WBS_SHM_BASE that is not private is refused.
pub fn shm_base() -> String {
    let base = match std::env::var("WBS_SHM_BASE") {
        Ok(chosen) if claim_private_folder(std::path::Path::new(&chosen)) => return chosen,
        Ok(_) => std::path::PathBuf::from("/dev/null/mxl"),
        Err(_) => private_base(&match wbs_log::test_folder() {
            Some(folder) => folder.join("mxl"),
            None if cfg!(target_os = "linux") => "/dev/shm/mxl".into(),
            None => std::env::temp_dir().join("mxl"),
        }),
    };
    static REFUSED: std::sync::Once = std::sync::Once::new();
    if base.starts_with("/dev/null") {
        REFUSED.call_once(|| wbs_log::warn("mxl", "no private MXL shared memory folder: no flow can be made"));
    }
    base.display().to_string()
}

/// Gives the shutdown flag of the process (Python: SHUTDOWN_EVENT).
/// Why: each worker thread stops its loop when the flag is set.
pub fn shutdown_flag() -> Arc<AtomicBool> {
    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    FLAG.get_or_init(|| Arc::new(AtomicBool::new(false))).clone()
}

/// Tells if the Tap stops now. Why: the short form of `shutdown_flag()` for the worker loops.
pub fn is_shutting_down() -> bool {
    shutdown_flag().load(Ordering::Relaxed)
}

/// Converts a linear amplitude to decibels relative to full scale, with a floor of -120 as the Python meters.
/// Why: all meters use one scale.
pub fn to_decibels(amplitude: f64) -> f64 {
    if amplitude > 1e-6 { round_to(20.0 * amplitude.log10(), 2) } else { -120.0 }
}

/// Rounds as Python round(value, decimals). Why: the JSON (JavaScript Object Notation) values must be the same as the
/// Python Tap.
pub fn round_to(value: f64, decimals: i32) -> f64 {
    let scale = 10f64.powi(decimals);
    (value * scale).round() / scale
}

/// The new audio of one flow after the cursor of a caller (GET /api/mxl/flow/<id>/pcm).
/// `payload` is planar little-endian Float32: all frames of channel 0, then channel 1, and so on.
///
/// Why: the PCM (Pulse-Code Modulation) API (Application Programming Interface) and the services (Mxl::flow_pcm, Receivers::pcm) give audio in this form.
#[derive(Debug, Clone, Default)]
pub struct PcmChunk {
    pub payload: Vec<u8>,
    pub cursor: i64,
    pub channels: usize,
    pub sample_rate: u32,
    pub frames: usize,
}

/// Runs `body`, and gives None when it panics. Why: one failed step must not stop the thread that calls it.
pub fn guard<Output>(body: impl FnOnce() -> Output) -> Option<Output> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).ok()
}

/// Tells if WBS_DRY_RUN=1: then each side effect on the live audio graph is skipped (see pactl::run_mutating).
///
/// Why: a test Tap must not change the audio of the machine. The install profile allows announcements on the network
/// (profile::announce). A dry run also keeps them off, so that a test Tap stays quiet (the WBS_*_LIVE=1 of each
/// module announces all the same).
pub fn dry_run() -> bool {
    std::env::var("WBS_DRY_RUN").map(|configured| configured == "1").unwrap_or(false)
}
