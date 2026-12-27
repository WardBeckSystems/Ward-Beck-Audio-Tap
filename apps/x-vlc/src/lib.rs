// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! VLC REMOTE: one request to the web interface of a VLC (VideoLAN Client) media player, and its state back.
//!
//! Why: the user asked for it (user, 2026-12-24: "a rack called VLC remote ... connect to the VLC api and allow the module
//! to control it"). VLC sends no cross-origin headers, so the page cannot read it: the Tap asks for the page. The host
//! answers only Ward-Beck pages (utils/common guard), and only the commands below reach VLC.

use serde_json::{json, Map, Value};
use std::time::Duration;

mod plugin;
pub use plugin::plug;

/// The commands of VLC that pass, each with the kind of `value` it takes.
const COMMANDS: &[(&str, &str)] = &[
    ("pl_play", ""), ("pl_pause", ""), ("pl_forceresume", ""), ("pl_stop", ""), ("pl_next", ""), ("pl_previous", ""),
    ("pl_random", ""), ("pl_loop", ""), ("pl_repeat", ""), ("fullscreen", ""), ("volume", "number"), ("seek", "position"),
];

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
    let mut answer = ask(&address, text("password"), &format!("status.json{query}"));
    // A VLC started with --start-paused opens the file that pl_play names, paused. TAKE and PLAY mean play, so the file
    // is resumed at once (XTM (Ward-Beck XTM console) #284). On a file that plays, pl_forceresume changes nothing.
    if text("command") == "pl_play" && answer.is_ok() {
        answer = ask(&address, text("password"), "status.json?command=pl_forceresume");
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

    #[test]
    fn a_play_is_followed_by_a_resume() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            ["paused", "playing"].map(|state| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0u8; 2048];
                let count = stream.read(&mut bytes).unwrap();
                let body = format!(r#"{{"state":"{state}"}}"#);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                String::from_utf8_lossy(&bytes[..count]).into_owned()
            })
        });
        let request = json!({"port": port, "password": "vlc", "command": "pl_play", "id": "7"});
        let reply = post(request.as_object().unwrap()).unwrap();
        let asked = server.join().unwrap();
        assert!(asked[0].starts_with("GET /requests/status.json?command=pl_play&id=7 "), "{}", asked[0]);
        assert!(asked[1].starts_with("GET /requests/status.json?command=pl_forceresume "), "{}", asked[1]);
        assert_eq!(reply["state"].as_str(), Some("playing"));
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
