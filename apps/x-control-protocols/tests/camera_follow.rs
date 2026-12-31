// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CAMERA FOLLOW from end to end: speech gates and a fader in, an ATEM switcher out. The switcher is a stand-in on
//! 127.0.0.1; the connection to it is the real BLACKMAGIC plugin. The A566 and the FADERS are their own replies with the
//! gates set by the test. Nothing leaves this computer.
//!
//! Why here: a plugin must not depend on another plugin (host/tests/modular.rs), and this crate plugs many into one
//! process. One test function: the plugin registry is one per process.

use serde_json::{json, Value};
use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// Who talks (the first two microphones), and if fader 5 is open.
static STUDIO: Mutex<([bool; 2], bool)> = Mutex::new(([false; 2], true));

/// Answers for the A566 and the FADERS.
struct Sources;

impl Plugin for Sources {
    fn name(&self) -> &'static str {
        "test-sources"
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        let (talking, open) = *STUDIO.lock().unwrap();
        let reply = match path {
            "/api/a566" => {
                let mut reply = wbs_a566::status();
                for (place, talks) in talking.iter().enumerate() {
                    reply["channels"][place]["dialog"] = json!(talks);
                    reply["channels"][place]["mute"] = json!(false);
                }
                reply
            }
            "/api/faders" => {
                let mut reply = wbs_faders::status();
                reply["channels"][4]["on"] = json!(open);
                reply["channels"][4]["level_db"] = json!(0.0);
                reply
            }
            _ => return None,
        };
        Some(Ok(json_reply(&reply)))
    }
}

/// What the stand-in switcher has on its buses, and each command that came: the time and its name.
#[derive(Default)]
struct Switcher {
    program: u16,
    preview: u16,
    commands: Vec<(Instant, String)>,
    /// it answers nothing more
    gone: bool,
}

fn packet(flags: u8, session: u16, number: u16, payload: &[u8]) -> Vec<u8> {
    let mut bytes = ((u16::from(flags) << 8) | (12 + payload.len()) as u16).to_be_bytes().to_vec();
    bytes.extend(session.to_be_bytes());
    bytes.extend([0; 6]);
    bytes.extend(number.to_be_bytes());
    bytes.extend(payload);
    bytes
}

fn block(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = ((8 + data.len()) as u16).to_be_bytes().to_vec();
    bytes.extend([0, 0]);
    bytes.extend(name);
    bytes.extend(data);
    bytes
}

impl Switcher {
    fn buses(&self) -> Vec<u8> {
        let source = |number: u16| [0, 0, number.to_be_bytes()[0], number.to_be_bytes()[1]];
        [block(b"PrgI", &source(self.program)), block(b"PrvI", &source(self.preview))].concat()
    }

    /// Does a command as an ATEM does.
    fn obey(&mut self, payload: &[u8]) {
        let name = String::from_utf8_lossy(&payload[4..8]).to_string();
        match name.as_str() {
            "CPvI" => self.preview = u16::from_be_bytes([payload[10], payload[11]]),
            "DCut" => std::mem::swap(&mut self.program, &mut self.preview),
            other => panic!("not expected: {other}"),
        }
        self.commands.push((Instant::now(), name));
    }
}

/// Runs the switcher until the test ends. It tells its buses every 10 milliseconds and after each command.
fn run_switcher(socket: UdpSocket, switcher: Arc<Mutex<Switcher>>) {
    socket.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    let (mut buffer, mut client, mut number) = ([0u8; 2048], None, 0u16);
    loop {
        let received = socket.recv_from(&mut buffer);
        let mut switcher = switcher.lock().unwrap();
        if switcher.gone {
            continue;
        }
        let mut news = Vec::new();
        if let Ok((length, from)) = received {
            match buffer[0] & 0xf8 {
                0x10 => {
                    socket.send_to(&packet(0x10, 1, 0, &[2, 0, 0, 0, 0, 0, 0, 0]), from).unwrap();
                    client = Some(from);
                    for (source, name) in [(1u8, b"HOST"), (2, b"GUES"), (9, b"WIDE")] {
                        news.extend(block(b"InPr", &[&[0, source][..], &name[..], &[0; 16], &name[..]].concat()));
                    }
                    news.extend(switcher.buses());
                    news.extend(block(b"InCm", &[1, 0, 0, 0]));
                }
                0x08 => switcher.obey(&buffer[12..length]),
                // an acknowledgement gets no answer
                _ => continue,
            }
        }
        if let Some(client) = client {
            news.extend(switcher.buses());
            number = number.wrapping_add(1) & 0x7fff;
            socket.send_to(&packet(0x08, 0x8001, number, &news), client).unwrap();
        }
    }
}

fn post(route: &str, body: Value) -> Result<(), String> {
    wbs_plugin::route_post(route, &body.to_string()).expect("the plugin is there").map(|_| ())
}

fn follow(body: Value) -> Result<(), String> {
    post("/api/camera-follow", body)
}

fn get(route: &str) -> Value {
    match wbs_plugin::route_get(route, "") {
        Some(Ok(wbs_plugin::Reply::Json(200, body))) => serde_json::from_slice(&body).unwrap(),
        _ => panic!("no answer from {route}"),
    }
}

fn wait_for(what: &str, seconds: u64, reached: impl Fn(&Value) -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        if reached(&get("/api/camera-follow")) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} is not reached: {}", get("/api/camera-follow"));
}

fn talk(host: bool, guest: bool) {
    STUDIO.lock().unwrap().0 = [host, guest];
}

#[test]
fn the_switcher_follows_the_talker_and_a_manual_cut_wins() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let switcher = Arc::new(Mutex::new(Switcher { program: 9, preview: 5, ..Switcher::default() }));
    let runs = switcher.clone();
    std::thread::spawn(move || run_switcher(socket, runs));

    wbs_plugin::register(&Sources);
    wbs_x_blackmagic::plug();
    wbs_x_camera_follow::plug();
    wbs_plugin::start_all();
    post("/api/blackmagic", json!({"device": 1, "kind": "atem", "name": "STAND-IN", "host": "127.0.0.1", "port": port, "on": true})).unwrap();
    assert!(follow(json!({"auto": true})).is_err(), "no map yet");
    follow(json!({"device": 1, "wide": 9, "minimum_shot_seconds": 1.0, "hold_seconds": 1.0})).unwrap();
    follow(json!({"microphone": 1, "input": 1})).unwrap();
    follow(json!({"microphone": 2, "input": 2, "fader": 5})).unwrap();
    wait_for("the switcher", 10, |state| state["connected"] == true && state["program"] == 9);
    assert_eq!(get("/api/camera-follow")["auto"], false, "AUTO is off at the start");

    // AUTO off: speech moves nothing
    talk(true, false);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(switcher.lock().unwrap().commands.is_empty());

    // AUTO on: the shot follows the talker, preview first
    follow(json!({"auto": true})).unwrap();
    wait_for("the host", 5, |state| state["program"] == 1);
    let names: Vec<String> = switcher.lock().unwrap().commands.iter().map(|(_, name)| name.clone()).collect();
    assert_eq!(names.last().map(String::as_str), Some("DCut"));
    assert!(names[..names.len() - 1].iter().all(|name| name == "CPvI") && names.len() > 1, "{names:?}");
    for turn in 0..12 {
        talk(turn % 2 == 0, turn % 2 == 1);
        std::thread::sleep(Duration::from_millis(500));
    }
    talk(false, true);
    wait_for("the guest", 5, |state| state["program"] == 2);
    let cuts: Vec<Instant> = switcher.lock().unwrap().commands.iter().filter(|(_, name)| name == "DCut").map(|(at, _)| *at).collect();
    assert!(cuts.len() > 3 && cuts.windows(2).all(|pair| pair[1] - pair[0] >= Duration::from_secs(1)), "never faster than the minimum shot time");

    // the guest's fader closes: nobody is on, the wide shot after the hold time
    STUDIO.lock().unwrap().1 = false;
    wait_for("the wide shot", 5, |state| state["program"] == 9);

    // a cut at the switcher itself: AUTO off, and the shot stays
    switcher.lock().unwrap().program = 6;
    wait_for("the end of AUTO", 3, |state| state["auto"] == false && state["stopped"] == "MANUAL CUT");
    let commands = switcher.lock().unwrap().commands.len();
    talk(true, false);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(switcher.lock().unwrap().commands.len(), commands);
    assert_eq!(switcher.lock().unwrap().program, 6);

    // the log has both, with timecode
    let log = get("/api/camera-follow/log");
    let entries = log["entries"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["event"] == "shot" && entry["input"] == 2 && entry["by"] == "director" && entry["name"] == "GUES"), "{log}");
    assert!(entries.iter().any(|entry| entry["event"] == "shot" && entry["input"] == 6 && entry["by"] == "operator"));
    assert!(entries.iter().any(|entry| entry["event"] == "talk_start" && entry["microphone"] == 1));
    assert!(entries.iter().all(|entry| entry["timecode"].as_str().is_some_and(|timecode| timecode.len() == 11)));

    // the switcher goes away: AUTO off; it comes back: AUTO stays off
    follow(json!({"auto": true})).unwrap();
    wait_for("the host again", 5, |state| state["program"] == 1 && state["phase"] == "watching");
    switcher.lock().unwrap().gone = true;
    wait_for("the loss", 12, |state| state["auto"] == false && state["stopped"] == "SWITCHER LOST");
    let commands = switcher.lock().unwrap().commands.len();
    switcher.lock().unwrap().gone = false;
    wait_for("the return", 12, |state| state["connected"] == true);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(get("/api/camera-follow")["auto"], false);
    assert_eq!(switcher.lock().unwrap().commands.len(), commands);
}
