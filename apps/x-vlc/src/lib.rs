// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! VLC REMOTE: one request to the web interface of a VLC (VideoLAN Client) media player, and its state back.
//!
//! Why: the user asked for it (user, 2026-12-24: "a rack called VLC remote ... connect to the VLC api and allow the module
//! to control it"). VLC sends no cross-origin headers, so the page cannot read it: the Tap asks for the page. The host
//! answers only Ward-Beck pages (utils/common guard), and only the commands below reach VLC.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod plugin;
pub use plugin::plug;

/// The commands of VLC that pass, each with the kind of `value` it takes.
const COMMANDS: &[(&str, &str)] = &[
    ("pl_play", ""), ("pl_pause", ""), ("pl_forceresume", ""), ("pl_stop", ""), ("pl_next", ""), ("pl_previous", ""),
    ("pl_random", ""), ("pl_loop", ""), ("pl_repeat", ""), ("fullscreen", ""), ("volume", "number"), ("seek", "position"),
];

/// The longest wait after `pl_play` for VLC to run the file, and the time between two looks at its state.
const OPEN_WAIT: Duration = Duration::from_secs(3);
const OPEN_STEP: Duration = Duration::from_millis(100);

/// The base64 of `bytes`. Why: the password goes to VLC in a Basic authorization header.
fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0u32, |sum, (place, byte)| sum | u32::from(*byte) << (16 - 8 * place));
        for place in 0..4 {
            text.push(if place <= chunk.len() { LETTERS[(bits >> (18 - 6 * place)) as usize & 63] as char } else { '=' });
        }
    }
    text
}

/// The query of a command, or an error for a command or a value that does not pass.
fn query_of(command: &str, value: &str, identifier: &str) -> Result<String, String> {
    let (_, kind) = COMMANDS.iter().find(|(name, _)| *name == command).ok_or_else(|| format!("unknown command {command}"))?;
    let digits = |text: &str| !text.is_empty() && text.chars().all(|character| character.is_ascii_digit());
    let mut query = format!("?command={command}");
    match *kind {
        "number" if digits(value) => query.push_str(&format!("&val={value}")),
        // a position: 35% or +10 or -10 (seconds)
        "position" if digits(value.trim_start_matches(['+', '-']).trim_end_matches('%')) => {
            query.push_str(&format!("&val={}", value.replace('+', "%2B").replace('%', "%25").replace("%252B", "%2B")));
        }
        "" => {}
        _ => return Err(format!("{command} does not take the value {value:?}")),
    }
    if digits(identifier) {
        query.push_str(&format!("&id={identifier}"));
    }
    Ok(query)
}

/// GET of one page of VLC's web interface, as JSON (JavaScript Object Notation).
fn ask(address: &str, password: &str, page: &str) -> Result<Value, String> {
    let authorization = format!("Basic {}", base64(format!(":{password}").as_bytes()));
    let answer = ureq::get(&format!("http://{address}/requests/{page}"))
        .set("Authorization", &authorization)
        .timeout(Duration::from_millis(900))
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(401, _) => "WRONG PASSWORD".to_string(),
            ureq::Error::Status(code, _) => format!("VLC ANSWERS {code}"),
            ureq::Error::Transport(_) => "NO VLC THERE".to_string(),
        })?;
    let text = answer.into_string().map_err(|error| error.to_string())?;
    serde_json::from_str(&text).map_err(|_| "NOT A VLC ANSWER".to_string())
}

/// The presses that went to one VLC. A command is counted and sent while it is held.
type Presses = Arc<Mutex<u64>>;

/// Gives the presses of the VLC at `address`. An address that no request uses is forgotten.
fn presses_of(address: &str) -> Presses {
    static PRESSES: Mutex<BTreeMap<String, Presses>> = Mutex::new(BTreeMap::new());
    let mut kept = PRESSES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    kept.retain(|other, presses| other == address || Arc::strong_count(presses) > 1);
    kept.entry(address.into()).or_default().clone()
}

/// Waits after `pl_play` until VLC runs the file, and resumes a file that VLC holds paused. Gives the last state.
///
/// Why: a VLC started with --start-paused opens the file that `pl_play` names, paused, and it opens the file after it has
/// answered. A resume that comes before the file is open does nothing (XTM (Ward-Beck XTM console) #284). So the state
/// is read until the sound moves. A newer command (`press` is not the last one) ends the wait: a PAUSE that comes before
/// the sound is not undone. A file that takes longer than `OPEN_WAIT` to open stays as VLC left it.
fn run_the_file(address: &str, password: &str, mut status: Value, presses: &Presses, press: u64) -> Value {
    let deadline = Instant::now() + OPEN_WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(OPEN_STEP);
        // one missed answer is not the end: VLC can be slow while it opens a file, and the play is already accepted
        let Ok(mut now) = ask(address, password, "status.json") else { continue };
        // held while VLC is told to resume, so that no command comes between
        let last = presses.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if *last != press {
            return now;
        }
        if now["state"] == "paused" {
            if let Ok(resumed) = ask(address, password, "status.json?command=pl_forceresume") {
                now = resumed;
            }
        }
        let runs = now["state"] == "playing" && (now["position"].as_f64() > Some(0.0) || now["time"].as_u64() > Some(0));
        status = now;
        if runs {
            break;
        }
    }
    status
}

/// The files of the playlist tree of VLC, in order.
fn leaves(node: &Value, files: &mut Vec<Value>) {
    if node["type"] == "leaf" {
        files.push(json!({"id": node["id"], "name": node["name"], "current": node["current"] == "current", "duration": node["duration"]}));
    }
    for child in node["children"].as_array().into_iter().flatten() {
        leaves(child, files);
    }
}

/// Does one request of the page. A VLC that does not answer gives {"online": false, "error": …}.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let text = |name: &str| request.get(name).and_then(Value::as_str).unwrap_or("");
    let host = match text("host") {
        "" => "127.0.0.1",
        host => host,
    };
    if !host.chars().all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character)) {
        return Err("the host is a name or an address".into());
    }
    let port = request.get("port").and_then(Value::as_u64).unwrap_or(8080);
    if port == 0 || port > 65535 {
        return Err("the port is 1 to 65535".into());
    }
    let address = format!("{host}:{port}");
    let query = match text("command") {
        "" => String::new(),
        command => query_of(command, text("value"), text("id"))?,
    };
    let presses = presses_of(&address);
    let (mut answer, press) = if query.is_empty() {
        (ask(&address, text("password"), "status.json"), 0)
    } else {
        let mut last = presses.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // The volume does not end the wait of a play.
        if text("command") != "volume" {
            *last += 1;
        }
        (ask(&address, text("password"), &format!("status.json{query}")), *last)
    };
    // TAKE and a press on a playlist file send pl_play, and both mean play
    if text("command") == "pl_play" {
        answer = answer.map(|status| run_the_file(&address, text("password"), status, &presses, press));
    }
    let status = match answer {
        Ok(status) => status,
        Err(error) => return Ok(json!({"online": false, "error": error})),
    };
    let meta = &status["information"]["category"]["meta"];
    let title = meta["title"].as_str().or_else(|| meta["filename"].as_str()).unwrap_or("");
    let mut reply = json!({
        "online": true, "error": "", "state": status["state"], "title": title, "time": status["time"], "length": status["length"],
        "volume": status["volume"], "random": status["random"], "loop": status["loop"], "repeat": status["repeat"], "fullscreen": status["fullscreen"],
    });
    if request.get("playlist").and_then(Value::as_bool) == Some(true) {
        let mut files = Vec::new();
        if let Ok(tree) = ask(&address, text("password"), "playlist.json") {
            // the first branch of the tree is the playlist; the second is the media library
            leaves(tree["children"].get(0).unwrap_or(&Value::Null), &mut files);
        }
        files.truncate(500);
        reply["playlist"] = Value::Array(files);
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn password_in_base64() {
        assert_eq!(base64(b":vlc"), "OnZsYw==");
        assert_eq!(base64(b":ab"), "OmFi");
    }

    #[test]
    fn only_known_commands_and_values_pass() {
        assert!(query_of("in_play", "", "").is_err());
        assert!(query_of("volume", "1&command=in_play", "").is_err());
        assert_eq!(query_of("volume", "256", "").unwrap(), "?command=volume&val=256");
        assert_eq!(query_of("seek", "+10", "").unwrap(), "?command=seek&val=%2B10");
        assert_eq!(query_of("seek", "35%", "").unwrap(), "?command=seek&val=35%25");
        assert_eq!(query_of("pl_play", "", "7").unwrap(), "?command=pl_play&id=7");
    }

    /// A stand-in for VLC that gives `answers` in turn, then is gone. Gives its port and the requests that it got.
    /// Why: its thread is not joined, so a request that never comes fails a test and does not hang it.
    fn stand_in(answers: &'static [(u16, &'static str)]) -> (u16, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (code, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0u8; 2048];
                let count = stream.read(&mut bytes).unwrap();
                sender.send(String::from_utf8_lossy(&bytes[..count]).lines().next().unwrap_or("").to_string()).unwrap();
                write!(stream, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (port, asked)
    }

    /// Sends `pl_play` of the file 7 to a stand-in. Gives the reply and the pages that were asked, in order.
    fn take(answers: &'static [(u16, &'static str)]) -> (Value, Vec<String>) {
        let (port, asked) = stand_in(answers);
        let request = json!({"port": port, "password": "vlc", "command": "pl_play", "id": "7"});
        let reply = post(request.as_object().unwrap()).unwrap();
        (reply, asked.try_iter().map(|line| line.replace("GET /requests/status.json", "").replace(" HTTP/1.1", "")).collect())
    }

    #[test]
    fn a_play_resumes_after_vlc_has_opened_the_file_paused() {
        let (reply, asked) = take(&[
            (200, r#"{"state":"stopped"}"#),
            (200, r#"{"state":"playing","position":0,"time":0}"#),
            (200, r#"{"state":"paused","position":0,"time":0}"#),
            (200, r#"{"state":"playing","position":0,"time":0}"#),
            (200, r#"{"state":"playing","position":0.01,"time":0}"#),
        ]);
        assert_eq!(asked, ["?command=pl_play&id=7", "", "", "?command=pl_forceresume", ""]);
        assert_eq!(reply["state"].as_str(), Some("playing"));
    }

    /// A stand-in for a VLC that opens a file paused and keeps its state: PLAY and PAUSE do what VLC does.
    fn stand_in_with_a_state() -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = asked.clone();
        std::thread::spawn(move || {
            let mut state = "stopped";
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut bytes = [0u8; 2048];
                let count = stream.read(&mut bytes).unwrap();
                let line = String::from_utf8_lossy(&bytes[..count]).lines().next().unwrap_or("").to_string();
                let command = line.split("command=").nth(1).and_then(|rest| rest.split([' ', '&']).next()).unwrap_or("").to_string();
                state = match command.as_str() {
                    "pl_play" | "pl_forceresume" => "playing",
                    "pl_pause" => "paused",
                    _ => state,
                };
                log.lock().unwrap().push(command);
                // the sound never moves: the file is still being opened
                let body = format!(r#"{{"state":"{state}","position":0,"time":0}}"#);
                write!(stream, "HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (port, asked)
    }

    #[test]
    fn a_pause_before_the_sound_is_not_undone() {
        let (port, asked) = stand_in_with_a_state();
        let send = move |command: &str| post(json!({"port": port, "password": "vlc", "command": command}).as_object().unwrap()).unwrap();
        let play = std::thread::spawn(move || send("pl_play"));
        while asked.lock().unwrap().len() < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
        send("pl_pause");
        let reply = play.join().unwrap();
        assert_eq!(reply["state"], "paused");
        assert_eq!(send("")["state"], "paused");
        assert!(!asked.lock().unwrap().iter().any(|command| command == "pl_forceresume"), "{:?}", asked.lock().unwrap());
    }

    #[test]
    fn a_play_of_a_file_that_runs_is_not_resumed() {
        let (reply, asked) = take(&[(200, r#"{"state":"stopped"}"#), (200, r#"{"state":"playing","position":0.01,"time":0}"#)]);
        assert_eq!(asked, ["?command=pl_play&id=7", ""]);
        assert_eq!(reply["state"].as_str(), Some("playing"));
    }

    #[test]
    fn a_refused_play_gives_its_error() {
        let (reply, asked) = take(&[(401, ""), (200, r#"{"state":"paused"}"#)]);
        assert_eq!(asked, ["?command=pl_play&id=7"]);
        assert_eq!(reply["error"].as_str(), Some("WRONG PASSWORD"));
    }

    #[test]
    fn an_accepted_play_stays_online_when_a_later_request_fails() {
        let (reply, _) = take(&[(200, r#"{"state":"stopped"}"#)]);
        assert_eq!((reply["online"].as_bool(), reply["state"].as_str()), (Some(true), Some("stopped")));
    }

    #[test]
    fn asks_a_vlc_with_the_password() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = [0u8; 2048];
            let count = stream.read(&mut bytes).unwrap();
            let body = r#"{"state":"playing","time":3,"length":10,"volume":256,"information":{"category":{"meta":{"filename":"a.wav"}}}}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8_lossy(&bytes[..count]).into_owned()
        });
        let request = json!({"port": port, "password": "vlc", "command": "pl_pause"});
        let reply = post(request.as_object().unwrap()).unwrap();
        let asked = server.join().unwrap();
        assert!(asked.starts_with("GET /requests/status.json?command=pl_pause "), "{asked}");
        assert!(asked.contains("Basic OnZsYw=="), "{asked}");
        assert_eq!((reply["online"].as_bool(), reply["title"].as_str()), (Some(true), Some("a.wav")));
    }
}
