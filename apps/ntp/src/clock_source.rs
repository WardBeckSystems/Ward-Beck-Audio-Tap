// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock source of the console: the evidence for source.rs, the thread that looks each 2 seconds, the file and
//! the routes' bodies (XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#447).
//!
//! Why a separate file: this file has the commands, the file and the lock; source.rs has the rules, with no I/O.
//! Nothing here changes the clock. Part 2 (the list) only writes the words that the root job of linux/clock-list
//! reads, and only when that job is installed.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/clock-source {in_use, words, first, chosen, fallen, since, reason, alarm, service, controls,
//!                         sources: [{name, words, state: "in_use"|"lost"|"ready"|"not_used", held}]}
//! POST /api/clock-source {"first": "ptp"|"reference_clock"|"network_time"} | {"return": true} (409 when not ready)
//! ```
//! Kept in `clock-source.json` beside the log: `first`, `chosen`, `held` and the fall. Not in snapshots.

use crate::source::{Change, Evidence, Judge};
use crate::COMMAND_TIMEOUT;
use serde_json::{Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_common::run_command;

/// The time between two looks. Why: a fall is two looks with a lower source.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How long the name of the time service is used before it is asked again. Why: `chronyc` is run each look only
/// where chrony is the service; a computer without chrony must not start a command that fails each 2 seconds.
const SERVICE_AGE: Duration = Duration::from_secs(60);

/// The one judge, from `clock-source.json`.
fn lock() -> MutexGuard<'static, Judge> {
    static JUDGE: OnceLock<Mutex<Judge>> = OnceLock::new();
    JUDGE
        .get_or_init(|| {
            let saved = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
            let mut judge = Judge::restored(&saved);
            // the computer started again since the file was written: the holds end, the order stays
            if written_before_start(&path()) {
                judge.held.clear();
            }
            Mutex::new(judge)
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells if the file was last written before this computer started (Linux: /proc/uptime). False when not known.
fn written_before_start(file: &std::path::Path) -> bool {
    let running = std::fs::read_to_string("/proc/uptime").ok().and_then(|text| text.split_whitespace().next().and_then(|seconds| seconds.parse::<f64>().ok()));
    let age = std::fs::metadata(file).and_then(|found| found.modified()).ok().and_then(|written| written.elapsed().ok());
    matches!((running, age), (Some(running), Some(age)) if age.as_secs_f64() > running)
}

/// `clock-source.json` beside the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("clock-source.json")
}

/// The words for the root job, beside the log. Why: the job accepts fixed words only, not JSON (JavaScript Object Notation).
fn words_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("clock-list.words")
}

/// The file that the root job of the list makes at each run. Why: its presence says that the Tap controls the order.
fn job_ready_path() -> std::path::PathBuf {
    std::env::var_os("WBS_CLOCK_LIST_READY").map_or_else(|| "/run/wbs-clock-list/ready".into(), std::path::PathBuf::from)
}

/// Keeps the judgement and, with the job, the words for it.
fn save(judge: &Judge) {
    if std::fs::write(path(), judge.saved().to_string()).is_err() {
        wbs_log::warn("ntp", "clock-source.json could not be written");
    }
    if judge.evidence.controls {
        let words = judge.words_for_job();
        if std::fs::read_to_string(words_path()).ok().as_deref() != Some(words.as_str()) && std::fs::write(words_path(), words).is_err() {
            wbs_log::warn("ntp", "clock-list.words could not be written");
        }
    }
}

/// Tells if a process with this name runs (Linux: /proc/<number>/comm). Why: without chrony, `phc2sys` or `ptp4l`
/// steers the clock from PTP (Precision Time Protocol).
fn process_runs(names: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else { return false };
    entries.flatten().any(|entry| {
        entry.file_name().to_str().is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
            && std::fs::read_to_string(entry.path().join("comm")).is_ok_and(|command| names.contains(&command.trim()))
    })
}

/// Tells if a program is in a folder of PATH. Why: a command that is not installed is not started each minute, and
/// leaves no line in the log.
fn program_installed(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|folders| std::env::split_paths(&folders).any(|folder| folder.join(name).is_file()))
}

/// The name of the time service, asked each `SERVICE_AGE`: "chrony", "systemd-timesyncd" or "unknown".
fn service() -> String {
    static LAST: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((asked, name)) = last.as_ref() {
        if asked.elapsed() < SERVICE_AGE {
            return name.clone();
        }
    }
    // chrony when `chronyc` is installed and answers; else timesyncd when it tells its state; else nothing can be read
    let chrony = program_installed("chronyc") && run_command(&["chronyc", "-c", "tracking"], COMMAND_TIMEOUT).is_some_and(|text| text.contains(','));
    let name = if chrony {
        "chrony"
    } else if program_installed("timedatectl") && run_command(&["timedatectl", "show-timesync", "--all"], COMMAND_TIMEOUT).is_some_and(|text| text.contains('=')) {
        "systemd-timesyncd"
    } else {
        "unknown"
    };
    *last = Some((Instant::now(), name.to_string()));
    name.to_string()
}

/// Reads the evidence now: the time service, the PTP listener, the probes and the root job.
pub fn evidence() -> Evidence {
    let service = service();
    let mut found = Evidence { service: service.clone(), controls: service == "chrony" && job_ready_path().exists(), ..Evidence::default() };
    let mut server = String::new();
    if service == "chrony" {
        found.chrony = crate::parse_chrony_sources(&run_command(&["chronyc", "-c", "sources"], COMMAND_TIMEOUT).unwrap_or_default());
        server = found.chrony.iter().find(|source| source.state == '*' && source.mode == '^').map(|source| source.name.clone()).unwrap_or_default();
    } else if service == "systemd-timesyncd" {
        let show = crate::parse_key_values(&run_command(&["timedatectl", "show"], COMMAND_TIMEOUT).unwrap_or_default());
        found.synchronized = show.get("NTPSynchronized").and_then(Value::as_str) == Some("yes");
        let sync = crate::parse_key_values(&run_command(&["timedatectl", "show-timesync", "--all"], COMMAND_TIMEOUT).unwrap_or_default());
        server = sync.get("ServerName").and_then(Value::as_str).unwrap_or("").to_string();
        found.ptp_process = process_runs(&["phc2sys", "ptp4l"]);
    }
    found.probes_failed = crate::standby::failed_in_a_row(&server);
    let clock = wbs_plugin::services::aoip().clock_status();
    found.ptp_state = clock["state"].as_str().unwrap_or("not_used").to_string();
    found.grandmaster = clock["grandmaster"].as_str().unwrap_or("").to_string();
    found
}

/// Takes one look, writes the fall and its end in the log one time each, and keeps the file when something changed.
pub fn look(evidence: &Evidence, now: f64) {
    let mut judge = lock();
    match judge.look(evidence, now) {
        Change::Nothing => return,
        Change::Kept => {}
        Change::Fell => wbs_log::warn("ntp", &format!("{}: {}", judge.alarm(), judge.reason)),
        Change::Returned => wbs_log::information("ntp", &format!("CLOCK: back on {}", judge.using.map_or("-", |source| source.words()))),
    }
    save(&judge);
}

/// The thread: one look each 2 seconds, with no page open. It does not return.
pub fn looks_loop() {
    loop {
        look(&evidence(), wbs_common::now_seconds());
        std::thread::sleep(LOOK_EVERY);
    }
}

/// GET /api/clock-source.
pub fn status() -> Value {
    lock().json()
}

/// POST /api/clock-source. Gives the new GET, or (true, why) when RETURN is refused because the source is not ready.
pub fn post(body: &Map<String, Value>) -> Result<Value, (bool, String)> {
    let mut judge = lock();
    if let Some(first) = body.get("first") {
        judge.choose(first.as_str().unwrap_or("")).map_err(|why| (false, why))?;
    } else if body.get("return") == Some(&Value::Bool(true)) {
        judge.give_back().map_err(|why| (true, why))?;
    } else {
        return Err((false, "give first or return".into()));
    }
    save(&judge);
    Ok(judge.json())
}
