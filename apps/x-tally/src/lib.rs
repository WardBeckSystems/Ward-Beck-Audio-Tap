// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TALLY (MXL VIDEO ▸ TALLY BUCKET, XTM.WBSps.ca#203): who is on air, to everything that lights.
//!
//! Modules:
//!   X738 TALLY MASTER  LIVE / REH, the source-to-lamp map (16 lamps), TEST ALL
//!   X739 TSL OUT       per destination (8): TSL v3.1 / v5 key, UDP / TCP, address, host, port, ON lamp
//!
//! Where the tally comes from: the VISION MIXER's tallies in the Tap's IS-07 store (`vmix/src/<n>/program`,
//! `vmix/src/<n>/preview`, `vmix/src/<n>/name`; apps/x-vmix), read with `wbs_tally::value`, so the two plugins never
//! depend on each other and may run in separate processes. Where it goes:
//! - the Tap's IS-07 store: `tally/lamp/<n>/program`, `tally/lamp/<n>/preview` (bool), `tally/lamp/<n>/colour`
//!   (off / red / green / amber), `tally/mode`;
//! - TSL UMD v3.1 / v5.0 over UDP or TCP to each destination that is ON: at each change and once a second;
//! - the PTZ cameras' keys: a lamp given a camera lights that camera's key red / green (`POST /api/ptz {tally}`); the
//!   lamp → camera map is kept in the STATEBASE (`tally.cams`; cams.rs, XTM.WBSps.ca#203).
//!
//! API:
//! ```text
//! GET  /api/tally   {mode, test, map, cams, sources: [{n, name}], lamps: [{n, source, camera, name, colour}], dests: [{n, name, host,
//!                      port, proto, version, address, screen, on, sent, error}], vmix: bool (the mixer's tallies are there)}
//! POST /api/tally   {mode: "live"|"reh"} | {test: bool} | {lamp, source?, camera?} | {dest, name|host|port|proto|version|
//!                      address|screen|on}. The reply is the new GET. (camera: the PTZ camera the lamp lights, 0 none)
//! ```
//!
//! Files: master.rs (the rules, no I/O), tsl.rs (the encoders), cams.rs (the PTZ lamps and their STATEBASE key),
//! plugin.rs (the host).

pub mod cams;
mod master;
mod plugin;
pub mod tsl;

pub use master::{CAMERAS, DESTS, LAMPS, SOURCES};
pub use plugin::plug;

use master::{Dest, Lamp, Master, Version};
use serde_json::{json, Map, Value};
use std::io::Write as _;
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What one destination did. Why: the ON lamp is lit only while packets go out without error.
#[derive(Clone, Debug, Default)]
struct Out {
    sent: u64,
    error: String,
}

/// The shared state.
struct State {
    m: Master,
    out: [Out; DESTS],
    /// the lamps last sent, and when
    last: Vec<Lamp>,
    at: Option<Instant>,
    /// the mixer's tallies were found in the store
    vmix: bool,
    /// what each PTZ camera's key was last sent, and when all were last sent (cams.rs)
    ptz: BTreeMap<u32, cams::Lit>,
    ptz_at: Option<Instant>,
}

/// The one state, from tally.json. Why: the API, the loop and the tallies share it.
fn lock() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let m = std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|v| master::from_json(&v)).unwrap_or_default();
        Mutex::new(State { m, out: Default::default(), last: Vec::new(), at: None, vmix: false, ptz: BTreeMap::new(), ptz_at: None })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// tally.json beside the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("tally.json")
}

/// Reads what is on air from the store: (programme, preset, found). Why: the mixer may be in another process.
fn on_air() -> (Vec<usize>, Vec<usize>, bool) {
    let (mut p, mut v, mut found) = (Vec::new(), Vec::new(), false);
    for n in 1..=SOURCES {
        if let Some(x) = wbs_tally::value(&format!("vmix/src/{n}/program")) {
            found = true;
            if x == json!(true) {
                p.push(n);
            }
        }
        if wbs_tally::value(&format!("vmix/src/{n}/preview")) == Some(json!(true)) {
            v.push(n);
        }
    }
    (p, v, found)
}

/// The name of source `n` from the store ("SRC n" when the mixer has none).
fn name_of(n: usize) -> String {
    wbs_tally::value(&format!("vmix/src/{n}/name")).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| format!("SRC {n}"))
}

/// Gives the lamps now. Why: GET and the loop.
fn lamps_now(m: &Master) -> (Vec<Lamp>, bool) {
    let (p, v, found) = on_air();
    (m.lamps(&p, &v, &name_of), found)
}

/// GET /api/tally.
pub fn status() -> Value {
    let (lamps, found) = lamps_now(&lock().m);
    let s = lock();
    reply(&s, &lamps, found)
}

fn reply(s: &State, lamps: &[Lamp], found: bool) -> Value {
    let m = &s.m;
    json!({
        "mode": if m.mode == master::Mode::Reh { "reh" } else { "live" }, "test": m.test, "map": m.map, "cams": m.cams, "vmix": found,
        "sources": (1..=SOURCES).map(|n| json!({"n": n, "name": name_of(n)})).collect::<Vec<_>>(),
        "lamps": lamps.iter().enumerate().map(|(i, l)| json!({"n": i + 1, "source": l.source, "camera": m.cams[i], "name": l.name, "colour": l.colour.name()})).collect::<Vec<_>>(),
        "dests": m.dests.iter().enumerate().map(|(i, d)| json!({"n": i + 1, "name": d.name, "host": d.host, "port": d.port,
            "proto": if d.tcp { "tcp" } else { "udp" }, "version": if d.version == Version::V31 { "3.1" } else { "5" },
            "address": d.address, "screen": d.screen, "on": d.on, "sent": s.out[i].sent, "error": s.out[i].error,
            "ok": d.on && s.out[i].error.is_empty() && s.out[i].sent > 0})).collect::<Vec<_>>(),
    })
}

/// POST /api/tally. Why: each key of the two faces, each parameter.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let kept = {
        let mut s = lock();
        let before = s.m.cams;
        s.m.apply(d)?;
        let kept = (s.m.cams != before).then_some(s.m.cams);
        let _ = std::fs::write(path(), master::to_json(&s.m).to_string());
        s.at = None; // send at once
        if let Some(i) = d.get("dest").and_then(Value::as_u64) {
            if let Some(o) = s.out.get_mut(i as usize - 1) {
                *o = Out::default();
            }
        }
        kept
    };
    if let Some(c) = kept {
        if !cams::save(&c) {
            wbs_log::warn("tally", "the PTZ lamp map did not reach the STATEBASE: it holds for this run only");
        }
    }
    tick(&mut sender());
    Ok(status())
}

/// The sockets. Why: one UDP socket for all, one TCP stream per TCP destination, kept open.
#[derive(Default)]
pub struct Sender {
    udp: Option<UdpSocket>,
    tcp: [Option<(String, TcpStream)>; DESTS],
    /// the last failed TCP connect, so a dead host is tried every 5 s, not 10 times a second
    tried: [Option<Instant>; DESTS],
}

fn sender() -> MutexGuard<'static, Sender> {
    static S: OnceLock<Mutex<Sender>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Sender::default())).lock().unwrap_or_else(|e| e.into_inner())
}

/// The datagrams (or stream chunks) of a destination for these lamps. Why: `send_dest` sends them; the tests read them.
pub fn packets(d: &Dest, lamps: &[Lamp]) -> Result<Vec<Vec<u8>>, String> {
    let umds: Vec<tsl::Umd> = lamps.iter().enumerate().map(|(i, l)| tsl::Umd { index: d.address + i as u16, colour: l.colour, text: l.name.clone() }).collect();
    match d.version {
        Version::V31 => umds.iter().map(|u| tsl::v31(u, tsl::BRIGHT).map(|b| b.to_vec())).collect(),
        Version::V5 => Ok(tsl::v5(d.screen, &umds, tsl::BRIGHT).into_iter().map(|p| if d.tcp { tsl::v5_tcp(&p) } else { p }).collect()),
    }
}

/// Sends one destination's lamps. Gives the number of packets sent, or the error.
pub fn send_dest(i: usize, d: &Dest, lamps: &[Lamp], s: &mut Sender) -> Result<u64, String> {
    let pk = packets(d, lamps)?;
    let to = format!("{}:{}", d.host, d.port);
    if d.tcp {
        if s.tcp[i].as_ref().is_some_and(|(a, _)| *a != to) {
            s.tcp[i] = None;
        }
        if s.tcp[i].is_none() {
            if s.tried[i].is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
                return Err("not connected".into());
            }
            s.tried[i] = Some(Instant::now());
            let addr = to.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
            let st = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).map_err(|e| e.to_string())?;
            let _ = st.set_write_timeout(Some(Duration::from_millis(300)));
            let _ = st.set_nodelay(true);
            s.tcp[i] = Some((to.clone(), st));
        }
        let (_, st) = s.tcp[i].as_mut().unwrap();
        for p in &pk {
            if let Err(e) = st.write_all(p) {
                s.tcp[i] = None;
                return Err(e.to_string());
            }
        }
    } else {
        if s.udp.is_none() {
            s.udp = Some(UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?);
        }
        let u = s.udp.as_ref().unwrap();
        for p in &pk {
            u.send_to(p, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(pk.len() as u64)
}

/// Publishes the lamps as IS-07 tallies (only the changes go out). Why: every lamp a tally (#185).
fn publish(m: &Master, lamps: &[Lamp]) {
    wbs_tally::set("tally/mode", "TALLY · MODE", "TALLY", json!(if m.mode == master::Mode::Reh { "reh" } else { "live" }), "tap");
    for (i, l) in lamps.iter().enumerate() {
        let n = i + 1;
        let red = matches!(l.colour, tsl::Colour::Red | tsl::Colour::Amber);
        wbs_tally::set(&format!("tally/lamp/{n}/program"), &format!("TALLY · LAMP {n} · PGM"), "TALLY", json!(red), "tap");
        wbs_tally::set(&format!("tally/lamp/{n}/preview"), &format!("TALLY · LAMP {n} · PVW"), "TALLY", json!(l.colour == tsl::Colour::Green), "tap");
        wbs_tally::set(&format!("tally/lamp/{n}/colour"), &format!("TALLY · LAMP {n}"), "TALLY", json!(l.colour.name()), "tap");
    }
}

/// Puts the map kept in the STATEBASE into the master. Why: cams.rs restores it at the start.
pub(crate) fn set_cams(c: [u32; LAMPS]) {
    lock().m.cams = c;
}

/// Sends the PTZ cameras' keys what their lamps show: the changes, and all of them every `cams::RESEND`.
fn push_ptz(m: &Master, lamps: &[Lamp]) {
    let want = cams::wants(lamps, &m.cams);
    let (last, all) = {
        let s = lock();
        (s.ptz.clone(), s.ptz_at.is_none_or(|t| t.elapsed() >= cams::RESEND))
    };
    let send = cams::changes(&want, &last, all);
    if send.is_empty() {
        return;
    }
    for (c, lit) in &send {
        cams::send(*c, *lit);
    }
    let mut s = lock();
    s.ptz = want;
    if all {
        s.ptz_at = Some(Instant::now());
    }
}

/// One round: the lamps from the store, the tallies, and TSL to each destination that is ON when something changed
/// or a second has passed. Why: the loop and each POST call it.
fn tick(snd: &mut Sender) {
    let m = lock().m.clone();
    let (lamps, found) = lamps_now(&m);
    publish(&m, &lamps);
    push_ptz(&m, &lamps);
    let due = {
        let mut s = lock();
        s.vmix = found;
        let due = s.last != lamps || s.at.is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
        if due {
            s.last = lamps.clone();
            s.at = Some(Instant::now());
        }
        due
    };
    if !due {
        return;
    }
    let results: Vec<(usize, Result<u64, String>)> = m.dests.iter().enumerate().filter(|(_, d)| d.on && !d.host.is_empty()).map(|(i, d)| (i, send_dest(i, d, &lamps, snd))).collect();
    let mut s = lock();
    for (i, r) in results {
        match r {
            Ok(n) => {
                s.out[i].sent += n;
                s.out[i].error.clear();
            }
            Err(e) => {
                if s.out[i].error != e {
                    wbs_log::warn("tally", &format!("TSL {}: {e}", m.dests[i].name));
                }
                s.out[i].error = e;
            }
        }
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the loop: every 100 ms. Why: a cut must reach the cameras within a few frames.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    cams::restore_later();
    wbs_plugin::spawn_named("tally-tsl", || loop {
        tick(&mut sender());
        std::thread::sleep(Duration::from_millis(100));
    });
}

/// The destinations as devices. Why: GET /api/plugins and BCP-008 show each TSL output and whether it works.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock();
    let mut v = vec![wbs_plugin::Device {
        id: "tally-master".into(),
        label: "X738 TALLY MASTER".into(),
        kind: "tally".into(),
        on: s.vmix,
        endpoints: vec!["/api/tally".into()],
        extra: json!({"mode": if s.m.mode == master::Mode::Reh { "reh" } else { "live" }}),
        ..Default::default()
    }];
    for (i, d) in s.m.dests.iter().enumerate() {
        v.push(wbs_plugin::Device {
            id: format!("tsl-{}", i + 1),
            label: format!("X739 TSL OUT {}", d.name),
            kind: "tsl-sender".into(),
            on: d.on && s.out[i].error.is_empty(),
            endpoints: vec![format!("/api/tally#dest{}", i + 1)],
            extra: json!({"to": format!("{}:{}", d.host, d.port), "proto": if d.tcp { "tcp" } else { "udp" }, "version": if d.version == Version::V31 { "3.1" } else { "5" }}),
            ..Default::default()
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use tsl::Colour;

    fn lamps() -> Vec<Lamp> {
        (0..LAMPS).map(|i| Lamp { source: i + 1, name: format!("CAM {}", i + 1), colour: if i == 0 { Colour::Red } else if i == 1 { Colour::Green } else { Colour::Off } }).collect()
    }

    /// v5 over UDP: one datagram with 16 displays arrives, byte for byte the encoder's.
    #[test]
    fn udp_v5_arrives() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let d = Dest { name: "MV".into(), host: "127.0.0.1".into(), port: rx.local_addr().unwrap().port(), tcp: false, version: Version::V5, address: 10, screen: 0, on: true };
        let mut s = Sender::default();
        assert_eq!(send_dest(0, &d, &lamps(), &mut s).unwrap(), 1);
        let mut buf = [0u8; 2048];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], &packets(&d, &lamps()).unwrap()[0][..]);
        // the first display: index 10, red on all three tallies at brightness 3, "CAM 1"
        assert_eq!(&buf[6..17], &[10, 0, 0xD5, 0, 5, 0, b'C', b'A', b'M', b' ', b'1']);
    }

    /// v3.1 over UDP: 16 datagrams of 18 bytes, addresses from the base.
    #[test]
    fn udp_v31_arrives() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let d = Dest { name: "CAMS".into(), host: "127.0.0.1".into(), port: rx.local_addr().unwrap().port(), tcp: false, version: Version::V31, address: 4, screen: 0, on: true };
        let mut s = Sender::default();
        assert_eq!(send_dest(0, &d, &lamps(), &mut s).unwrap(), 16);
        let mut buf = [0u8; 64];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"\x84\x31CAM 1           ");
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..2], &[0x85, 0x32]);
        assert_eq!(n, 18);
    }

    /// v5 over TCP: DLE STX framed.
    #[test]
    fn tcp_v5_arrives() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let d = Dest { name: "REPLAY".into(), host: "127.0.0.1".into(), port, tcp: true, version: Version::V5, address: 0, screen: 2, on: true };
        let want = packets(&d, &lamps()).unwrap()[0].clone();
        let h = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = vec![0u8; want.len()];
            c.read_exact(&mut b).unwrap();
            assert_eq!(b, want);
        });
        let mut s = Sender::default();
        send_dest(0, &d, &lamps(), &mut s).unwrap();
        h.join().unwrap();
        assert_eq!(&packets(&d, &lamps()).unwrap()[0][..2], &[0xFE, 0x02]);
    }

    /// The lamps follow the mixer's tallies in the store; the IS-07 lamp tallies are set.
    #[test]
    fn lamps_follow_the_store() {
        wbs_tally::set("vmix/src/3/program", "t", "t", json!(true), "tap");
        wbs_tally::set("vmix/src/3/name", "t", "t", json!("JIB"), "tap");
        wbs_tally::set("vmix/src/4/preview", "t", "t", json!(true), "tap");
        let s = status();
        assert_eq!(s["lamps"][2]["colour"], "red");
        assert_eq!(s["lamps"][2]["name"], "JIB");
        assert_eq!(s["lamps"][3]["colour"], "green");
        assert_eq!(s["vmix"], true);
        tick(&mut Sender::default());
        assert_eq!(wbs_tally::value("tally/lamp/3/program"), Some(json!(true)));
        assert_eq!(wbs_tally::value("tally/lamp/4/colour"), Some(json!("green")));
    }
}
