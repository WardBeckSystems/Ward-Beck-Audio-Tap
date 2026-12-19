// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A short obs-websocket v5 session: connect, Hello, Identify (with the password when OBS asks), the requests, close.
//!
//! Why: OBS Studio is recorded and switched through its own WebSocket server (Tools ▸ WebSocket Server Settings,
//! port 4455; the protocol is public). The Ward-Beck OBS plugin (Ward-Beck-Audio-Tap/OBS, the WBS TAP source) brings
//! the console's sound into OBS but has no record control, so the RECORD DESTINATION drives OBS here. One session per
//! command or status read (each at most once a second): no thread holds OBS open.
//!
//! The opcodes: 0 Hello, 1 Identify, 2 Identified, 6 Request, 7 RequestResponse. Authentication:
//! base64(sha256(base64(sha256(password + salt)) + challenge)).

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use tungstenite::Message;

/// Gives the authentication string of obs-websocket v5 for `password`, `salt` and `challenge`.
pub fn auth(password: &str, salt: &str, challenge: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = b64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    b64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

/// Runs `requests` (type, data) in one session at `url` and gives each one's responseData, in order.
/// Errors: OBS not there, a refused identify (a wrong password), or the first request that fails, in words.
pub fn session(url: &str, password: &str, requests: &[(&str, Value)]) -> Result<Vec<Value>, String> {
    let hostport = url.trim_start_matches("ws://").split('/').next().unwrap_or("");
    let addr = hostport.to_socket_addrs().map_err(|e| format!("OBS {url}: {e}"))?.next().ok_or_else(|| format!("OBS {url}: no address"))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).map_err(|e| format!("OBS {url} not reachable: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok();
    let (mut ws, _) = tungstenite::client(url, stream).map_err(|e| format!("OBS {url}: {e}"))?;
    let read = |ws: &mut tungstenite::WebSocket<TcpStream>| -> Result<Value, String> {
        loop {
            match ws.read().map_err(|e| format!("OBS: {e}"))? {
                Message::Text(t) => return serde_json::from_str(t.as_str()).map_err(|e| format!("OBS: {e}")),
                Message::Close(c) => return Err(format!("OBS closed: {}", c.map(|c| c.reason.to_string()).unwrap_or_default())),
                _ => {}
            }
        }
    };
    let hello = read(&mut ws)?;
    if hello["op"] != 0 {
        return Err("OBS: no Hello".into());
    }
    let mut identify = json!({"rpcVersion": 1, "eventSubscriptions": 0});
    if let Some(a) = hello["d"]["authentication"].as_object() {
        if password.is_empty() {
            return Err("OBS asks for a password (WBS_OBS_PASSWORD, or POST /api/x-record {\"password\"})".into());
        }
        identify["authentication"] = json!(auth(password, a["salt"].as_str().unwrap_or(""), a["challenge"].as_str().unwrap_or("")));
    }
    ws.send(Message::text(json!({"op": 1, "d": identify}).to_string())).map_err(|e| format!("OBS: {e}"))?;
    let ok = read(&mut ws)?;
    if ok["op"] != 2 {
        return Err("OBS refused the identify (the password?)".into());
    }
    let mut out = Vec::new();
    for (i, (kind, data)) in requests.iter().enumerate() {
        let id = format!("wbs-{i}");
        let mut d = json!({"requestType": kind, "requestId": id});
        if !data.is_null() {
            d["requestData"] = data.clone();
        }
        ws.send(Message::text(json!({"op": 6, "d": d}).to_string())).map_err(|e| format!("OBS: {e}"))?;
        loop {
            let m = read(&mut ws)?;
            if m["op"] == 7 && m["d"]["requestId"] == id.as_str() {
                let st = &m["d"]["requestStatus"];
                if st["result"] != true {
                    let _ = ws.close(None);
                    return Err(format!("OBS {kind}: {}", st["comment"].as_str().map_or_else(|| format!("code {}", st["code"]), String::from)));
                }
                out.push(m["d"]["responseData"].clone());
                break;
            }
        }
    }
    let _ = ws.close(None);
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
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", l.local_addr().unwrap());
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut recording = false;
            let mut scene = "LIVE".to_string();
            for s in l.incoming().flatten() {
                let Ok(mut ws) = tungstenite::accept(s) else { continue };
                let _ = ws.send(Message::text(json!({"op": 0, "d": {"rpcVersion": 1, "authentication": {"challenge": "ch4", "salt": "s4lt"}}}).to_string()));
                let Ok(Message::Text(t)) = ws.read() else { continue };
                let id: Value = serde_json::from_str(t.as_str()).unwrap_or(Value::Null);
                if id["d"]["authentication"] != super::auth(password, "s4lt", "ch4").as_str() {
                    let _ = ws.close(None);
                    continue;
                }
                let _ = ws.send(Message::text(json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string()));
                while let Ok(Message::Text(t)) = ws.read() {
                    let m: Value = serde_json::from_str(t.as_str()).unwrap_or(Value::Null);
                    let kind = m["d"]["requestType"].as_str().unwrap_or("").to_string();
                    log.lock().unwrap().push((kind.clone(), m["d"]["requestData"].clone()));
                    let (ok, data) = match kind.as_str() {
                        "GetRecordStatus" => (true, json!({"outputActive": recording, "outputPaused": false, "outputTimecode": if recording { "00:01:02.300" } else { "00:00:00.000" }})),
                        "GetSceneList" => (true, json!({"currentProgramSceneName": scene, "scenes": [{"sceneName": "WIDE", "sceneIndex": 0}, {"sceneName": "LIVE", "sceneIndex": 1}, {"sceneName": "SLATE", "sceneIndex": 2}]})),
                        "StartRecord" => (!recording, { recording = true; Value::Null }),
                        "StopRecord" => (recording, { recording = false; json!({"outputPath": "/tmp/x.mkv"}) }),
                        "SetCurrentProgramScene" => (true, { scene = m["d"]["requestData"]["sceneName"].as_str().unwrap_or("").into(); Value::Null }),
                        _ => (false, Value::Null),
                    };
                    let st = if ok { json!({"result": true, "code": 100}) } else { json!({"result": false, "code": 501, "comment": "not now"}) };
                    let _ = ws.send(Message::text(json!({"op": 7, "d": {"requestType": kind, "requestId": m["d"]["requestId"], "requestStatus": st, "responseData": data}}).to_string()));
                }
            }
        });
        (url, seen)
    }
}
