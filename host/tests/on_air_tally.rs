// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! "On air" with no page open (XTM (Ward-Beck XTM console) issue 401): a test Tap gets a source and a fader by POST,
//! and the tally `faders/<n>/on_air` follows on NMOS (Networked Media Open Specifications) IS-07, the event and tally
//! part, in one process and in the split mode. A quick off and on gives both events: the FADERS engine sets the tally itself,
//! and the later read of the parameter registry does not make it flick.
//!
//! The test Tap has its own port (never 8467), shared memory, log, home, configuration and data folders, WBS_DRY_RUN=1 and
//! WBS_AES67_TTL=0: the live Tap is not touched.

#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Sends one request to the test Tap and gives the JSON (JavaScript Object Notation) body of a 200 answer.
fn request(port: u16, method: &str, path: &str, body: &str) -> Option<Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-WBS-Client: on-air-test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).ok()?;
    let text = String::from_utf8_lossy(&response_bytes).into_owned();
    if text.split_whitespace().nth(1)? != "200" {
        return None;
    }
    serde_json::from_str(text.split_once("\r\n\r\n")?.1).ok()
}

/// Waits until `probe` gives Some, at most `seconds`.
fn wait<Answer>(seconds: u64, mut probe: impl FnMut() -> Option<Answer>) -> Option<Answer> {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if let Some(answer) = probe() {
            return Some(answer);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

/// The test Tap: its process group and scratch folder. The drop kills and removes them.
struct Tap {
    child: Child,
    folder: PathBuf,
    port: u16,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: kill of our own process group (the Tap was started as its leader).
        unsafe {
            libc::kill(-(self.child.id() as i32), 9);
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn start(processes: &str) -> Tap {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    assert_ne!(port, 8467);
    let folder = std::env::temp_dir().join(format!("wbs-on-air-test-{}-{port}", std::process::id()));
    for subfolder in ["shm", "log", "carts", "config", "data", "state", "audio", "home"] {
        std::fs::create_dir_all(folder.join(subfolder)).unwrap();
    }
    use std::os::unix::process::CommandExt;
    let mut tap_command = Command::new(env!("CARGO_BIN_EXE_ward-beck-audio-tap"));
    for variable_name in include_str!("test-tap-ports.txt").lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        tap_command.env(variable_name, std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap().local_addr().unwrap().port().to_string());
    }
    let child = tap_command
        .arg("--headless")
        .env("WBS_PROCESSES", processes)
        .env("WBS_PORT", port.to_string())
        .env("WBS_SHM_BASE", folder.join("shm"))
        .env("WBS_LOG_FILE", folder.join("log/tap.log"))
        .env("WBS_CARTS_DIR", folder.join("carts"))
        .env("WBS_CONFIG", folder.join("config/tap.json"))
        .env("HOME", folder.join("home"))
        .env("XDG_CONFIG_HOME", folder.join("config"))
        .env("XDG_DATA_HOME", folder.join("data"))
        .env("XDG_STATE_HOME", folder.join("state"))
        .env("WBS_DRY_RUN", "1")
        .env("WBS_PROFILE", "full")
        .env("WBS_AES67_TTL", "0")
        .env("WBS_NO_BROWSER", "1")
        .env("WBS_PANEL_PORTS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("start the Tap");
    Tap { child, folder, port }
}

/// Gives the revision of the tally store now. Why: a later `changed` asks only for what changed after it.
fn head(port: u16) -> u64 {
    request(port, "GET", "/api/is07?since=999999999&limit=1", "").and_then(|status| status["head"].as_u64()).expect("GET /api/is07")
}

/// Gives the value of the tally `path` when it changed after the revision `since`. None: no change yet.
///
/// Why not every tally: the store holds some 18,000, and a whole read takes longer than the wait on a busy computer.
fn changed(port: u16, since: u64, path: &str) -> Option<Value> {
    let mut since = since;
    loop {
        let page = request(port, "GET", &format!("/api/is07?since={since}&limit=500"), "")?;
        if let Some(found) = page["tallies"].as_array()?.iter().find(|tally| tally["path"] == json!(path)) {
            return Some(found["value"].clone());
        }
        if page["more"] != json!(true) {
            return None;
        }
        since = page["rev"].as_u64()?;
    }
}

/// Gives the time now as the Tap writes it on an event: seconds since 1970.
fn now_seconds() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}

/// Gives the last events of the Tap (the store keeps the 64 newest of all tallies), oldest first.
fn last_events(port: u16) -> Vec<Value> {
    let status = request(port, "GET", "/api/is07?since=999999999&limit=1", "").expect("GET /api/is07");
    let mut list = status["events"].as_array().unwrap().clone();
    list.reverse();
    list
}

/// Gives the values of the events of the tally `path` after the time `after`, oldest first.
fn events(port: u16, path: &str, after: f64) -> Vec<Value> {
    last_events(port).iter().filter(|event| event["path"] == json!(path) && event["at"].as_f64().is_some_and(|at| at > after)).map(|event| event["value"].clone()).collect()
}

/// Waits until the Tap that starts has set its first tallies: fewer than 10 events in 2 seconds.
///
/// Why: the store keeps only the 64 newest events. While the modules start, theirs push the events of the test out.
fn wait_until_quiet(port: u16) {
    wait(180, || {
        let since = now_seconds();
        std::thread::sleep(Duration::from_secs(2));
        let new = last_events(port).iter().filter(|event| event["at"].as_f64().is_some_and(|at| at > since)).count();
        (new < 10).then_some(())
    })
    .expect("the Tap goes quiet after its start");
}

fn the_tally_follows_the_path(processes: &str) {
    let tap = start(processes);
    let port = tap.port;
    const STRIP: &str = "faders/1/on_air";
    const CONSOLE: &str = "faders/on_air";
    wait(120, || request(port, "GET", "/api/faders", "").filter(|desk| desk["channels"].is_array())).expect("FADERS answers");
    wait(120, || request(port, "GET", "/api/is07?since=999999999&limit=1", "").filter(|status| status["head"].is_u64())).expect("the tally store answers");
    let post = |body: Value| request(port, "POST", "/api/faders", &body.to_string()).unwrap_or_else(|| panic!("POST /api/faders {body}"));
    let desk = || request(port, "GET", "/api/faders", "").expect("GET /api/faders");
    assert_eq!(desk()["on_air"], json!(false), "a console with no source is not on air");

    // A source: the channel is ON, its fader is at unity and it is on both masters, so it is on air.
    // A split Tap can answer the first POST late, while the rack still starts: ask until it takes it.
    let before = head(port);
    let source = json!({"ch": 1, "flow": "wbs-on-air-test"}).to_string();
    wait(60, || request(port, "POST", "/api/faders", &source)).expect("POST /api/faders takes the source");
    let now = desk();
    assert_eq!((&now["channels"][0]["on_air"], &now["channels"][1]["on_air"], &now["on_air"]), (&json!(true), &json!(false), &json!(true)), "the answer of the POST holds the state at once");
    wait(30, || changed(port, before, STRIP).filter(|value| *value == json!(true))).expect("the tally of channel 1 goes on");
    wait(30, || changed(port, before, CONSOLE).filter(|value| *value == json!(true))).expect("the tally of the console goes on");

    // A quick off and on: both are events, in their order.
    wait_until_quiet(port);
    let quick = now_seconds();
    post(json!({"ch": 1, "on": false}));
    post(json!({"ch": 1, "on": true}));
    wait(30, || Some(events(port, STRIP, quick)).filter(|values| *values == [json!(false), json!(true)]))
        .unwrap_or_else(|| panic!("off and on are two events: {:?}", events(port, STRIP, quick)));
    // The registry reads the same parameter later: it must not write an older value over the tally.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(events(port, STRIP, quick), [json!(false), json!(true)], "the tally moved with no change of the path");

    // The fader closes the path; at its bottom edge it does not open it again.
    let before = head(port);
    post(json!({"ch": 1, "level_db": -80}));
    wait(30, || changed(port, before, STRIP).filter(|value| *value == json!(false))).expect("the tally goes off with the fader");
    wait(30, || changed(port, before, CONSOLE).filter(|value| *value == json!(false))).expect("the tally of the console goes off");
    let closed = now_seconds();
    for level in [-79.9, -80.0, -79.9, -77.0, -76.0] {
        post(json!({"ch": 1, "level_db": level}));
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(events(port, STRIP, closed), Vec::<Value>::new(), "the tally moved while the fader was under the level that opens it");
    assert_eq!(desk()["channels"][0]["on_air"], json!(false));
    // Off both masters, the fader up again: not on air. Then SUB 1 takes it to the masters.
    post(json!({"ch": 1, "level_db": 0, "m1": false, "m2": false}));
    assert_eq!(desk()["channels"][0]["on_air"], json!(false), "a channel on no master and no SUB is not on air");
    let before = head(port);
    post(json!({"ch": 1, "subs": {"1": true}}));
    let through_group = desk();
    assert_eq!((&through_group["channels"][0]["on_air"], &through_group["groups"][0]["on_air"]), (&json!(true), &json!(true)), "SUB 1 takes the channel to the masters");
    wait(30, || changed(port, before, "faders/group/1/on_air").filter(|value| *value == json!(true))).expect("the tally of SUB 1 goes on");
}

#[test]
fn the_tally_follows_the_path_in_one_process() {
    the_tally_follows_the_path("one");
}

#[test]
fn the_tally_follows_the_path_in_the_split_mode() {
    the_tally_follows_the_path("racks");
}
