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

/// Says if `exe` is in a folder of Cargo's own: `target/<profile>/deps/<name>-<hash>`, or since the build folder of
/// 2026 `target/<profile>/build/<crate>/<hash>/out/<name>-<hash>`. Why: both layouts are in use (GitHub has the new
/// one), and a program that is run or installed has neither the folder nor the hash in its name.
fn cargo_made_for_itself(exe: &std::path::Path) -> bool {
    let name = |p: Option<&std::path::Path>| p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("").to_string();
    let dir = name(exe.parent());
    if dir == "deps" {
        return true;
    }
    let hash = name(exe.ancestors().nth(2));
    let stem = exe.file_stem().and_then(|n| n.to_str()).unwrap_or("");
    dir == "out" && name(exe.ancestors().nth(4)) == "build" && hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && stem.ends_with(&format!("-{hash}"))
}

/// Gives the private folder of this process when it is a test of `cargo test` (or a bench), else None: the program is
/// in a folder where only Cargo puts programs (`cargo_made_for_itself`). The folders of tests that ended are removed.
///
/// Why: a test of any crate asks for the default places: the MXL rings, tap.json, the log and the settings beside it.
/// Beside a live Tap those are the Tap's own, and a test replaced three of its flows (Ward-Beck-Audio-Tap#64). Cargo
/// gives a library no sign that it is built for another crate's test, so the place of the program is the sign.
pub fn test_dir() -> Option<PathBuf> {
    static D: OnceLock<Option<PathBuf>> = OnceLock::new();
    D.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        if !cargo_made_for_itself(&exe) {
            return None;
        }
        let all = std::env::temp_dir().join("wbs-tests");
        let me = std::process::id().to_string();
        for e in fs::read_dir(&all).into_iter().flatten().flatten() {
            let name = e.file_name();
            let ended = if cfg!(target_os = "linux") {
                name.to_str() == Some(&me) || !std::path::Path::new("/proc").join(&name).exists()
            } else {
                e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > 86_400)
            };
            if ended {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        let dir = all.join(me);
        let _ = fs::create_dir_all(&dir);
        Some(dir)
    })
    .clone()
}

/// Gives the path of the log file: WBS_LOG_FILE, else the private folder of a test (`test_dir`), else the folder of this
/// OS for the logs of a user.
/// Why: the user and the diagnostics find the log there.
pub fn log_path() -> PathBuf {
    if let Ok(p) = std::env::var("WBS_LOG_FILE") {
        return PathBuf::from(p);
    }
    if let Some(d) = test_dir() {
        return d.join("tap.log");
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
    // A follower (follow_file) puts the lines of the file into the tail, its own lines too.
    if !FOLLOW.load(std::sync::atomic::Ordering::Acquire) {
        push_tail(&mut s, line.clone());
    } else {
        shared_file_check(&mut s);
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

/// Puts one line in the tail with the next sequence number. Why: log() and the follower fill the tail.
fn push_tail(s: &mut Sink, line: String) {
    s.seq += 1;
    let seq = s.seq;
    s.tail.push_back((seq, line));
    while s.tail.len() > TAIL {
        s.tail.pop_front();
    }
}

/// True when this process reads its tail from the log file (follow_file). Why: log() then does not add its lines twice.
static FOLLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps this process on the shared file when several processes write it: its size counts the lines of all of them,
/// and after another process rotated the file, this one opens the new file (max. one look each second).
///
/// Why: in a Tap of one process per rack (Ward-Beck-Audio-Tap docs/PROCESSES.md) every rack appends to one tap.log.
/// The file must rotate at 5 MB in all, and no rack must keep writing into tap.log.1.
fn shared_file_check(s: &mut Sink) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut l = LAST.lock().unwrap_or_else(|p| p.into_inner());
        if l.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *l = Some(Instant::now());
    }
    let on_disk = fs::metadata(&s.path).map(|m| m.len()).ok();
    let mine = s.file.as_ref().and_then(|f| f.metadata().ok()).map(|m| m.len());
    match (on_disk, mine) {
        // Another process rotated the file: the path is a new, shorter file.
        (None, _) | (Some(_), None) => s.file = OpenOptions::new().create(true).append(true).open(&s.path).ok(),
        (Some(d), Some(m)) if d < m => s.file = OpenOptions::new().create(true).append(true).open(&s.path).ok(),
        _ => {}
    }
    s.written = fs::metadata(&s.path).map(|m| m.len()).unwrap_or(s.written);
}

/// Fills the tail of this process from the log file (each 250 ms), so that /api/log and recent_problems show the lines
/// of every process that writes the file. It starts at the end of the file. A second call does nothing.
///
/// Why: in a Tap of one process per rack (Ward-Beck-Audio-Tap docs/PROCESSES.md) each rack writes the one file, and
/// the rack that serves /api/log must show the lines of all racks, in the order of the file.
pub fn follow_file() {
    if FOLLOW.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let path = sink().lock().unwrap_or_else(|p| p.into_inner()).path.clone();
    let _ = std::thread::Builder::new().name("log-follow".into()).spawn(move || {
        use std::io::{Read, Seek, SeekFrom};
        let mut at = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut part = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len < at {
                at = 0; // rotated
                part.clear();
            }
            if len == at {
                continue;
            }
            let Ok(mut f) = File::open(&path) else { continue };
            let mut buf = Vec::new();
            if f.seek(SeekFrom::Start(at)).is_err() || f.take(len - at).read_to_end(&mut buf).is_err() {
                continue;
            }
            at += buf.len() as u64;
            part.push_str(&String::from_utf8_lossy(&buf));
            let mut s = sink().lock().unwrap_or_else(|p| p.into_inner());
            while let Some(i) = part.find('\n') {
                let line: String = part.drain(..=i).collect();
                push_tail(&mut s, line.trim_end().to_string());
            }
        }
    });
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

    /// Both folders of Cargo are known, and no place of an installed or a built Tap is one (Tap #64).
    #[test]
    fn knows_the_programs_of_cargo() {
        let is = |p: &str| super::cargo_made_for_itself(std::path::Path::new(p));
        assert!(is("/w/target/debug/deps/wbs_log-0123456789abcdef"));
        assert!(is("/w/target/release/build/wbs-a566/ad99c6abf1a3226b/out/wbs_a566-ad99c6abf1a3226b"));
        assert!(is("/w/target/release/build/wbs-a566/ad99c6abf1a3226b/out/wbs_a566-ad99c6abf1a3226b.exe"));
        for p in ["/usr/local/bin/ward-beck-audio-tap", "/w/target/release/ward-beck-audio-tap", "/w/target/debug/ward-beck.processes/ward-beck-faders", "/opt/build/tap/1/out/ward-beck-audio-tap"] {
            assert!(!is(p), "{p}");
        }
    }

    #[test]
    fn timestamp_is_iso_utc() {
        let t = timestamp();
        assert_eq!(t.len(), 24, "{t}");
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }

    #[test]
    fn lines_reach_the_tail_and_repeats_are_limited() {
        // The log file is this test process's own (`test_dir`). Why: the fixed /tmp/wbs-tap-test.log was shared by
        // every run of the workspace tests at once, and a set_var while other test threads read the environment is
        // not safe (Ward-Beck-Audio-Tap#66).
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
