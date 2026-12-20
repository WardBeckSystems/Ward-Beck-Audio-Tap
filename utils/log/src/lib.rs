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
    sequence: u64,
    /// The messages limited by key, and their last time (the limit of repeats).
    last: HashMap<String, Instant>,
}

/// Gives the sink. The first call opens the file. Why: all log calls write through it.
fn sink() -> &'static Mutex<Sink> {
    static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();
    SINK.get_or_init(|| {
        let path = log_path();
        if let Some(folder) = path.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        let written = file.as_ref().and_then(|open_file| open_file.metadata().ok()).map(|metadata| metadata.len()).unwrap_or(0);
        Mutex::new(Sink { file, path, written, tail: VecDeque::new(), sequence: 0, last: HashMap::new() })
    })
}

/// Says if `executable` is in a folder of Cargo's own: `target/<profile>/deps/<name>-<hash>`, or since the build folder of
/// 2026 `target/<profile>/build/<crate>/<hash>/out/<name>-<hash>`. Why: both layouts are in use (GitHub has the new
/// one), and a program that is run or installed has neither the folder nor the hash in its name.
fn cargo_made_for_itself(executable: &std::path::Path) -> bool {
    let name = |path: Option<&std::path::Path>| path.and_then(|path| path.file_name()).and_then(|file_name| file_name.to_str()).unwrap_or("").to_string();
    let folder = name(executable.parent());
    if folder == "deps" {
        return true;
    }
    let hash = name(executable.ancestors().nth(2));
    let stem = executable.file_stem().and_then(|file_stem| file_stem.to_str()).unwrap_or("");
    folder == "out" && name(executable.ancestors().nth(4)) == "build" && hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) && stem.ends_with(&format!("-{hash}"))
}

/// Gives the private folder of this process when it is a test of `cargo test` (or a bench), else None: the program is
/// in a folder where only Cargo puts programs (`cargo_made_for_itself`). The folders of tests that ended are removed.
///
/// Why: a test of any crate asks for the default places: the MXL (Media eXchange Layer) rings, tap.json, the log and the settings beside it.
/// Beside a live Tap those are the Tap's own, and a test replaced three of its flows (Ward-Beck-Audio-Tap#64). Cargo
/// gives a library no sign that it is built for another crate's test, so the place of the program is the sign.
pub fn test_folder() -> Option<PathBuf> {
    static TEST_FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    TEST_FOLDER.get_or_init(|| {
        let executable = std::env::current_exe().ok()?;
        if !cargo_made_for_itself(&executable) {
            return None;
        }
        let all = std::env::temp_dir().join("wbs-tests");
        let me = std::process::id().to_string();
        for folder_entry in fs::read_dir(&all).into_iter().flatten().flatten() {
            let name = folder_entry.file_name();
            let ended = if cfg!(target_os = "linux") {
                name.to_str() == Some(&me) || !std::path::Path::new("/proc").join(&name).exists()
            } else {
                folder_entry.metadata().and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok()).is_some_and(|age| age.as_secs() > 86_400)
            };
            if ended {
                let _ = fs::remove_dir_all(folder_entry.path());
            }
        }
        let folder = all.join(me);
        let _ = fs::create_dir_all(&folder);
        Some(folder)
    })
    .clone()
}

/// Gives the path of the log file: WBS_LOG_FILE, else the private folder of a test (`test_folder`), else the folder of this
/// OS (operating system) for the logs of a user.
/// Why: the user and the diagnostics find the log there.
pub fn log_path() -> PathBuf {
    if let Ok(configured) = std::env::var("WBS_LOG_FILE") {
        return PathBuf::from(configured);
    }
    if let Some(folder) = test_folder() {
        return folder.join("tap.log");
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

/// Gives the UTC (Coordinated Universal Time) time as 2026-11-24T03:12:45.123Z (no date crate). Why: each log line starts with it.
pub fn timestamp() -> String {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since_epoch.as_secs() as i64;
    let (days, second_of_day) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let days_since_era_base = days + 719_468;
    let era = days_since_era_base.div_euclid(146_097);
    let day_of_era = days_since_era_base.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        second_of_day / 3600,
        second_of_day % 3600 / 60,
        second_of_day % 60,
        since_epoch.subsec_millis()
    )
}

/// Writes one line: `2026-11-24T03:12:45.123Z WARN  [ptp] message`, to the console, the tail and the file.
/// Why: this is the one write of the log.
pub fn log(level: Level, area: &str, message: &str) {
    let line = format!("{} {} [{area}] {message}", timestamp(), level.tag());
    if level >= Level::Warn {
        eprintln!("{line}");
    } else {
        println!("{line}");
    }
    let mut sink_guard = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // A follower (follow_file) puts the lines of the file into the tail, its own lines too.
    if !FOLLOW.load(std::sync::atomic::Ordering::Acquire) {
        push_tail(&mut sink_guard, line.clone());
    } else {
        shared_file_check(&mut sink_guard);
    }
    if sink_guard.written > ROTATE_BYTES {
        let rotated = sink_guard.path.with_extension("log.1");
        let _ = fs::rename(&sink_guard.path, rotated);
        sink_guard.file = OpenOptions::new().create(true).append(true).open(&sink_guard.path).ok();
        sink_guard.written = 0;
    }
    if let Some(open_file) = sink_guard.file.as_mut() {
        let _ = writeln!(open_file, "{line}");
        sink_guard.written += line.len() as u64 + 1;
    }
}

/// Puts one line in the tail with the next sequence number. Why: log() and the follower fill the tail.
fn push_tail(sink: &mut Sink, line: String) {
    sink.sequence += 1;
    let sequence = sink.sequence;
    sink.tail.push_back((sequence, line));
    while sink.tail.len() > TAIL {
        sink.tail.pop_front();
    }
}

/// True when this process reads its tail from the log file (follow_file). Why: log() then does not add its lines twice.
static FOLLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps this process on the shared file when several processes write it: its size counts the lines of all of them,
/// and after another process rotated the file, this one opens the new file (at most one look each second).
///
/// Why: in a Tap of one process per rack (Ward-Beck-Audio-Tap docs/PROCESSES.md) every rack appends to one tap.log.
/// The file must rotate at 5 MB in all, and no rack must keep writing into tap.log.1.
fn shared_file_check(sink: &mut Sink) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last_look = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if last_look.is_some_and(|looked_at| looked_at.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last_look = Some(Instant::now());
    }
    let on_disk = fs::metadata(&sink.path).map(|metadata| metadata.len()).ok();
    let mine = sink.file.as_ref().and_then(|open_file| open_file.metadata().ok()).map(|metadata| metadata.len());
    match (on_disk, mine) {
        // Another process rotated the file: the path is a new, shorter file.
        (None, _) | (Some(_), None) => sink.file = OpenOptions::new().create(true).append(true).open(&sink.path).ok(),
        (Some(disk_size), Some(my_size)) if disk_size < my_size => sink.file = OpenOptions::new().create(true).append(true).open(&sink.path).ok(),
        _ => {}
    }
    sink.written = fs::metadata(&sink.path).map(|metadata| metadata.len()).unwrap_or(sink.written);
}

/// Fills the tail of this process from the log file (each 250 milliseconds), so that /api/log and recent_problems show the lines
/// of every process that writes the file. It starts at the end of the file. A second call does nothing.
///
/// Why: in a Tap of one process per rack (Ward-Beck-Audio-Tap docs/PROCESSES.md) each rack writes the one file, and
/// the rack that serves /api/log must show the lines of all racks, in the order of the file.
pub fn follow_file() {
    if FOLLOW.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let path = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).path.clone();
    let _ = std::thread::Builder::new().name("log-follow".into()).spawn(move || {
        use std::io::{Read, Seek, SeekFrom};
        let mut at = fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
        let mut part = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let file_length = fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
            if file_length < at {
                at = 0; // rotated
                part.clear();
            }
            if file_length == at {
                continue;
            }
            let Ok(mut log_file) = File::open(&path) else { continue };
            let mut read_bytes = Vec::new();
            if log_file.seek(SeekFrom::Start(at)).is_err() || log_file.take(file_length - at).read_to_end(&mut read_bytes).is_err() {
                continue;
            }
            at += read_bytes.len() as u64;
            part.push_str(&String::from_utf8_lossy(&read_bytes));
            let mut sink_guard = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            while let Some(line_end) = part.find('\n') {
                let line: String = part.drain(..=line_end).collect();
                push_tail(&mut sink_guard, line.trim_end().to_string());
            }
        }
    });
}

/// Logs at most one time in each `every` for the same key. Why: a poll that fails must not fill the file.
pub fn log_limited(level: Level, area: &str, key: &str, every: Duration, message: &str) {
    {
        let mut sink_guard = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        if sink_guard.last.get(key).is_some_and(|logged_at| now.duration_since(*logged_at) < every) {
            return;
        }
        sink_guard.last.insert(key.to_string(), now);
    }
    log(level, area, message);
}

/// Logs at the information level (the Info level). Why: the short form for each crate.
pub fn info(area: &str, message: &str) {
    log(Level::Info, area, message)
}
/// Logs at WARN. Why: the short form for each crate.
pub fn warn(area: &str, message: &str) {
    log(Level::Warn, area, message)
}
/// Logs at ERROR. Why: the short form for each crate.
pub fn error(area: &str, message: &str) {
    log(Level::Error, area, message)
}

/// Gives the lines after sequence number `since`, oldest first, at most `maximum_lines` (GET /api/log?since=N).
/// Why: the XTM (Ward-Beck XTM console) log view asks only for new lines.
pub fn tail_since(since: u64, maximum_lines: usize) -> (u64, Vec<String>) {
    let sink_guard = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let lines: Vec<String> = sink_guard.tail.iter().filter(|(sequence, _)| *sequence > since).map(|(_, line)| line.clone()).collect();
    let skip = lines.len().saturating_sub(maximum_lines);
    (sink_guard.sequence, lines.into_iter().skip(skip).collect())
}

/// Gives the last `line_count` WARN / ERROR lines. Why: the diagnostics show the recent problems.
pub fn recent_problems(line_count: usize) -> Vec<String> {
    let sink_guard = sink().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let problems: Vec<String> = sink_guard.tail.iter().filter(|(_, line)| line.contains(" WARN  [") || line.contains(" ERROR [")).map(|(_, line)| line.clone()).collect();
    problems[problems.len().saturating_sub(line_count)..].to_vec()
}

// ---------------------------------------------------------------------------
// External commands
// ---------------------------------------------------------------------------

/// Logs a command that did not start or that failed, with the data that the tester needs. A missing program gets
/// one ERROR each 10 minutes. A failure gets one WARN each minute for each program, code and first argument.
///
/// Why: wbs_common::run_cmd and pactl call it, so that a missing tool shows in the log.
pub fn command_failed(arguments: &[&str], code: i32, stderr: &str) {
    let program = arguments.first().copied().unwrap_or("?");
    let command = arguments.join(" ");
    let error_text = stderr.trim();
    if code == -1 && (error_text.contains("No such file") || error_text.contains("not found") || error_text.contains("cannot find")) {
        log_limited(
            Level::Error,
            "cmd",
            &format!("missing:{program}"),
            Duration::from_secs(600),
            &format!("'{program}' is not installed or not on PATH ({error_text}); every feature that needs it is off. First call: {command}"),
        );
        return;
    }
    log_limited(
        Level::Warn,
        "cmd",
        &format!("fail:{program}:{code}:{}", arguments.get(1).copied().unwrap_or("")),
        Duration::from_secs(60),
        &format!("`{command}` exited {code}{}", if error_text.is_empty() { String::new() } else { format!(": {}", error_text.lines().next().unwrap_or("")) }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both folders of Cargo are known, and no place of an installed or a built Tap is one (Tap #64).
    #[test]
    fn knows_the_programs_of_cargo() {
        let is = |path: &str| super::cargo_made_for_itself(std::path::Path::new(path));
        assert!(is("/w/target/debug/deps/wbs_log-0123456789abcdef"));
        assert!(is("/w/target/release/build/wbs-a566/ad99c6abf1a3226b/out/wbs_a566-ad99c6abf1a3226b"));
        assert!(is("/w/target/release/build/wbs-a566/ad99c6abf1a3226b/out/wbs_a566-ad99c6abf1a3226b.exe"));
        for path in ["/usr/local/bin/ward-beck-audio-tap", "/w/target/release/ward-beck-audio-tap", "/w/target/debug/ward-beck.processes/ward-beck-faders", "/opt/build/tap/1/out/ward-beck-audio-tap"] {
            assert!(!is(path), "{path}");
        }
    }

    #[test]
    fn timestamp_is_iso_utc() {
        let stamp = timestamp();
        assert_eq!(stamp.len(), 24, "{stamp}");
        assert!(stamp.ends_with('Z') && stamp.as_bytes()[10] == b'T');
    }

    #[test]
    fn lines_reach_the_tail_and_repeats_are_limited() {
        // The log file is this test process's own (`test_folder`). Why: the fixed /tmp/wbs-tap-test.log was shared by
        // every run of the workspace tests at once, and a set_var while other test threads read the environment is
        // not safe (Ward-Beck-Audio-Tap#66).
        let (first_sequence, _) = tail_since(u64::MAX, 0);
        warn("test", "first problem");
        log_limited(Level::Warn, "test", "k", Duration::from_secs(60), "limited once");
        log_limited(Level::Warn, "test", "k", Duration::from_secs(60), "limited twice");
        let (_, lines) = tail_since(first_sequence, 100);
        assert!(lines.iter().any(|line| line.contains("[test] first problem")));
        assert_eq!(lines.iter().filter(|line| line.contains("limited")).count(), 1);
        assert!(recent_problems(10).iter().any(|line| line.contains("first problem")));
    }
}
