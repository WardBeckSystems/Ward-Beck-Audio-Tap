// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! METERS AS sACN: every lamp of every bar meter is a DMX fixture, sent as sACN (ANSI E1.31) from the Tap.
//!
//! Why: the user (2026-12-19): "in the pod 22, I would like the ability to express this as SACN lighting", "so what
//! I want is the number of lights as fixtures", "Then each is a COLOUR", "AND THE DMX gets generated for all the VU
//! meters". Not a module of its own: a SACN key and a universe in SETTINGS ▸ METERS and on the POD-22's deep settings
//! (XTM.WBSps.ca/Meter-sACN/web).
//!
//! What it does, 44 times a second while SACN is on:
//! 1. lists the metered flows (levels.rs): the list in the settings, or every born audio flow of the home domain;
//! 2. reads the peak and RMS of each channel over the last tick, from the MXL rings, read-only;
//! 3. moves one bar for each channel with the POD-22's movement (bar.rs: POD-22, VU or PPM law);
//! 4. writes each segment as a fixture in its colour (scale.rs: the face's own scale and colours, checked against the
//!    face by a test), unlit lamps black or dimmed (patch.rs);
//! 5. sends each universe (wbs-sacn: 44 Hz limit, keep-alive, termination).
//!
//! The map: see patch.rs (STD RGB: 41 fixtures × 3 = 123 channels a bar, four bars a universe).
//!
//! API:
//! - GET  /api/meter-sacn  {settings…, running, sent, error, meters, map: {fixtures_per_bar, footprint, universes,
//!   bars: [{flow, label, ch, universe, address, last_address}], unpatched}}
//! - POST /api/meter-sacn  {enabled?, universe?, address?, mode?, scale?, law?, colours?, unlit?, level?, priority?,
//!   dest?, meters?, max_universes?, name?}: checked whole, then saved.
//! - GET  /api/meter-sacn/flows  {flows: [{flow, label, channels}]}: every born audio flow, to pick `meters` from.
//!
//! While SACN is on, the universes in use are announced every ten seconds (E1.31 universe discovery).

mod bar;
mod levels;
mod patch;
mod plugin;
mod scale;
mod settings;

pub use bar::Law;
pub use patch::{patch as make_patch, Meter, Mode, Patch};
pub use plugin::plug;
pub use scale::Scale;
pub use settings::Settings;

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The highest data universe (re-export for the patch).
pub(crate) const UNIVERSE_MAX: u16 = wbs_sacn::UNIVERSE_MAXIMUM;
/// The tick: 44 Hz, the sACN limit for one universe.
const TICK: Duration = wbs_sacn::MINIMUM_INTERVAL;
/// How often the list of flows is read again.
const RESCAN: Duration = Duration::from_secs(2);

/// What the send thread reports.
#[derive(Default)]
struct Status {
    running: bool,
    error: String,
    meters: usize,
    map: Value,
}

fn settings() -> &'static Mutex<Settings> {
    static S: OnceLock<Mutex<Settings>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(if cfg!(test) { Settings::default() } else { settings::load() }))
}
fn lock() -> MutexGuard<'static, Settings> {
    settings().lock().unwrap_or_else(|e| e.into_inner())
}
fn status() -> MutexGuard<'static, Status> {
    static S: OnceLock<Mutex<Status>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
/// One more at each change of the settings: the thread builds its patch again.
static REV: AtomicU64 = AtomicU64::new(1);
/// The packets sent.
static SENT: AtomicU64 = AtomicU64::new(0);
/// The packets a second over the last second.
static RATE: AtomicU64 = AtomicU64::new(0);
/// What it does, in one line: the catalogue (/api/plugins), the start-up check and GET say it.
pub const DOES: &str = "METERS AS sACN: every lamp of every bar meter a DMX fixture in its colour, sent as ANSI E1.31 (UDP 5568)";
static STARTED: AtomicBool = AtomicBool::new(false);

/// Gives GET /api/meter-sacn.
pub fn get() -> Value {
    let mut v = lock().json();
    let st = status();
    if let Some(m) = v.as_object_mut() {
        m.insert("running".into(), json!(st.running));
        m.insert("does".into(), json!(DOES));
        // the install profile: why nothing may be sent now (listen / local), or null
        m.insert("refused".into(), json!(wbs_common::profile::refuse_transmit()));
        m.insert("sent".into(), json!(SENT.load(Ordering::Relaxed)));
        m.insert("packets_per_s".into(), json!(RATE.load(Ordering::Relaxed)));
        m.insert("error".into(), json!(st.error));
        m.insert("metered".into(), json!(st.meters));
        m.insert("map".into(), if st.map.is_null() { json!({"universes": [], "bars": [], "unpatched": []}) } else { st.map.clone() });
        m.insert("modes".into(), json!(Mode::NAMES));
        m.insert("scales".into(), json!(Scale::NAMES));
        m.insert("laws".into(), json!(Law::NAMES));
        m.insert("colour_sets".into(), json!(settings::COLOURS));
    }
    v
}

/// Gives GET /api/meter-sacn/flows: what `meters` can name. Why apart from GET: it reads the flow folders, so it is
/// asked for only while a face picks.
pub fn flows() -> Value {
    let flows: Vec<Value> = levels::Reader.flows().iter().map(|meter| json!({"flow": meter.flow, "label": meter.label, "channels": meter.channels})).collect();
    json!({ "flows": flows })
}

/// Applies POST /api/meter-sacn, saves, and gives the new GET.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    {
        let mut s = lock();
        s.apply(d)?;
        if !cfg!(test) {
            settings::save(&s);
        }
    }
    REV.fetch_add(1, Ordering::AcqRel);
    Ok(get())
}

/// Starts the send thread (idle while SACN is off). A second call does nothing.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    wbs_plugin::spawn_named("meter-sacn", run);
}

/// The send thread.
fn run() {
    let reader = levels::Reader;
    let mut sender: Option<wbs_sacn::Sender> = None;
    let mut rig: Option<patch::Rig> = None;
    let (mut rev, mut scanned, mut last) = (0u64, Instant::now() - RESCAN, Instant::now());
    let mut prev_unis: Vec<u16> = Vec::new();
    // the slot of each bar, kept over restarts (patch.rs)
    let mut kept = settings::Places::load();
    let (mut rate_at, mut rate_from) = (Instant::now(), 0u64);
    loop {
        let s = lock().clone();
        let refused = wbs_common::profile::refuse_transmit();
        if !s.enabled || refused.is_some() {
            if let Some(mut tx) = sender.take() {
                tx.terminate_all();
                wbs_log::info("meter-sacn", "SACN off: the streams are terminated");
            }
            rig = None;
            prev_unis.clear();
            *status() = Status { error: refused.filter(|_| s.enabled).map(|r| format!("refused: {r}")).unwrap_or_default(), ..Status::default() };
            RATE.store(0, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let now = Instant::now();
        let r = REV.load(Ordering::Acquire);
        // the sender: made at SACN on, its destination and priority follow the settings
        let dest = wbs_sacn::Destination::parse(&s.dest).unwrap_or(wbs_sacn::Destination::Multicast);
        if sender.is_none() {
            let cid = wbs_sacn::Cid::parse(&s.cid).unwrap_or_else(wbs_sacn::Cid::random);
            match wbs_sacn::Sender::new(cid, &s.name, dest) {
                Ok(tx) => {
                    wbs_log::info("meter-sacn", &format!("SACN on: universe {} …, {:?}", s.universe, dest));
                    sender = Some(tx);
                }
                Err(e) => {
                    status().error = format!("socket: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let tx = sender.as_mut().expect("made");
        tx.set_destination(dest);
        tx.set_priority(s.priority);
        tx.set_name(&s.name);
        // the patch: again after a change of the settings, and each RESCAN for flows that came or went
        if r != rev || now.duration_since(scanned) >= RESCAN || rig.is_none() {
            let meters = reader.meters(&s.meters);
            let before = kept.clone();
            if kept.meters != s.meters {
                kept = settings::Places { meters: s.meters.clone(), places: Vec::new() };
            }
            let p = patch::patch_kept(&meters, s.scale, s.mode, s.universe, s.address, s.max_universes, &mut kept.places);
            if kept != before {
                kept.save();
            }
            if rig.as_ref().map(|g| g.patch != p).unwrap_or(true) {
                for u in prev_unis.iter().filter(|u| !p.universes.contains(u)) {
                    let _ = tx.terminate(*u);
                }
                prev_unis = p.universes.clone();
                let mut st = status();
                st.map = p.json();
                st.meters = meters.len();
                rig = Some(patch::Rig::new(p));
            }
            rev = r;
            scanned = now;
        }
        let rig_ref = rig.as_mut().expect("made");
        let dt = now.duration_since(last).as_secs_f64();
        last = now;
        // the levels of each metered flow, once a tick
        let mut lv: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
        for b in &rig_ref.patch.bars {
            if !lv.contains_key(&b.flow) {
                lv.insert(b.flow.clone(), reader.levels(&b.flow, TICK.as_secs_f64().max(dt)));
            }
        }
        let look = patch::Look {
            mode: s.mode, scale: s.scale, mxl: s.colours == "MXL", unlit: s.unlit / 100.0, level: s.level / 100.0,
        };
        let get_lv = |f: &str, ch: usize| lv.get(f).and_then(|l| l.get(ch).copied()).unwrap_or((f64::NEG_INFINITY, f64::NEG_INFINITY));
        let frames = rig_ref.frame(&look, s.law, dt, &get_lv);
        let mut err = String::new();
        for (u, dmx) in &frames {
            if let Err(e) = tx.offer(*u, dmx, now) {
                err = format!("universe {u}: {e}");
            }
        }
        if let Err(e) = tx.announce(now) {
            err = format!("universe discovery: {e}");
        }
        SENT.store(tx.sent, Ordering::Relaxed);
        if now.duration_since(rate_at) >= Duration::from_secs(1) {
            let secs = now.duration_since(rate_at).as_secs_f64();
            RATE.store((tx.sent.saturating_sub(rate_from) as f64 / secs).round() as u64, Ordering::Relaxed);
            (rate_at, rate_from) = (now, tx.sent);
        }
        {
            let mut st = status();
            st.running = true;
            st.error = err;
        }
        let spent = now.elapsed();
        std::thread::sleep(TICK.saturating_sub(spent).max(Duration::from_millis(2)));
    }
}

/// Gives the plugin's one device: the sACN source, with the flows it reads.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock().clone();
    let st = status();
    let reads: Vec<String> = st.map["bars"].as_array().into_iter().flatten().filter_map(|b| b["flow"].as_str().map(String::from)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    vec![wbs_plugin::Device {
        id: "meter-sacn".into(),
        label: "METERS · sACN".into(),
        kind: "sacn-source".into(),
        on: s.enabled && st.running,
        reads,
        endpoints: vec!["/api/meter-sacn".into()],
        extra: json!({
            "does": DOES, "enabled": s.enabled, "universes": st.map["universes"], "fixtures_per_bar": st.map["fixtures_per_bar"],
            "packets_per_s": RATE.load(Ordering::Relaxed), "dest": if s.dest.is_empty() { "multicast 239.255.x.y:5568" } else { &s.dest },
            "priority": s.priority, "cid": s.cid,
        }),
        ..Default::default()
    }]
}

/// Gives the start-up check line: what it does and its state. Why: the host shows one line for each plugin.
pub fn check_line() -> String {
    let s = lock().clone();
    if s.enabled {
        format!("\u{2714} {DOES}: ON from universe {} ({}, {} {}).", s.universe, if s.dest.is_empty() { "multicast" } else { &s.dest }, s.scale.name(), s.mode.name())
    } else {
        format!("\u{2714} {DOES}: OFF (the SACN DMX OUTPUT key).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GET is OFF with an empty map before anyone turns it on; POST checks and answers the new state.
    #[test]
    fn get_and_post() {
        let v = get();
        assert_eq!(v["enabled"], false);
        assert_eq!(v["map"]["bars"].as_array().unwrap().len(), 0);
        let r = post(json!({"universe": 9, "mode": "DIMMER"}).as_object().unwrap()).unwrap();
        assert_eq!((r["universe"].as_u64(), r["mode"].as_str()), (Some(9), Some("DIMMER")));
        assert!(post(json!({"mode": "LASER"}).as_object().unwrap()).is_err());
        assert_eq!(get()["mode"], "DIMMER");
    }

    /// The whole path on the wire: a stereo meter at 0 VU patched from universe 3, rendered and sent to a receiver
    /// on 127.0.0.1 at a random port (never the multicast group); the 0 VU fixture of the right bar arrives red.
    #[test]
    fn a_meter_arrives_over_sacn() {
        let rx = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = rx.local_addr().unwrap().port();
        let mut tx = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "WBS METERS", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        let p = patch::patch(&[Meter { flow: "pgm".into(), label: "PGM".into(), channels: 2 }], Scale::Std, Mode::Rgb, 3, 1, 64);
        let mut rig = patch::Rig::new(p);
        let look = patch::Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let mut fr = Vec::new();
        for _ in 0..44 {
            fr = rig.frame(&look, Law::Pod22, 1.0 / 44.0, &|_, _| (-17.9, -17.9));
        }
        tx.offer(fr[0].0, &fr[0].1, Instant::now()).unwrap();
        let mut b = [0u8; 700];
        let n = rx.recv(&mut b).unwrap();
        let got = wbs_sacn::parse(&b[..n]).unwrap();
        assert_eq!(got.universe, 3);
        let right_0vu = 123 + 25 * 3; // the right bar at address 124, fixture 26 (0 VU)
        assert_eq!(&got.slots[right_0vu..right_0vu + 3], &[0xef, 0x44, 0x44]);
        assert_eq!(&got.slots[right_0vu + 3..right_0vu + 6], &[0, 0, 0], "+1 unlit");
    }
}
