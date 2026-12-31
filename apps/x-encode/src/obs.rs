// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A short obs-websocket v5 session: connect, Hello, Identify (with the password when OBS (Open Broadcaster Software) asks), the requests, close.
//!
//! Why: OBS Studio is recorded and switched through its own WebSocket server (Tools ▸ WebSocket Server Settings,
//! port 4455; the protocol is public). The Ward-Beck OBS plugin (Ward-Beck-Audio-Tap/OBS, the WBS (Ward-Beck Systems) TAP source) brings
//! the console's sound into OBS but has no record control, so the RECORD DESTINATION drives OBS here. One session per
//! command or status read (each at most once a second): no thread holds OBS open.
//!
//! The opcodes: 0 Hello, 1 Identify, 2 Identified, 6 Request, 7 RequestResponse. Authentication:
//! base64(sha256(base64(sha256(password + salt)) + challenge)).

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use tungstenite::Message;

/// Gives the authentication string of obs-websocket v5 for `password`, `salt` and `challenge`.
pub fn authentication(password: &str, salt: &str, challenge: &str) -> String {
    let base64_engine = base64::engine::general_purpose::STANDARD;
    let secret = base64_engine.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    base64_engine.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

/// The longest time of one session. Why: the read timeout starts again with each message, also with a ping.
const LONGEST_SESSION: Duration = Duration::from_secs(5);

/// Runs `requests` (type, data) in one session at `url` and gives each one's responseData, in order.
/// Errors: OBS not there, a refused identify (a wrong password), or the first request that fails, in words.
pub fn session(url: &str, password: &str, requests: &[(&str, Value)]) -> Result<Vec<Value>, String> {
    session_within(url, password, requests, LONGEST_SESSION)
}

/// `session`, with its longest time. Why: a test uses a short one.
fn session_within(url: &str, password: &str, requests: &[(&str, Value)], longest: Duration) -> Result<Vec<Value>, String> {
    let deadline = Instant::now() + longest;
    let host_and_port = url.trim_start_matches("ws://").split('/').next().unwrap_or("");
    let address = host_and_port.to_socket_addrs().map_err(|error| format!("OBS {url}: {error}"))?.next().ok_or_else(|| format!("OBS {url}: no address"))?;
    let stream = TcpStream::connect_timeout(&address, Duration::from_millis(400)).map_err(|error| format!("OBS {url} not reachable: {error}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    let (mut websocket, _) = tungstenite::client(url, stream).map_err(|error| format!("OBS {url}: {error}"))?;
    let read = |websocket: &mut tungstenite::WebSocket<TcpStream>| -> Result<Value, String> {
        loop {
            if Instant::now() > deadline {
                return Err("OBS: no answer in time".into());
            }
            match websocket.read().map_err(|error| format!("OBS: {error}"))? {
                Message::Text(text) => return serde_json::from_str(text.as_str()).map_err(|error| format!("OBS: {error}")),
                Message::Close(frame) => return Err(format!("OBS closed: {}", frame.map(|frame| frame.reason.to_string()).unwrap_or_default())),
                _ => {}
            }
        }
    };
    let hello = read(&mut websocket)?;
    if hello["op"] != 0 {
        return Err("OBS: no Hello".into());
    }
    let mut identify = json!({"rpcVersion": 1, "eventSubscriptions": 0});
    if let Some(asked) = hello["d"]["authentication"].as_object() {
        if password.is_empty() {
            return Err("OBS asks for a password (WBS_OBS_PASSWORD, or POST /api/x-record {\"password\"})".into());
        }
        identify["authentication"] = json!(authentication(password, asked["salt"].as_str().unwrap_or(""), asked["challenge"].as_str().unwrap_or("")));
    }
    websocket.send(Message::text(json!({"op": 1, "d": identify}).to_string())).map_err(|error| format!("OBS: {error}"))?;
    let ok = read(&mut websocket)?;
    if ok["op"] != 2 {
        return Err("OBS refused the identify (the password?)".into());
    }
    let mut out = Vec::new();
    for (index, (kind, data)) in requests.iter().enumerate() {
        let id = format!("wbs-{index}");
        let mut data_object = json!({"requestType": kind, "requestId": id});
        if !data.is_null() {
            data_object["requestData"] = data.clone();
        }
        websocket.send(Message::text(json!({"op": 6, "d": data_object}).to_string())).map_err(|error| format!("OBS: {error}"))?;
        loop {
            let message = read(&mut websocket)?;
            if message["op"] == 7 && message["d"]["requestId"] == id.as_str() {
                let request_status = &message["d"]["requestStatus"];
                if request_status["result"] != true {
                    let _ = websocket.close(None);
                    return Err(format!("OBS {kind}: {}", request_status["comment"].as_str().map_or_else(|| format!("code {}", request_status["code"]), String::from)));
                }
                out.push(message["d"]["responseData"].clone());
                break;
            }
        }
    }
    let _ = websocket.close(None);
    Ok(out)
}

#[cfg(test)]
pub mod mock {
    //! A stand-in OBS for the tests: one obs-websocket v5 server on a free port, with a password, that answers
    //! GetRecordStatus, GetSceneList and the commands, and keeps the request types it was sent. It never records.

    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use tungstenite::Message;

    pub type Seen = Arc<Mutex<Vec<(String, Value)>>>;

    /// Starts the stand-in with `password`. Gives ws://… and the log.
    pub fn serve(password: &'static str) -> (String, Seen) {
        serve_pausing(password, true)
    }

    /// As `serve`; with `pauses` false it answers PauseRecord and records on, as OBS does with its default quality.
    pub fn serve_pausing(password: &'static str, pauses: bool) -> (String, Seen) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut recording = false;
            let mut paused = false;
            let mut scene = "LIVE".to_string();
            for stream in listener.incoming().flatten() {
                let Ok(mut websocket) = tungstenite::accept(stream) else { continue };
                let _ = websocket.send(Message::text(json!({"op": 0, "d": {"rpcVersion": 1, "authentication": {"challenge": "ch4", "salt": "s4lt"}}}).to_string()));
                let Ok(Message::Text(text)) = websocket.read() else { continue };
                let id: Value = serde_json::from_str(text.as_str()).unwrap_or(Value::Null);
                if id["d"]["authentication"] != super::authentication(password, "s4lt", "ch4").as_str() {
                    let _ = websocket.close(None);
                    continue;
                }
                let _ = websocket.send(Message::text(json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string()));
                while let Ok(Message::Text(text)) = websocket.read() {
                    let message: Value = serde_json::from_str(text.as_str()).unwrap_or(Value::Null);
                    let kind = message["d"]["requestType"].as_str().unwrap_or("").to_string();
                    log.lock().unwrap().push((kind.clone(), message["d"]["requestData"].clone()));
                    let (ok, data) = match kind.as_str() {
                        "GetRecordStatus" => (true, json!({"outputActive": recording, "outputPaused": paused, "outputTimecode": if recording { "00:01:02.300" } else { "00:00:00.000" }})),
                        "GetSceneList" => (true, json!({"currentProgramSceneName": scene, "scenes": [{"sceneName": "WIDE", "sceneIndex": 0}, {"sceneName": "LIVE", "sceneIndex": 1}, {"sceneName": "SLATE", "sceneIndex": 2}]})),
                        "StartRecord" => (!recording, { recording = true; Value::Null }),
                        "StopRecord" => (recording, { recording = false; json!({"outputPath": "/tmp/x.mkv"}) }),
                        "PauseRecord" => (recording, { paused = pauses; Value::Null }),
                        "ResumeRecord" => (recording, { paused = false; Value::Null }),
                        "GetStats" => (true, json!({"availableDiskSpace": 123456.0})),
                        "GetVideoSettings" => (true, json!({"fpsNumerator": 30000, "fpsDenominator": 1001})),
                        "GetProfileParameter" => (true, json!({"parameterValue": if message["d"]["requestData"]["parameterName"] == "Mode" { "Simple" } else { "mkv" }, "defaultParameterValue": "hybrid_mp4"})),
                        "SetCurrentProgramScene" => (true, { scene = message["d"]["requestData"]["sceneName"].as_str().unwrap_or("").into(); Value::Null }),
                        _ => (false, Value::Null),
                    };
                    let request_status = if ok { json!({"result": true, "code": 100}) } else { json!({"result": false, "code": 501, "comment": "not now"}) };
                    let _ = websocket.send(Message::text(json!({"op": 7, "d": {"requestType": kind, "requestId": message["d"]["requestId"], "requestStatus": request_status, "responseData": data}}).to_string()));
                }
            }
        });
        (url, seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that only sends pings does not hold the session longer than its time.
    #[test]
    fn pings_do_not_hold_a_session() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut websocket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            for _ in 0..100 {
                if websocket.send(Message::Ping(Vec::new().into())).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        assert!(session_within(&url, "", &[], Duration::from_millis(300)).unwrap_err().contains("in time"));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
