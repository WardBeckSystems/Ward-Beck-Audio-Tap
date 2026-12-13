// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The log of the Tap (crate wbs-log): one line for each event, to the console, to a rotating file and to an
//! in-memory tail that /api/log serves.
//!
//! Why: a person who was not there reads the log, on an OS that nobody here can test. The log has each client that
//! connects, each command that fails (with its exit code and stderr), each device or socket that opens or does not
//! open. The client count is in clients.rs.
//!
//! Files: Linux ~/.local/state/ward-beck-audio-tap/tap.log, macOS ~/Library/Logs/Ward-Beck Audio Tap/tap.log,
//! Windows %LOCALAPPDATA%\Ward-Beck\Audio Tap\logs\tap.log. The file rotates to tap.log.1 at 5 MB.

mod clients;
pub use clients::{client_request, client_summary_loop, clients_json};

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The number of lines in the in-memory tail. Why: /api/log serves the recent lines without a file read.
const TAIL: usize = 3000;
/// The file size at which the log rotates. Why: the log must not fill the disk.
const ROTATE_BYTES: u64 = 5 * 1024 * 1024;

/// The level of a log line. Why: WARN and ERROR go to stderr and into recent_problems.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// Gives the tag of the level, five characters wide. Why: the columns of the log line up.
    fn tag(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

/// The log file, its size, the tail and the times of the limited messages. Why: one lock holds them.
struct Sink {
    file: Option<File>,
    path: PathBuf,
    written: u64,
    tail: VecDeque<(u64, String)>,
    seq: u64,
    /// The messages limited by key, and their last time (the limit of repeats).
    last: HashMap<String, Instant>,
}

/// Gives the sink. The first call opens the file. Why: all log calls write through it.
fn sink() -> &'static Mutex<Sink> {
    static S: OnceLock<Mutex<Sink>> = OnceLock::new();
    S.get_or_init(|| {
        let path = log_path();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        let written = file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len()).unwrap_or(0);
        Mutex::new(Sink { file, path, written, tail: VecDeque::new(), seq: 0, last: HashMap::new() })
    })
}

/// Gives the path of the log file: WBS_LOG_FILE, else the folder of this OS for the logs of a user.
/// Why: the user and the diagnostics find the log there.
pub fn log_path() -> PathBuf {
    if let Ok(p) = std::env::var("WBS_LOG_FILE") {
        return PathBuf::from(p);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    if cfg!(windows) {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        base.join("Ward-Beck").join("Audio Tap").join("logs").join("tap.log")
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Logs").join("Ward-Beck Audio Tap").join("tap.log")
    } else {
        let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local").join("state"));
        state.join("ward-beck-audio-tap").join("tap.log")
    }
}

/// Gives the UTC time as 2026-11-24T03:12:45.123Z (no date crate). Why: each log line starts with it.
pub fn timestamp() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, sod) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        sod / 3600,
        sod % 3600 / 60,
        sod % 60,
        d.subsec_millis()
    )
}

/// Writes one line: `2026-11-24T03:12:45.123Z WARN  [ptp] message`, to the console, the tail and the file.
/// Why: this is the one write of the log.
pub fn log(level: Level, area: &str, msg: &str) {
    let line = format!("{} {} [{area}] {msg}", timestamp(), level.tag());
    if level >= Level::Warn {
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
    let mut s = sink().lock().unwrap_or_else(|p| p.into_inner());
    s.seq += 1;
    let seq = s.seq;
    s.tail.push_back((seq, line.clone()));
    while s.tail.len() > TAIL {
        s.tail.pop_front();
    }
    if s.written > ROTATE_BYTES {
        let rotated = s.path.with_extension("log.1");
        let _ = fs::rename(&s.path, rotated);
        s.file = OpenOptions::new().create(true).append(true).open(&s.path).ok();
        s.written = 0;
    }
    if let Some(f) = s.file.as_mut() {
        let _ = writeln!(f, "{line}");
        s.written += line.len() as u64 + 1;
    }
}

/// Logs max. one time in each `every` for the same key. Why: a poll that fails must not fill the file.
pub fn log_limited(level: Level, area: &str, key: &str, every: Duration, msg: &str) {
    {
        let mut s = sink().lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        if s.last.get(key).is_some_and(|t| now.duration_since(*t) < every) {
            return;
        }
        s.last.insert(key.to_string(), now);
    }
    log(level, area, msg);
}

/// Logs at INFO. Why: the short form for each crate.
pub fn info(area: &str, msg: &str) {
    log(Level::Info, area, msg)
}
/// Logs at WARN. Why: the short form for each crate.
pub fn warn(area: &str, msg: &str) {
    log(Level::Warn, area, msg)
}
/// Logs at ERROR. Why: the short form for each crate.
pub fn error(area: &str, msg: &str) {
    log(Level::Error, area, msg)
}

/// Gives the lines after sequence number `since`, oldest first, max. `max` (GET /api/log?since=N).
/// Why: the XTM log view asks only for new lines.
pub fn tail_since(since: u64, max: usize) -> (u64, Vec<String>) {
    let s = sink().lock().unwrap_or_else(|p| p.into_inner());
    let lines: Vec<String> = s.tail.iter().filter(|(n, _)| *n > since).map(|(_, l)| l.clone()).collect();
    let skip = lines.len().saturating_sub(max);
    (s.seq, lines.into_iter().skip(skip).collect())
}

/// Gives the last `n` WARN / ERROR lines. Why: the diagnostics show the recent problems.
pub fn recent_problems(n: usize) -> Vec<String> {
    let s = sink().lock().unwrap_or_else(|p| p.into_inner());
    let v: Vec<String> = s.tail.iter().filter(|(_, l)| l.contains(" WARN  [") || l.contains(" ERROR [")).map(|(_, l)| l.clone()).collect();
    v[v.len().saturating_sub(n)..].to_vec()
}

// ---------------------------------------------------------------------------
// External commands
// ---------------------------------------------------------------------------

/// Logs a command that did not start or that failed, with the data that the tester needs. A missing program gets
/// one ERROR each 10 min. A failure gets one WARN each minute for each program, code and first argument.
///
/// Why: wbs_common::run_cmd and pactl call it, so that a missing tool shows in the log.
pub fn command_failed(args: &[&str], code: i32, stderr: &str) {
    let prog = args.first().copied().unwrap_or("?");
    let cmd = args.join(" ");
    let err = stderr.trim();
    if code == -1 && (err.contains("No such file") || err.contains("not found") || err.contains("cannot find")) {
        log_limited(
            Level::Error,
            "cmd",
            &format!("missing:{prog}"),
            Duration::from_secs(600),
            &format!("'{prog}' is not installed or not on PATH ({err}); every feature that needs it is off. First call: {cmd}"),
        );
        return;
    }
    log_limited(
        Level::Warn,
        "cmd",
        &format!("fail:{prog}:{code}:{}", args.get(1).copied().unwrap_or("")),
        Duration::from_secs(60),
        &format!("`{cmd}` exited {code}{}", if err.is_empty() { String::new() } else { format!(": {}", err.lines().next().unwrap_or("")) }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamp_is_iso_utc() {
        let t = timestamp();
        assert_eq!(t.len(), 24, "{t}");
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }

    #[test]
    fn lines_reach_the_tail_and_repeats_are_limited() {
        std::env::set_var("WBS_LOG_FILE", std::env::temp_dir().join("wbs-tap-test.log"));
        let (seq0, _) = tail_since(u64::MAX, 0);
        warn("test", "first problem");
        log_limited(Level::Warn, "test", "k", Duration::from_secs(60), "limited once");
        log_limited(Level::Warn, "test", "k", Duration::from_secs(60), "limited twice");
        let (_, lines) = tail_since(seq0, 100);
        assert!(lines.iter().any(|l| l.contains("[test] first problem")));
        assert_eq!(lines.iter().filter(|l| l.contains("limited")).count(), 1);
        assert!(recent_problems(10).iter().any(|l| l.contains("first problem")));
    }
}
