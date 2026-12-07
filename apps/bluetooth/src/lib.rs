// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Bluetooth: the module that discovers Bluetooth devices around the TAP.
//!
//! Linux (BlueZ): one long-lived `bluetoothctl` child. Its event stream ([NEW] / [CHG] / [DEL])
//! keeps the device list live; `info` fills each device in. Scanning runs only while asked for and
//! stops itself after SCAN_SECS (an inquiry scan degrades A2DP audio on connected headphones).
//! Its default agent answers Just-Works pairing; a passkey confirmation is accepted only while a
//! pair this TAP asked for is pending.
//!
//! GET  /api/bluetooth  {available, reason?, controller{address,name,powered,discovering},
//!                       scanning, scan_left, devices[{address,name,named,icon,rssi,battery,
//!                       paired,trusted,connected,audio}], events[{t,msg}], dry_run}
//! POST /api/bluetooth  {scan: bool} | {power: bool} |
//!                      {address, action: "connect"|"disconnect"|"pair"|"trust"|"untrust"|"forget"}
//!                      ("connect" trusts and pairs first when needed). Under WBS_DRY_RUN only
//!                      scanning runs; device actions are refused.

pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_common::now_f64;

const SCAN_SECS: u64 = 60;
const EVENTS: usize = 100;
const AREA: &str = "Bluetooth";

#[derive(Default, Clone)]
struct Device {
    name: String,
    icon: String,
    rssi: Option<i64>,
    battery: Option<i64>,
    paired: bool,
    trusted: bool,
    connected: bool,
    audio: bool,
}

#[derive(Default)]
struct Controller {
    address: String,
    name: String,
    powered: bool,
    discovering: bool,
}

#[derive(Default)]
struct State {
    running: bool,
    reason: String,
    controller: Controller,
    devices: BTreeMap<String, Device>,
    scan_until: Option<Instant>,
    pair_pending: Option<(String, Instant)>,
    events: VecDeque<(f64, String)>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default()))
}
fn st() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}
fn stdin() -> &'static Mutex<Option<ChildStdin>> {
    static I: OnceLock<Mutex<Option<ChildStdin>>> = OnceLock::new();
    I.get_or_init(|| Mutex::new(None))
}

fn event(s: &mut State, msg: String) {
    wbs_log::info(AREA, &msg);
    s.events.push_back((now_f64(), msg));
    while s.events.len() > EVENTS {
        s.events.pop_front();
    }
}

/// One command to bluetoothctl.
fn send(cmd: &str) -> Result<(), String> {
    let mut g = stdin().lock().unwrap_or_else(|e| e.into_inner());
    let w = g.as_mut().ok_or("Bluetooth is not running (no bluetoothctl / bluetoothd)")?;
    w.write_all(format!("{cmd}\n").as_bytes()).and_then(|_| w.flush()).map_err(|e| e.to_string())
}

fn valid_mac(a: &str) -> bool {
    a.len() == 17 && a.split(':').count() == 6 && a.split(':').all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Drop ANSI colour codes and bluetoothctl's `[name]# ` prompts; keep the last `\r` segment.
fn clean(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' {
            out.clear();
            continue;
        }
        out.push(c);
    }
    let mut s = out.as_str();
    while s.starts_with('[') {
        match s.find("]# ") {
            Some(i) if !s[..i].contains(' ') || !s[1..i].starts_with(|c: char| c.is_ascii_uppercase() && s[1..i].len() <= 3) => s = &s[i + 3..],
            _ => break,
        }
    }
    s.trim_end().to_string()
}

/// "0xffffffc1 (-63)" → -63; "yes" → used by bools.
fn paren_num(v: &str) -> Option<i64> {
    v.rsplit_once('(').and_then(|(_, r)| r.trim_end_matches(')').trim().parse().ok())
}

fn set_prop(d: &mut Device, key: &str, val: &str) {
    let yes = val.trim() == "yes";
    match key {
        // a scan reports headphones' LE twin as "LE_<name>": keep the name the device was paired by
        "Name" if !(d.paired && val.trim().strip_prefix("LE_") == Some(d.name.as_str())) => d.name = val.trim().to_string(),
        "Alias" if d.name.is_empty() => d.name = val.trim().to_string(),
        "Icon" => {
            d.icon = val.trim().to_string();
            d.audio = d.icon.starts_with("audio") || d.audio;
        }
        "RSSI" => d.rssi = if val.contains("nil") { None } else { paren_num(val).or_else(|| val.trim().parse().ok()) },
        "Battery Percentage" => d.battery = paren_num(val),
        "Paired" => d.paired = yes,
        "Trusted" => d.trusted = yes,
        "Connected" => d.connected = yes,
        "UUID" if val.contains("Audio Sink") || val.contains("Headset") || val.contains("Handsfree") => d.audio = true,
        _ => {}
    }
}

/// What the parser carries between lines: the device an `info` block is describing.
#[derive(Default)]
struct Parser {
    info: Option<String>,
}

impl Parser {
    fn line(&mut self, raw: &str) {
        let line = clean(raw);
        if line.is_empty() {
            return;
        }
        let mut s = st();
        // info block: "Device MAC (public)" then "\tKey: Value"
        if let Some(rest) = line.strip_prefix("Device ") {
            let mut p = rest.splitn(2, ' ');
            let mac = p.next().unwrap_or("").to_string();
            let tail = p.next().unwrap_or("");
            if valid_mac(&mac) {
                if tail == "(public)" || tail == "(random)" {
                    self.info = Some(mac.clone());
                    s.devices.entry(mac).or_default();
                } else {
                    // `devices` listing: "Device MAC Name"
                    self.info = None;
                    let fresh = !s.devices.contains_key(&mac);
                    let d = s.devices.entry(mac.clone()).or_default();
                    if d.name.is_empty() {
                        d.name = tail.to_string();
                    }
                    if fresh {
                        drop(s);
                        let _ = send(&format!("info {mac}"));
                    }
                }
                return;
            }
        }
        if raw.starts_with('\t') || line.starts_with('\t') {
            if let Some(mac) = self.info.clone() {
                if let Some((k, v)) = line.trim_start().split_once(':') {
                    if let Some(d) = s.devices.get_mut(&mac) {
                        set_prop(d, k.trim(), v);
                    }
                }
            }
            return;
        }
        if line.starts_with("  ") {
            return; // hex dump under ManufacturerData / ServiceData
        }
        self.info = None;
        // [NEW] / [CHG] / [DEL] events
        let Some((tag, rest)) = line.strip_prefix('[').and_then(|l| l.split_once("] ")) else {
            if line.contains("Failed to") || line.contains("not available") || line.contains("org.bluez.Error") {
                event(&mut s, line);
            } else if line.contains("Pairing successful") || line.contains("Connection successful") || line.contains("Successful disconnected") {
                event(&mut s, line);
            }
            return;
        };
        let mut p = rest.splitn(3, ' ');
        let (what, id, tail) = (p.next().unwrap_or(""), p.next().unwrap_or("").to_string(), p.next().unwrap_or(""));
        match (tag, what) {
            ("NEW", "Device") if valid_mac(&id) => {
                let fresh = !s.devices.contains_key(&id);
                let d = s.devices.entry(id.clone()).or_default();
                if d.name.is_empty() {
                    d.name = tail.to_string();
                }
                if fresh {
                    drop(s);
                    let _ = send(&format!("info {id}"));
                }
            }
            ("DEL", "Device") => {
                s.devices.remove(&id);
            }
            ("CHG", "Device") => {
                if let Some((k, v)) = tail.split_once(':') {
                    let (k, v) = (k.trim(), v.to_string());
                    let name = {
                        let d = s.devices.entry(id.clone()).or_default();
                        let was = d.connected;
                        set_prop(d, k, &v);
                        (k == "Connected" && was != d.connected).then(|| (d.name.clone(), d.connected))
                    };
                    if let Some((n, on)) = name {
                        event(&mut s, format!("{} {}", if n.is_empty() { &id } else { &n }, if on { "connected" } else { "disconnected" }));
                    }
                } else if tail.contains("RSSI is nil") {
                    if let Some(d) = s.devices.get_mut(&id) {
                        d.rssi = None;
                    }
                }
            }
            ("CHG", "Controller") => {
                if let Some((k, v)) = tail.split_once(':') {
                    let yes = v.trim() == "yes";
                    match k.trim() {
                        "Discovering" => s.controller.discovering = yes,
                        "Powered" => s.controller.powered = yes,
                        "Alias" | "Name" => s.controller.name = v.trim().to_string(),
                        _ => {}
                    }
                }
            }
            ("NEW", "Controller") => {
                s.controller.address = id;
            }
            _ => {}
        }
    }

    /// An unfinished line ending in an agent question.
    fn prompt(&mut self, partial: &str) -> bool {
        let line = clean(partial);
        if line.contains("(yes/no)") {
            let ok = st().pair_pending.as_ref().is_some_and(|(_, t)| t.elapsed() < Duration::from_secs(30));
            let _ = send(if ok { "yes" } else { "no" });
            let mut s = st();
            event(&mut s, format!("{}: {}", if ok { "accepted" } else { "refused (no pair asked for)" }, line.trim()));
            return true;
        }
        false
    }
}

fn controller_show() {
    let Some(out) = wbs_common::run_cmd(&["bluetoothctl", "show"], Duration::from_secs(5)) else { return };
    let mut s = st();
    for l in out.lines() {
        let l = clean(l);
        if let Some(rest) = l.strip_prefix("Controller ") {
            s.controller.address = rest.split(' ').next().unwrap_or("").to_string();
        } else if let Some((k, v)) = l.trim().split_once(':') {
            match k {
                "Alias" => s.controller.name = v.trim().to_string(),
                "Powered" => s.controller.powered = v.trim() == "yes",
                "Discovering" => s.controller.discovering = v.trim() == "yes",
                _ => {}
            }
        }
    }
}

/// Run bluetoothctl until it exits; then try again.
fn client_loop() {
    loop {
        if wbs_common::is_shutting_down() {
            return;
        }
        let child = Command::new("bluetoothctl").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let mut s = st();
                s.running = false;
                s.reason = format!("bluetoothctl: {e} (install bluez)");
                drop(s);
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
        };
        *stdin().lock().unwrap_or_else(|e| e.into_inner()) = child.stdin.take();
        {
            let mut s = st();
            s.running = true;
            s.reason.clear();
        }
        controller_show();
        let _ = send("devices");
        let mut out = child.stdout.take().expect("piped stdout");
        let mut parser = Parser::default();
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match out.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    while let Some(i) = buf.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = buf.drain(..=i).collect();
                        parser.line(String::from_utf8_lossy(&line[..line.len() - 1]).as_ref());
                    }
                    if !buf.is_empty() && parser.prompt(&String::from_utf8_lossy(&buf)) {
                        buf.clear();
                    }
                }
            }
        }
        *stdin().lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = child.wait();
        {
            let mut s = st();
            s.running = false;
            s.reason = "bluetoothctl exited (bluetoothd not running?)".into();
            s.controller.discovering = false;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

/// Stops the scan when its time is up; refreshes the paired devices' battery and signal.
fn watch_loop() {
    let mut tick = 0u64;
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_secs(1));
        tick += 1;
        let expired = {
            let mut s = st();
            let e = s.scan_until.is_some_and(|t| Instant::now() >= t);
            if e {
                s.scan_until = None;
            }
            e
        };
        if expired {
            let _ = send("scan off");
        }
        if tick % 20 == 0 {
            let connected: Vec<String> = st().devices.iter().filter(|(_, d)| d.connected).map(|(a, _)| a.clone()).collect();
            for a in connected {
                let _ = send(&format!("info {a}"));
            }
        }
    }
}

pub fn start() {
    if !cfg!(target_os = "linux") {
        st().reason = "Bluetooth discovery is BlueZ (Linux) only in this build".into();
        return;
    }
    if !wbs_common::which("bluetoothctl") {
        st().reason = "bluetoothctl not found (install bluez)".into();
        return;
    }
    std::thread::Builder::new().name("bluetooth".into()).spawn(client_loop).ok();
    std::thread::Builder::new().name("bluetooth-scan".into()).spawn(watch_loop).ok();
}

fn device_json(a: &str, d: &Device) -> Value {
    let named = !d.name.is_empty() && d.name.replace('-', ":") != a;
    // headphones' BLE side calls itself "LE_<name>": show the name
    let name = d.name.strip_prefix("LE_").unwrap_or(&d.name);
    json!({
        "address": a,
        "name": if named { name } else { "" },
        "named": named,
        "icon": d.icon,
        "rssi": d.rssi,
        "battery": d.battery,
        "paired": d.paired,
        "trusted": d.trusted,
        "connected": d.connected,
        "audio": d.audio,
    })
}

pub fn status() -> Value {
    let s = st();
    let mut devs: Vec<(&String, &Device)> = s.devices.iter().collect();
    // connected, then paired, then the strongest signal; nameless last
    devs.sort_by_key(|(a, d)| {
        let named = !d.name.is_empty() && d.name.replace('-', ":") != **a;
        (!d.connected, !d.paired, !named, -(d.rssi.unwrap_or(-200)))
    });
    let mut v = json!({
        "available": s.running,
        "controller": {
            "address": s.controller.address,
            "name": s.controller.name,
            "powered": s.controller.powered,
            "discovering": s.controller.discovering,
        },
        "scanning": s.scan_until.is_some(),
        "scan_left": s.scan_until.map(|t| t.saturating_duration_since(Instant::now()).as_secs()).unwrap_or(0),
        "devices": devs.iter().map(|(a, d)| device_json(a, d)).collect::<Vec<_>>(),
        "events": s.events.iter().map(|(t, m)| json!({"t": t, "msg": m})).collect::<Vec<_>>(),
        "dry_run": wbs_common::dry_run(),
    });
    if !s.reason.is_empty() {
        v["reason"] = json!(s.reason);
    }
    v
}

pub fn control(body: &Map<String, Value>) -> Result<Value, String> {
    if let Some(on) = body.get("scan").and_then(Value::as_bool) {
        send(if on { "scan on" } else { "scan off" })?;
        let mut s = st();
        s.scan_until = on.then(|| Instant::now() + Duration::from_secs(SCAN_SECS));
        event(&mut s, if on { format!("scanning ({SCAN_SECS} s)") } else { "scan stopped".into() });
        drop(s);
        return Ok(status());
    }
    if let Some(on) = body.get("power").and_then(Value::as_bool) {
        if wbs_common::dry_run() {
            return Err("dry run: the radio is left as it is".into());
        }
        send(if on { "power on" } else { "power off" })?;
        std::thread::sleep(Duration::from_millis(300));
        controller_show();
        return Ok(status());
    }
    let a = body.get("address").and_then(Value::as_str).unwrap_or("").to_ascii_uppercase();
    if !valid_mac(&a) {
        return Err("address must be a Bluetooth address (AA:BB:CC:DD:EE:FF)".into());
    }
    let act = body.get("action").and_then(Value::as_str).unwrap_or("");
    if wbs_common::dry_run() {
        return Err(format!("dry run: {act} {a} not sent"));
    }
    let d = st().devices.get(&a).cloned().unwrap_or_default();
    let cmds: Vec<String> = match act {
        "connect" => {
            let mut v = Vec::new();
            if !d.trusted {
                v.push(format!("trust {a}"));
            }
            if !d.paired {
                v.push(format!("pair {a}"));
            }
            v.push(format!("connect {a}"));
            v
        }
        "pair" => vec![format!("trust {a}"), format!("pair {a}")],
        "disconnect" => vec![format!("disconnect {a}")],
        "trust" => vec![format!("trust {a}")],
        "untrust" => vec![format!("untrust {a}")],
        "forget" => vec![format!("remove {a}")],
        _ => return Err(format!("unknown action '{act}' (connect, disconnect, pair, trust, untrust, forget)")),
    };
    {
        let mut s = st();
        if cmds.iter().any(|c| c.starts_with("pair ")) {
            s.pair_pending = Some((a.clone(), Instant::now()));
        }
        let n = if d.name.is_empty() { a.clone() } else { d.name.clone() };
        event(&mut s, format!("{act} {n}"));
    }
    // pair and connect take seconds: queue them in order off the request thread
    std::thread::spawn(move || {
        for c in cmds {
            if send(&c).is_err() {
                return;
            }
            let wait = if c.starts_with("pair ") { 8 } else if c.starts_with("connect ") { 2 } else { 0 };
            std::thread::sleep(Duration::from_millis(300 + wait * 1000));
        }
        let _ = send(&format!("info {a}"));
    });
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_prompts_and_colours() {
        assert_eq!(clean("\x1b[0;94m[WH-1000XM3]\x1b[0m# [\x1b[0;93mCHG\x1b[0m] Device CC:98:8B:E3:B6:B3 RSSI: 0xffffffc1 (-63)"),
            "[CHG] Device CC:98:8B:E3:B6:B3 RSSI: 0xffffffc1 (-63)");
        assert_eq!(clean("\x1b[0;94m[bluetooth]\x1b[0m# \x1b[C\x1b[CWH-1000XM3\rscan on"), "scan on");
        assert_eq!(clean("\x1b[0;94m[My Speaker]\x1b[0m# Discovery started"), "Discovery started");
        assert_eq!(clean("[NEW] Device 73:47:94:41:6B:1F 73-47-94-41-6B-1F"), "[NEW] Device 73:47:94:41:6B:1F 73-47-94-41-6B-1F");
    }

    #[test]
    fn reads_numbers_and_macs() {
        assert_eq!(paren_num("0xffffffc1 (-63)"), Some(-63));
        assert_eq!(paren_num(" 0x5a (90)"), Some(90));
        assert!(valid_mac("CC:98:8B:E3:B6:B3"));
        assert!(!valid_mac("CC:98:8B:E3:B6"));
        let mut d = Device::default();
        set_prop(&mut d, "Icon", " audio-headset");
        set_prop(&mut d, "Connected", " yes");
        assert!(d.audio && d.connected);
    }
}
