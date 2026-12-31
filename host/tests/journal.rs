// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The command journal from end to end (XTM (Ward-Beck XTM console) #347): a test Tap records a take with SPROCKETS
//! and the commands of the take are in the journal beside the audio, in one process and in the split mode.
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
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-WBS-Client: journal-test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).ok()?;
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
    let folder = std::env::temp_dir().join(format!("wbs-journal-test-{}-{port}", std::process::id()));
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

fn records_a_take(processes: &str) {
    let tap = start(processes);
    let port = tap.port;
    wait(120, || request(port, "GET", "/api/sprockets", "").filter(|status| status["tracks"].is_array())).expect("SPROCKETS answers");
    wait(60, || request(port, "GET", "/api/faders", "").filter(|desk| desk["channels"].is_array())).expect("FADERS answers");
    let audio = tap.folder.join("audio");
    let post = |path: &str, body: Value| request(port, "POST", path, &body.to_string()).unwrap_or_else(|| panic!("POST {path} {body}"));
    // Before the take: not written.
    post("/api/faders", json!({"ch": 1, "level_db": -20}));
    post("/api/sprockets", json!({"folder": audio.display().to_string()}));
    post("/api/sprockets", json!({"track": {"n": 1, "flow": "wbs-journal-test", "arm": true}}));
    // Started through the parameter route, after the watch of the commands above has ended: any command starts it.
    std::thread::sleep(Duration::from_secs(1));
    // A split Tap learns a rack's parameters a little after the rack starts: ask until it knows this one.
    let capture = json!({"path": "sprockets/capture", "value": true}).to_string();
    wait(60, || request(port, "POST", "/api/params", &capture)).expect("POST /api/params starts the capture");
    let journal = wait(30, || request(port, "GET", "/api/journal", "").filter(|journal| journal["recording"] == json!(true)))
        .expect("the journal opens when the take rolls");
    let path = PathBuf::from(journal["file"].as_str().unwrap());
    assert!(path.starts_with(&audio), "beside the audio: {}", path.display());
    assert!(path.with_extension("").with_extension("wav").is_file(), "it has the name of the audio file: {}", path.display());
    post("/api/faders", json!({"ch": 1, "level_db": -6}));
    post("/api/faders", json!({"ch": 1, "solo": true}));
    post("/api/faders", json!({"ch": 1, "solo": false}));
    // Through the parameter: the POST /api/faders that it makes inside the Tap is the same change, so one line.
    post("/api/params", json!({"path": "faders/2/level", "value": -9}));
    post("/api/sprockets", json!({"capture": false}));
    wait(30, || request(port, "GET", "/api/journal", "").filter(|journal| journal["recording"] == json!(false))).unwrap_or_else(|| {
        let status = request(port, "GET", "/api/sprockets", "");
        let log = std::fs::read_to_string(tap.folder.join("log/tap.log")).unwrap_or_default();
        let lines: Vec<&str> = log.lines().collect();
        panic!("the journal closes with the take; SPROCKETS: {status:?}\nthe end of the Tap log:\n{}", lines[lines.len().saturating_sub(40)..].join("\n"))
    });
    // After the take: not written.
    post("/api/faders", json!({"ch": 1, "level_db": -30}));

    let lines: Vec<Value> = std::fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let kinds: Vec<&str> = lines.iter().map(|line| line["type"].as_str().unwrap()).collect();
    assert_eq!((kinds.first(), kinds.last()), (Some(&"header"), Some(&"end")), "{kinds:?}");
    let keyframe = lines.iter().find(|line| line["type"] == json!("keyframe")).expect("a keyframe");
    assert!(keyframe["state"]["/api/faders"]["channels"].is_array(), "the keyframe holds the desk");
    assert_eq!((&keyframe["number"], keyframe["audio"].as_array().map(Vec::len)), (&json!(1), Some(1)));
    let faders: Vec<&Value> = lines.iter().filter(|line| line["type"] == json!("event") && line["path"] == json!("/api/faders")).map(|line| &line["body"]).collect();
    assert_eq!(faders, [&json!({"ch": 1, "level_db": -6}), &json!({"ch": 1, "solo": true}), &json!({"ch": 1, "solo": false})]);
    assert_eq!(lines.iter().filter(|line| line["body"]["path"] == json!("faders/2/level")).count(), 1);
    // The rest are commands that the modules make while they start.
    let from = |line: &Value| line["from"].as_str().unwrap().to_string();
    assert!(lines.iter().filter(|line| line["type"] == json!("event")).map(from).all(|from| from == "journal-test" || from.starts_with("tap/")));
    // The command that started the capture came before the journal was open.
    assert!(lines.iter().any(|line| line["path"] == json!("/api/params") && line["body"]["path"] == json!("sprockets/capture")), "{kinds:?}");
    let after = request(port, "GET", "/api/journal?after=2", "").unwrap();
    let numbers: Vec<u64> = after["events"].as_array().unwrap().iter().map(|event| event["n"].as_u64().unwrap()).collect();
    assert!(!numbers.is_empty() && numbers.iter().all(|number| *number > 2), "{numbers:?}");
}

#[test]
fn records_a_take_in_one_process() {
    records_a_take("one");
}

#[test]
fn records_a_take_in_the_split_mode() {
    records_a_take("racks");
}
