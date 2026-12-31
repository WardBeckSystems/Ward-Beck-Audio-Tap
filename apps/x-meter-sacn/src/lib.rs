// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! METERS AS sACN: every lamp of every bar meter is a DMX (Digital Multiplex lighting control) fixture, sent as sACN (ANSI (American National Standards Institute) E1.31) from the Tap.
//!
//! Why: the user (2026-12-19): "in the pod 22, I would like the ability to express this as SACN lighting", "so what
//! I want is the number of lights as fixtures", "Then each is a COLOUR", "AND THE DMX gets generated for all the VU (Volume Unit)
//! meters". Not a module of its own: a SACN (Streaming Architecture for Control Networks) key and a universe in SETTINGS ▸ METERS and on the POD-22's deep settings
//! (XTM.WBSps.ca/Meter-sACN/web).
//!
//! What it does, 44 times a second while SACN is on:
//! 1. lists the metered flows (levels.rs): the list in the settings; with no list the default set (the console's buses
//!    and the router's outputs), or with `every_flow` every born audio flow of the home domain;
//! 2. reads the peak and RMS (Root Mean Square) of each channel over the last tick, from the MXL (Media eXchange Layer) rings, read-only;
//! 3. moves one bar for each channel with the POD-22's movement (bar.rs: POD-22, VU or PPM (Peak Programme Meter) law);
//! 4. writes each segment as a fixture in its colour (scale.rs: the face's own scale and colours, checked against the
//!    face by a test), unlit lamps black or dimmed (patch.rs);
//! 5. sends each universe (wbs-sacn: 44 hertz limit, keep-alive, termination).
//!
//! The map: see patch.rs (`STD` `RGB`: 41 fixtures × 3 = 123 channels a bar, four bars a universe).
//!
//! API (Application Programming Interface):
//! - GET  /api/meter-sacn  {settings…, running, sent, error, meters, map: {fixtures_per_bar, footprint, universes,
//!   bars: [{flow, label, `ch`, universe, address, last_address}], unpatched}}
//! - POST /api/meter-sacn  {enabled?, universe?, address?, mode?, scale?, law?, colours?, unlit?, level?, priority?,
//!   `dest?`, interface?, meters?, every_flow?, max_universes?, name?, readdress?}: checked whole, then saved.
//!   `readdress: true` forgets the remembered bar places: the bars are laid out afresh, in the order of the meters. `interface` is the network
//!   interface of the multicast packets, by name or IPv4 (Internet Protocol version 4) address ("" = the system
//!   picks); GET lists what there is in `interfaces`.
//! - GET  /api/meter-sacn/flows  {flows: [{flow, label, channels}]}: every born audio flow, to pick `meters` from.
//!
//! A universe that LIGHTING sends is never written (wbs-sacn claims); `error` says which bars wait for it.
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
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The highest data universe (re-export for the patch).
pub(crate) const UNIVERSE_MAXIMUM: u16 = wbs_sacn::UNIVERSE_MAXIMUM;
/// The tick: 44 hertz, the sACN limit for one universe.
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
    static SETTINGS: OnceLock<Mutex<Settings>> = OnceLock::new();
    SETTINGS.get_or_init(|| Mutex::new(if cfg!(test) { Settings::default() } else { settings::load() }))
}
fn lock() -> MutexGuard<'static, Settings> {
    settings().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
fn status() -> MutexGuard<'static, Status> {
    static STATUS: OnceLock<Mutex<Status>> = OnceLock::new();
    STATUS.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// One more at each change of the settings: the thread builds its patch again.
static REV: AtomicU64 = AtomicU64::new(1);
/// Set by POST `readdress`: the thread forgets the bar places.
static READDRESS: AtomicBool = AtomicBool::new(false);
/// The name under which LIGHTING claims its universes.
const LIGHTING_SOURCE: &str = "lighting";
/// The packets sent.
static SENT: AtomicU64 = AtomicU64::new(0);
/// The packets a second over the last second.
static RATE: AtomicU64 = AtomicU64::new(0);
/// What it does, in one line: the catalogue (/api/plugins), the start-up check and GET say it.
pub const DOES: &str = "METERS AS sACN: every lamp of every bar meter a DMX fixture in its colour, sent as ANSI E1.31 (UDP 5568)";
static STARTED: AtomicBool = AtomicBool::new(false);

/// Gives GET /api/meter-sacn.
pub fn get() -> Value {
    let mut reply = lock().json();
    let status = status();
    if let Some(object) = reply.as_object_mut() {
        object.insert("running".into(), json!(status.running));
        object.insert("does".into(), json!(DOES));
        // the install profile: why nothing may be sent now (listen / local), or null
        object.insert("refused".into(), json!(wbs_common::profile::refuse_transmit()));
        object.insert("sent".into(), json!(SENT.load(Ordering::Relaxed)));
        object.insert("packets_per_s".into(), json!(RATE.load(Ordering::Relaxed)));
        object.insert("error".into(), json!(status.error));
        object.insert("metered".into(), json!(status.meters));
        object.insert("map".into(), if status.map.is_null() { json!({"universes": [], "bars": [], "unpatched": []}) } else { status.map.clone() });
        object.insert("modes".into(), json!(Mode::NAMES));
        object.insert("scales".into(), json!(Scale::NAMES));
        object.insert("laws".into(), json!(Law::NAMES));
        object.insert("colour_sets".into(), json!(settings::COLOURS));
        let interfaces: Vec<Value> = wbs_sys::version_4_interfaces().into_iter().map(|(name, address)| json!({"name": name, "address": address.to_string()})).collect();
        object.insert("interfaces".into(), json!(interfaces));
    }
    reply
}

/// Gives GET /api/meter-sacn/flows: what `meters` can name. Why apart from GET: it reads the flow folders, so it is
/// asked for only while a face picks.
pub fn flows() -> Value {
    let flows: Vec<Value> = levels::Reader::default().flows().iter().map(|meter| json!({"flow": meter.flow, "label": meter.label, "channels": meter.channels})).collect();
    json!({ "flows": flows })
}

/// Applies POST /api/meter-sacn, saves, and gives the new GET.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let readdress = match fields.get("readdress") {
        None => false,
        Some(value) => value.as_bool().ok_or("readdress: true or false")?,
    };
    {
        let mut settings = lock();
        settings.apply(fields)?;
        if !cfg!(test) {
            settings::save(&settings);
        }
    }
    if readdress {
        READDRESS.store(true, Ordering::Release);
    }
    REV.fetch_add(1, Ordering::AcqRel);
    Ok(get())
}

/// Starts the send thread (idle while SACN is off). A second call does nothing.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    // held until the streams are terminated: the exit waits (Ward-Beck-Audio-Tap#120)
    let hold = wbs_common::exit_hold::hold_exit();
    wbs_plugin::spawn_named("meter-sacn", move || {
        run();
        drop(hold);
    });
}

/// The send thread. It returns when the Tap stops, with its streams terminated.
fn run() {
    let mut reader = levels::Reader::default();
    let mut sender: Option<wbs_sacn::Sender> = None;
    let mut rig: Option<patch::Rig> = None;
    let (mut revision, mut scanned, mut last) = (0u64, Instant::now() - RESCAN, Instant::now());
    let mut previous_universes: Vec<u16> = Vec::new();
    let mut chosen_interface = wbs_sys::ChosenInterface::default();
    // the slot of each bar, kept over restarts (patch.rs)
    let mut kept = settings::Places::load();
    let (mut rate_at, mut rate_from) = (Instant::now(), 0u64);
    // where the other sources of the Tap say which universes they send
    let claims = wbs_log::log_path().parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    let mut reserved = BTreeSet::new();
    // what the patch could not do, shown in `error`
    let mut notice = String::new();
    while !wbs_common::is_shutting_down() {
        let current = lock().clone();
        if READDRESS.swap(false, Ordering::AcqRel) {
            kept = settings::Places::default();
            kept.save();
            // the movement stays; only the addresses are new
            scanned = Instant::now() - RESCAN;
        }
        let refused = wbs_common::profile::refuse_transmit();
        if !current.enabled || refused.is_some() {
            if let Some(mut transmitter) = sender.take() {
                transmitter.terminate_all();
                wbs_log::information("meter-sacn", "SACN off: the streams are terminated");
            }
            rig = None;
            previous_universes.clear();
            *status() = Status { error: refused.filter(|_| current.enabled).map(|reason| format!("refused: {reason}")).unwrap_or_default(), ..Status::default() };
            RATE.store(0, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let now = Instant::now();
        let latest_revision = REV.load(Ordering::Acquire);
        // the sender: made at SACN on, its destination and priority follow the settings
        // a saved destination or interface that cannot be used sends nothing and says why: it never becomes multicast,
        // and multicast never goes out on another interface
        let wanted = wbs_sacn::Destination::parse(&current.destination).and_then(|destination| {
            let interface = match destination {
                wbs_sacn::Destination::Multicast => chosen_interface.address(&current.interface, now)?,
                wbs_sacn::Destination::Unicast(_) => None,
            };
            Ok((destination, interface))
        });
        let (destination, interface) = match wanted {
            Ok(wanted) => wanted,
            Err(error) => {
                if let Some(mut transmitter) = sender.take() {
                    transmitter.terminate_all();
                }
                rig = None;
                previous_universes.clear();
                *status() = Status { error, ..Status::default() };
                RATE.store(0, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
        };
        if sender.is_none() {
            let cid = wbs_sacn::Cid::parse(&current.cid).unwrap_or_else(wbs_sacn::Cid::random);
            match wbs_sacn::Sender::new(cid, &current.name, destination) {
                Ok(transmitter) => {
                    wbs_log::information("meter-sacn", &format!("SACN on: universe {} …, {:?}, interface {}", current.universe, destination, if current.interface.is_empty() { "system" } else { &current.interface }));
                    sender = Some(transmitter);
                }
                Err(error) => {
                    status().error = format!("socket: {error}");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let transmitter = sender.as_mut().expect("made");
        transmitter.set_destination(destination);
        if let Err(error) = transmitter.set_interface(interface) {
            // dropped, so that nothing leaves on another interface
            sender = None;
            rig = None;
            previous_universes.clear();
            *status() = Status { error: format!("interface {}: {error}", current.interface), ..Status::default() };
            RATE.store(0, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        transmitter.set_priority(current.priority);
        transmitter.set_name(&current.name);
        // the patch: again after a change of the settings or of another source's universes, and each RESCAN for flows
        // that came or went
        let claimed = wbs_sacn::claimed(&claims, LIGHTING_SOURCE);
        if latest_revision != revision || claimed != reserved || now.duration_since(scanned) >= RESCAN || rig.is_none() {
            reserved = claimed;
            let meters = reader.meters(&current.meters, current.every_flow);
            let before = kept.clone();
            let mut new_patch = patch::patch_kept(&meters, current.scale, current.mode, current.universe, current.address, current.maximum_universes, &mut kept.places);
            new_patch.withhold(&reserved);
            if kept != before {
                kept.save();
            }
            notice = notice_of(&new_patch, meters.is_empty() && current.meters.is_empty() && !current.every_flow);
            if rig.as_ref().map(|old_rig| old_rig.patch != new_patch).unwrap_or(true) {
                for universe in previous_universes.iter().filter(|universe| !new_patch.universes.contains(universe)) {
                    let _ = transmitter.terminate(*universe);
                }
                previous_universes = new_patch.universes.clone();
                let mut st = status();
                st.map = new_patch.json();
                st.meters = meters.len();
                rig = Some(patch::Rig::following(new_patch, rig.take()));
            }
            revision = latest_revision;
            scanned = now;
        }
        let active_rig = rig.as_mut().expect("made");
        let delta_seconds = now.duration_since(last).as_secs_f64();
        last = now;
        // the levels of each metered flow, once a tick
        let mut levels_of_flows: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
        for bar in &active_rig.patch.bars {
            if !levels_of_flows.contains_key(&bar.flow) {
                levels_of_flows.insert(bar.flow.clone(), reader.levels(&bar.flow, TICK.as_secs_f64().max(delta_seconds)));
            }
        }
        let look = patch::Look {
            mode: current.mode, scale: current.scale, mxl: current.colours == "MXL", unlit: current.unlit / 100.0, level: current.level / 100.0,
        };
        let get_levels = |flow: &str, channel: usize| levels_of_flows.get(flow).and_then(|channels| channels.get(channel).copied()).unwrap_or((f64::NEG_INFINITY, f64::NEG_INFINITY));
        let frames = active_rig.frame(&look, current.law, delta_seconds, &get_levels);
        let mut error_text = notice.clone();
        for (universe, dmx) in &frames {
            if let Err(error) = transmitter.offer(*universe, dmx, now) {
                error_text = format!("universe {universe}: {error}");
            }
        }
        if let Err(error) = transmitter.announce(now) {
            error_text = format!("universe discovery: {error}");
        }
        SENT.store(transmitter.sent, Ordering::Relaxed);
        if now.duration_since(rate_at) >= Duration::from_secs(1) {
            let seconds = now.duration_since(rate_at).as_secs_f64();
            RATE.store((transmitter.sent.saturating_sub(rate_from) as f64 / seconds).round() as u64, Ordering::Relaxed);
            (rate_at, rate_from) = (now, transmitter.sent);
        }
        {
            let mut st = status();
            st.running = true;
            st.error = error_text;
        }
        let spent = now.elapsed();
        std::thread::sleep(TICK.saturating_sub(spent).max(Duration::from_millis(2)));
    }
    if let Some(mut transmitter) = sender {
        transmitter.terminate_all();
        wbs_log::information("meter-sacn", "the Tap stops: the streams are terminated");
    }
}

/// Gives what the patch could not do, for `error`: withheld universes, or a default set with nothing born in it.
fn notice_of(patched: &patch::Patch, default_set_is_empty: bool) -> String {
    if let (Some(first), Some(last)) = (patched.withheld.first(), patched.withheld.last()) {
        let range = if first == last { format!("universe {first}") } else { format!("universes {first} … {last}") };
        return format!("{range}: LIGHTING sends there, so no meter does; move the meters' universe or lower the limit");
    }
    if default_set_is_empty {
        return "no console bus or router output is born: pick meters, or send every flow".into();
    }
    String::new()
}

/// Gives the plugin's one device: the sACN source, with the flows it reads.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let current = lock().clone();
    let st = status();
    let reads: Vec<String> = st.map["bars"].as_array().into_iter().flatten().filter_map(|bar| bar["flow"].as_str().map(String::from)).collect::<BTreeSet<_>>().into_iter().collect();
    vec![wbs_plugin::Device {
        id: "meter-sacn".into(),
        label: "METERS · sACN".into(),
        kind: "sacn-source".into(),
        on: current.enabled && st.running,
        reads,
        endpoints: vec!["/api/meter-sacn".into()],
        extra: json!({
            "does": DOES, "enabled": current.enabled, "universes": st.map["universes"], "fixtures_per_bar": st.map["fixtures_per_bar"],
            "packets_per_s": RATE.load(Ordering::Relaxed), "dest": if current.destination.is_empty() { "multicast 239.255.x.y:5568" } else { &current.destination },
            "priority": current.priority, "cid": current.cid, "interface": if current.interface.is_empty() { "system" } else { &current.interface },
        }),
        ..Default::default()
    }]
}

/// Gives the start-up check line: what it does and its state. Why: the host shows one line for each plugin.
pub fn check_line() -> String {
    let current = lock().clone();
    if current.enabled {
        format!("\u{2714} {DOES}: ON from universe {} ({}, {} {}).", current.universe, if current.destination.is_empty() { "multicast" } else { &current.destination }, current.scale.name(), current.mode.name())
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
        let reply = get();
        assert_eq!(reply["enabled"], false);
        assert_eq!(reply["map"]["bars"].as_array().unwrap().len(), 0);
        let answer = post(json!({"universe": 9, "mode": "DIMMER"}).as_object().unwrap()).unwrap();
        assert_eq!((answer["universe"].as_u64(), answer["mode"].as_str()), (Some(9), Some("DIMMER")));
        assert!(post(json!({"mode": "LASER"}).as_object().unwrap()).is_err());
        assert_eq!(get()["mode"], "DIMMER");
    }

    /// The notice names the withheld universes, or says that the default set is empty.
    #[test]
    fn notices() {
        let mut patched = patch::patch(&[Meter { flow: "a".into(), label: "A".into(), channels: 8 }], Scale::Std, Mode::Rgb, 101, 1, 64);
        assert_eq!(notice_of(&patched, false), "");
        assert!(notice_of(&patched, true).contains("send every flow"));
        patched.withhold(&BTreeSet::from([101, 102]));
        assert!(notice_of(&patched, false).starts_with("universes 101 … 102: LIGHTING"));
        assert_eq!(patched.bars.len(), 0);
    }

    /// A writer that stops: its bar is all black on the DMX within eight seconds (the stall, then the POD-22's fall).
    #[test]
    fn a_stopped_writer_goes_dark() {
        let mut reader = levels::Reader::default();
        let mut rig = patch::Rig::new(patch::patch(&[Meter { flow: "pgm".into(), label: "PGM".into(), channels: 1 }], Scale::Std, Mode::Rgb, 1, 1, 64));
        let look = patch::Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let start = Instant::now();
        let mut frame_at = |tick: u32, marker: u64| {
            let live = reader.writer_is_live("pgm", marker, start + TICK * tick);
            let levels = if live { (-17.9, -17.9) } else { (f64::NEG_INFINITY, f64::NEG_INFINITY) };
            rig.frame(&look, Law::Pod22, TICK.as_secs_f64(), &|_, _| levels)[0].1
        };
        let dark = |frame: &[u8; 512]| frame.iter().all(|byte| *byte == 0);
        // one second of writing: the marker moves every tick
        let mut frame = [0u8; 512];
        for tick in 0..44 {
            frame = frame_at(tick, u64::from(tick));
        }
        assert!(!dark(&frame), "lit while it writes");
        let black_after = (44..44 * 10).find(|tick| dark(&frame_at(*tick, 43))).expect("black") - 43;
        let seconds = f64::from(black_after) * TICK.as_secs_f64();
        assert!((0.5..=8.0).contains(&seconds), "black after {seconds} s");
        assert!(!dark(&frame_at(44 * 10, 44)), "it writes again");
    }

    /// The whole path on the wire: a stereo meter at 0 VU patched from universe 3, rendered and sent to a receiver
    /// on 127.0.0.1 at a random port (never the multicast group); the 0 VU fixture of the right bar arrives red.
    #[test]
    fn a_meter_arrives_over_sacn() {
        let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let mut transmitter = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "WBS METERS", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        let new_patch = patch::patch(&[Meter { flow: "pgm".into(), label: "PGM".into(), channels: 2 }], Scale::Std, Mode::Rgb, 3, 1, 64);
        let mut rig = patch::Rig::new(new_patch);
        let look = patch::Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let mut frames = Vec::new();
        for _ in 0..44 {
            frames = rig.frame(&look, Law::Pod22, 1.0 / 44.0, &|_, _| (-17.9, -17.9));
        }
        transmitter.offer(frames[0].0, &frames[0].1, Instant::now()).unwrap();
        let mut buffer = [0u8; 700];
        let length = receiver.recv(&mut buffer).unwrap();
        let got = wbs_sacn::parse(&buffer[..length]).unwrap();
        assert_eq!(got.universe, 3);
        let right_0vu = 123 + 25 * 3; // the right bar at address 124, fixture 26 (0 VU)
        assert_eq!(&got.slots[right_0vu..right_0vu + 3], &[0xef, 0x44, 0x44]);
        assert_eq!(&got.slots[right_0vu + 3..right_0vu + 6], &[0, 0, 0], "+1 unlit");
    }
}
