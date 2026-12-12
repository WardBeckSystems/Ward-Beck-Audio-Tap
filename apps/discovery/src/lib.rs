// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Discovery: the flow discovery engine, in three columns.
//!
//!   wild     sources in the wild: every stream heard on the network. SAP (its own
//!            listener on 239.255.255.255:9875, the raw SDP kept), RAVENNA sessions
//!            (Bonjour _ravenna_session._sub._rtsp._tcp, SDP by RTSP DESCRIBE), and the
//!            devices that announce no stream themselves (NMOS nodes _nmos-node._tcp,
//!            Dante _netaudio-arc._udp). Nothing is made up: only what answered.
//!   mine     the transmitters this Tap makes (apps/aes67, native and ipMXL-67-30-gst):
//!            interpreted, never listed as wild.
//!   wrapped  pseudo devices: a wild stream, a pasted SDP or an RTSP URL, homogenized
//!            (one SDP form, in the line order Dante accepts) and announced again on SAP
//!            and / or RAVENNA (Bonjour + this module's RTSP responder, :9011,
//!            WBS_DISCOVERY_RTSP_PORT), the way ALC NetworX's RAVENNA-2-SAP converter
//!            does. Kept in discovery.json beside the log.
//!
//!   doubles  a wrapped stream is never announced on a side where the same stream (group:port)
//!            or the same name is already announced by someone else: it would be a double, and
//!            on Bonjour a second record of a device's own name makes the device's record lose
//!            its name. → is offered only for a stream missing from the other side; a wrapped
//!            stream that turns out to be a double is withdrawn and says why. Saved wraps wait
//!            35 s after start (a SAP round) before they are announced again.
//!   nmos     a wrapped stream can also go on NMOS: a read-only IS-04 node (v1.3) with a source,
//!            flow and sender per stream and their IS-05 transport files, on :9012 on every
//!            interface (WBS_NMOS_PORT; the Tap's own API stays on loopback), advertised as
//!            _nmos-node._tcp while any stream is on it (nmos.rs).
//!   auto     {"sap": every RAVENNA session also on SAP, "ravenna": every SAP session also
//!            on RAVENNA, "local": a new wrapped stream on both}. A RAVENNA session waits
//!            35 s ("W") before it is put on SAP, in case its device announces it there
//!            itself; a stream already announced on the other side is never doubled.
//!   events   the last 200 announcements in and out, newest last (RAV2SAP's message area).
//!
//! GET  /api/discovery            {wild, mine, wrapped, auto, rtsp_port, events}
//! GET  /api/discovery/export     the wrapped SDPs as a .r2s list ("### ### ###" between)
//! POST /api/discovery  {"wrap": {"from": <wild key>} | {"sdp": text} | {"rtsp": url},
//!                       "name"?, "sap"?, "ravenna"?, "nmos"?}       make a pseudo device
//!                      {"id", "sap"?, "ravenna"?, "nmos"?, "name"?, "sdp"?, "remove"?}   change one
//!                      {"auto": {"sap"?, "ravenna"?, "local"?}}
//!                      {"import": .r2s text}               wrapped streams from a list
//! It announces only when the install profile lets it (wbs_common::profile: listen and local announce nothing) and not
//! under WBS_DRY_RUN=1; WBS_DISCOVERY_LIVE=1 announces anyway. It always listens, and what it hears of itself (its own
//! SAP sessions, its own RAVENNA and NMOS records) is kept out of the wild list and lights the UPSTREAM lamp
//! (wbs_common::profile::heard_self): the network carried its announcement there and back.

pub mod nmos;
pub mod plugin;
/// the SDP helpers, a utility since DISTRIBUTION writes SDPs too
pub use wbs_sdp as sdp;
pub use plugin::plug;

use mdns_sd::{DaemonEvent, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde_json::{json, Map, Value};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use wbs_common::now_f64;
use wbs_plugin::services;

const SAP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 255);
const SAP_PORT: u16 = 9875;
const SAP_INTERVAL: f64 = 30.0;
/// A SAP session not heard for this long is gone (RFC 2974: 10 announcement intervals).
const SAP_TIMEOUT: f64 = 300.0;
/// How long a new RAVENNA session waits before AUTO puts it on SAP ("W").
pub const SAP_WAIT: f64 = 35.0;
const RAVENNA: &str = "_ravenna_session._sub._rtsp._tcp.local.";
const NMOS: &str = "_nmos-node._tcp.local.";
const DANTE: &str = "_netaudio-arc._udp.local.";
const EVENTS: usize = 200;

pub fn rtsp_port() -> u16 {
    std::env::var("WBS_DISCOVERY_RTSP_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9011)
}

fn aes67_rtsp_port() -> u16 {
    std::env::var("WBS_AES67_RTSP_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9010)
}

/// Listen (passive) but announce nothing: the install profile says so, or WBS_DRY_RUN=1; WBS_DISCOVERY_LIVE=1 announces
/// anyway (wbs_common::profile::announce_with).
fn quiet() -> bool {
    !wbs_common::profile::announce_with(Some("WBS_DISCOVERY_LIVE"))
}

/// Set while the goodbyes go out (the profile turned announcing off): the SAP deletions pass the quiet gate once.
static GOODBYE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The install profile changed: announcing turned off sends the goodbyes (SAP deletions, Bonjour records withdrawn,
/// the NMOS node leaves its registry) and then stays quiet; turned on, the announcer puts everything back.
pub fn profile_changed(old: &wbs_common::profile::Gates, new: &wbs_common::profile::Gates) {
    let escape = std::env::var("WBS_DISCOVERY_LIVE").map(|v| v.trim() == "1").unwrap_or(false);
    let was = wbs_common::profile::announce_rule(old.announce, wbs_common::dry_run(), escape);
    let now = wbs_common::profile::announce_rule(new.announce, wbs_common::dry_run(), escape);
    if was && !now {
        GOODBYE.store(true, std::sync::atomic::Ordering::SeqCst);
        let gone = stop_all();
        GOODBYE.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut st = state();
        event(&mut st, format!("Announcing off (profile {}): goodbye to {} announcement(s)", wbs_common::profile::current().name(), gone.len()));
    } else if !was && now {
        let mut st = state();
        event(&mut st, format!("Announcing on (profile {})", wbs_common::profile::current().name()));
        for i in 0..st.wrapped.len() {
            reconcile(&mut st, i);
        }
        drop(st);
        nmos::serving();
    }
}

/// A source in the wild.
#[derive(Clone, Debug)]
pub struct Wild {
    /// "sap:<origin>#<hash>", "ravenna:<fullname>", "nmos:<fullname>", "dante:<fullname>"
    pub key: String,
    pub protocol: &'static str,
    pub name: String,
    pub origin_ip: String,
    pub port: Option<u16>,
    pub sdp: Option<String>,
    pub rtsp: Option<String>,
    pub first_seen: f64,
    pub last_seen: f64,
    pub error: Option<String>,
}

impl Wild {
    /// "239.1.2.3:5004" of its stream, if it has one.
    pub fn stream(&self) -> Option<String> {
        let f = sdp::facts(self.sdp.as_deref()?);
        Some(format!("{}:{}", f.group?, f.port?))
    }

    fn json(&self, now: f64, wrapped: &[Wrapped], wild: &[Wild]) -> Value {
        let f = self.sdp.as_deref().map(sdp::facts).unwrap_or_default();
        let by = wrapped.iter().find(|w| w.from == self.key);
        json!({
            "key": self.key,
            "protocol": self.protocol,
            "name": self.name,
            "origin_ip": self.origin_ip,
            "multicast_ip": f.group,
            "port": f.port,
            "encoding": f.encoding,
            "sample_rate": f.sample_rate,
            "channels": f.channels,
            "ptime": f.ptime,
            "rtsp": self.rtsp,
            "age_s": ((now - self.last_seen) * 10.0).round() / 10.0,
            "error": self.error,
            // RAV2SAP's status letters: "" not translated, "W" waiting, "A" announced
            "translated": by.map(|w| w.id.clone()),
            // → wraps it: it has an SDP, is not wrapped, and the other side lacks it
            "translatable": by.is_none() && self.sdp.is_some() && other_side(self, wild).is_none(),
            "state": state_letter(self, by, now),
            "sdp": self.sdp,
        })
    }
}

fn state_letter(w: &Wild, by: Option<&Wrapped>, now: f64) -> &'static str {
    match by {
        Some(x) if x.sap_sent || x.mdns.is_some() => "A",
        _ if w.protocol == "ravenna" && w.sdp.is_some() && now - w.first_seen < SAP_WAIT => "W",
        _ => "",
    }
}

/// A pseudo device: one stream announced again by this Tap.
#[derive(Clone, Debug)]
pub struct Wrapped {
    pub id: String,
    pub name: String,
    /// "sdp", "rtsp" or the wild key it was made from
    pub from: String,
    pub rtsp_source: Option<String>,
    /// Homogenized; s= is `name`.
    pub sdp: String,
    pub sap: bool,
    pub ravenna: bool,
    /// On the NMOS node (nmos.rs), and since when (its resources' version).
    pub nmos: bool,
    pub nmos_at: f64,
    /// Made by AUTO (removed with its source).
    pub auto: bool,
    pub version: u32,
    pub mdns: Option<String>,
    /// A SAP announcement is out (a deletion is owed when it stops).
    pub sap_sent: bool,
    /// Why a wanted side is not announced: already there from someone else.
    pub dup: Option<String>,
    pub error: Option<String>,
    /// One of a DA's outputs (dist.rs): the DA's id. Made from the DA, not saved on its own.
    pub dist: Option<String>,
}

impl Wrapped {
    fn hash(&self) -> u16 {
        ((sdp::fnv(&self.id) ^ self.version.wrapping_mul(0x9e37_79b1)) & 0xffff) as u16
    }

    fn json(&self) -> Value {
        let f = sdp::facts(&self.sdp);
        json!({
            "id": self.id,
            "name": self.name,
            "from": self.from,
            "rtsp_source": self.rtsp_source,
            "multicast_ip": f.group,
            "port": f.port,
            "encoding": f.encoding,
            "sample_rate": f.sample_rate,
            "channels": f.channels,
            "ptime": f.ptime,
            "sap": self.sap,
            "ravenna": self.ravenna,
            // what is out on the wire now (a double is wanted but not sent)
            "on_sap": self.sap_sent,
            "on_ravenna": self.mdns.is_some(),
            "nmos": self.nmos,
            "on_nmos": self.nmos && nmos::live(),
            "nmos_sender": self.nmos.then(|| nmos::ids(self).2),
            "double": self.dup,
            "auto": self.auto,
            "dist": self.dist,
            "rtsp": self.ravenna.then(|| format!("rtsp://{}:{}/by-name/{}", wbs_net::host_v4(), rtsp_port(), sdp::pct(&self.name))),
            "error": self.error,
            "sdp": self.sdp,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Auto {
    pub sap: bool,
    pub ravenna: bool,
    pub local: bool,
}

struct State {
    wild: Vec<Wild>,
    wrapped: Vec<Wrapped>,
    auto: Auto,
    events: VecDeque<(f64, String)>,
    next_id: u64,
    /// the wrapped streams other plugins want announced (DISTRIBUTION's DA outputs: owner "dist"), as they last said
    owned: Vec<Owned>,
    /// the DAs as discovery.json kept them before DISTRIBUTION had its own file: written back untouched, so it can
    /// still take them over (Distribution.WBSps.ca rust/)
    legacy_dist: Value,
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let (wrapped, auto, next_id, legacy_dist) = load();
        Mutex::new(State { wild: Vec::new(), wrapped, auto, events: VecDeque::new(), next_id, owned: Vec::new(), legacy_dist })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

fn event(st: &mut State, msg: String) {
    wbs_log::info("Discovery", &msg);
    st.events.push_back((now_f64(), msg));
    while st.events.len() > EVENTS {
        st.events.pop_front();
    }
}

// ---- saved wrapped streams ----

fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_DISCOVERY_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("discovery.json"))
}

fn load() -> (Vec<Wrapped>, Auto, u64, Value) {
    let Ok(t) = std::fs::read_to_string(save_path()) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let Ok(v) = serde_json::from_str::<Value>(&t) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let b = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let auto = Auto { sap: b(&v["auto"], "sap"), ravenna: b(&v["auto"], "ravenna"), local: b(&v["auto"], "local") };
    let wrapped: Vec<Wrapped> = v["wrapped"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|w| !b(w, "auto"))
                .filter_map(|w| {
                    Some(Wrapped {
                        id: w["id"].as_str()?.to_string(),
                        name: w["name"].as_str()?.to_string(),
                        from: w["from"].as_str().unwrap_or("sdp").to_string(),
                        rtsp_source: w["rtsp_source"].as_str().map(String::from),
                        sdp: w["sdp"].as_str()?.to_string(),
                        sap: b(w, "sap"),
                        ravenna: b(w, "ravenna"),
                        nmos: b(w, "nmos"),
                        nmos_at: now_f64(),
                        auto: false,
                        version: w["version"].as_u64().unwrap_or(0) as u32,
                        mdns: None,
                        sap_sent: false,
                        dup: None,
                        error: None,
                        dist: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = v["next_id"].as_u64().unwrap_or(1).max(wrapped.len() as u64 + 1);
    (wrapped, auto, next, v["dist"].clone())
}

fn save(st: &State) {
    let mut v = json!({
        "auto": {"sap": st.auto.sap, "ravenna": st.auto.ravenna, "local": st.auto.local},
        "next_id": st.next_id,
        // AUTO's own wraps follow their sources and are not kept
        "wrapped": st.wrapped.iter().filter(|w| !w.auto && w.dist.is_none()).map(|w| json!({
            "id": w.id, "name": w.name, "from": w.from, "rtsp_source": w.rtsp_source, "sdp": w.sdp,
            "sap": w.sap, "ravenna": w.ravenna, "nmos": w.nmos, "version": w.version,
        })).collect::<Vec<_>>(),
    });
    if !st.legacy_dist.is_null() {
        v["dist"] = st.legacy_dist.clone();
    }
    if let Err(e) = std::fs::write(save_path(), serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("Discovery", &format!("save {}: {e}", save_path().display()));
    }
}

// ---- the lists ----

/// The Tap's own transmitters, as the aes67 app reports them.
fn mine() -> Vec<Value> {
    let st = services::aes67().status();
    st["transmitters"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|t| {
                    json!({
                        "key": t["flow_id"], "name": t["name"], "engine": t["engine"], "running": t["running"],
                        "by_id": t["by_id"], "multicast_ip": t["multicast_ip"], "port": t["port"],
                        "channels": t["channels"], "sample_rate": t["sample_rate"], "ptime": t["ptime_ms"],
                        "quality": t["quality"], "source_flow": t["source_flow"], "error": t["error"],
                        // a running transmitter is on SAP and RAVENNA
                        "sap": t["running"], "ravenna": t["running"],
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// GET /api/discovery
pub fn status() -> Value {
    let now = now_f64();
    let mine = mine();
    let st = state();
    let mut wild: Vec<&Wild> = st.wild.iter().collect();
    wild.sort_by(|a, b| a.protocol.cmp(b.protocol).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    json!({
        "wild": wild.iter().map(|w| w.json(now, &st.wrapped, &st.wild)).collect::<Vec<_>>(),
        "mine": mine,
        // a DA's outputs are shown on the DISTRIBUTION tab (/api/dist), not twice
        "wrapped": st.wrapped.iter().filter(|w| w.dist.is_none()).map(|w| w.json()).collect::<Vec<_>>(),
        "auto": {"sap": st.auto.sap, "ravenna": st.auto.ravenna, "local": st.auto.local},
        "rtsp_port": RTSP.get().copied().flatten(),
        "nmos_port": nmos::live().then(nmos::port),
        "nmos": nmos::mode(),
        "listening": LISTENING.get().copied().unwrap_or(false),
        "dry_run": wbs_common::dry_run(),
        // announcing allowed now (the install profile, WBS_DRY_RUN, WBS_DISCOVERY_LIVE), and why not
        "announce": !quiet(),
        "quiet_reason": quiet().then(|| wbs_common::profile::quiet_reason().unwrap_or_else(|| "quiet".into())),
        // UPSTREAM: this Tap heard its own announcement come back (wbs_common::profile::heard_self)
        "upstream": wbs_common::profile::upstream(),
        "events": st.events.iter().map(|(t, m)| json!({"t": t, "msg": m})).collect::<Vec<_>>(),
    })
}

/// GET /api/discovery/export
pub fn export() -> String {
    let st = state();
    sdp::join_r2s(&st.wrapped.iter().filter(|w| w.dist.is_none()).map(|w| w.sdp.clone()).collect::<Vec<_>>())
}

// ---- making and changing pseudo devices ----

fn unique_name(st: &State, want: &str, except: Option<&str>) -> String {
    let taken = |n: &str| st.wrapped.iter().any(|w| w.name == n && Some(w.id.as_str()) != except);
    if !taken(want) {
        return want.to_string();
    }
    (2..).map(|i| format!("{want} ({i})")).find(|n| !taken(n)).unwrap()
}

fn clean_name(raw: &str) -> Option<String> {
    let n: String = raw.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(64).collect();
    (!n.is_empty()).then_some(n)
}

/// A new pseudo device from an SDP. Returns its id.
fn add_wrapped(st: &mut State, text: &str, name: Option<String>, from: String, rtsp_source: Option<String>, sap: bool, ravenna: bool, auto: bool) -> Result<String, String> {
    let h = sdp::homogenize(text);
    let f = sdp::facts(&h);
    if f.group.is_none() || f.port.is_none() {
        return Err("SDP has no c= address or m= port".into());
    }
    let base = name.or_else(|| sdp::field(&h, "s").and_then(clean_name)).unwrap_or_else(|| "Wrapped stream".into());
    let name = unique_name(st, &base, None);
    let id = format!("w{}", st.next_id);
    st.next_id += 1;
    let w = Wrapped { id: id.clone(), sdp: sdp::rename(&h, &name), name, from, rtsp_source, sap: false, ravenna: false, nmos: false, nmos_at: now_f64(), auto, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: None };
    event(st, format!("wrapped {} as {} ({})", w.from, w.name, w.id));
    st.wrapped.push(w);
    let i = st.wrapped.len() - 1;
    set_announce(st, i, Some(sap), Some(ravenna));
    Ok(id)
}

/// The same stream already announced on the other side of `w` (SAP for a RAVENNA session,
/// RAVENNA for a SAP one): "on RAVENNA from 10.0.0.9".
pub fn other_side(w: &Wild, wild: &[Wild]) -> Option<String> {
    let other = match w.protocol {
        "sap" => "ravenna",
        "ravenna" => "sap",
        _ => return None,
    };
    let s = w.stream()?;
    wild.iter()
        .find(|x| x.protocol == other && (x.stream().as_deref() == Some(s.as_str()) || x.name == w.name))
        .map(|x| format!("on {} from {}", if other == "sap" { "SAP" } else { "RAVENNA" }, x.origin_ip))
}

/// Is a wrapped stream already announced by someone else? (SAP, RAVENNA): by stream, or on
/// RAVENNA also by name (a second Bonjour record of a name takes it from its owner). A DA's
/// output is the same stream on purpose: for it only a taken name counts.
pub fn doubles(w: &Wrapped, wild: &[Wild]) -> (Option<String>, Option<String>) {
    let f = sdp::facts(&w.sdp);
    let s = f.group.zip(f.port).map(|(g, p)| format!("{g}:{p}")).filter(|_| w.dist.is_none());
    let on = |proto: &str, by_name: bool| {
        wild.iter()
            .find(|x| x.protocol == proto && ((s.is_some() && x.stream() == s) || (by_name && x.name == w.name)))
            .map(|x| format!("already on {} from {} ({})", if proto == "sap" { "SAP" } else { "RAVENNA" }, x.origin_ip, x.name))
    };
    (on("sap", false), on("ravenna", true))
}

/// Puts wrapped stream `i` on the wire as wanted, minus its doubles: announces, withdraws.
fn reconcile(st: &mut State, i: usize) {
    let (sd, rd) = doubles(&st.wrapped[i], &st.wild);
    let want_sap = st.wrapped[i].sap && sd.is_none();
    let want_rav = st.wrapped[i].ravenna && rd.is_none();
    let w = st.wrapped[i].clone();
    let mut msgs = Vec::new();
    if want_sap && !w.sap_sent {
        send_sap(&w, false);
        st.wrapped[i].sap_sent = true;
        msgs.push(format!("{} announced on SAP", w.name));
    } else if !want_sap && w.sap_sent {
        send_sap(&w, true);
        st.wrapped[i].sap_sent = false;
        msgs.push(format!("{} withdrawn from SAP{}", w.name, sd.as_ref().filter(|_| w.sap).map(|d| format!(": {d}")).unwrap_or_default()));
    }
    if want_rav && w.mdns.is_none() {
        bonjour_register(&mut st.wrapped[i]);
        if st.wrapped[i].mdns.is_some() {
            msgs.push(format!("{} announced on RAVENNA", w.name));
        }
    } else if !want_rav && w.mdns.is_some() {
        bonjour_unregister(&mut st.wrapped[i]);
        msgs.push(format!("{} withdrawn from RAVENNA{}", w.name, rd.as_ref().filter(|_| w.ravenna).map(|d| format!(": {d}")).unwrap_or_default()));
    }
    let dup = [sd.filter(|_| w.sap), rd.filter(|_| w.ravenna)].into_iter().flatten().collect::<Vec<_>>();
    st.wrapped[i].dup = (!dup.is_empty()).then(|| dup.join("; "));
    for m in msgs {
        event(st, m);
    }
    sync_nmos(st);
}

/// The NMOS node (and its registrar) start at start-up (plugin.rs, for the console) or with the
/// first wrapped stream on NMOS; the registrar registers or advertises it.
fn sync_nmos(st: &State) {
    if st.wrapped.iter().any(|w| w.nmos) && !quiet() {
        nmos::serving();
    }
}

/// NMOS on or off for wrapped stream `i`.
fn set_nmos(st: &mut State, i: usize, on: bool) {
    if st.wrapped[i].nmos == on {
        return;
    }
    st.wrapped[i].nmos = on;
    st.wrapped[i].nmos_at = now_f64();
    let n = st.wrapped[i].name.clone();
    if on && nmos::serving().is_none() && !quiet() {
        st.wrapped[i].error = Some(format!("NMOS off: port {} could not be opened", nmos::port()));
    }
    event(st, format!("{n} {} NMOS", if on { "announced on" } else { "withdrawn from" }));
    sync_nmos(st);
}

/// The wrapped streams on NMOS (the node API's view).
pub(crate) fn nmos_on() -> Vec<Wrapped> {
    state().wrapped.iter().filter(|w| w.nmos).cloned().collect()
}

pub(crate) fn announce_off() -> bool {
    quiet()
}

/// This machine's name, for the node.
pub(crate) fn host_name() -> String {
    sdp::host_name()
}

/// Want SAP / RAVENNA for wrapped stream `i` on or off, then put the wire right.
fn set_announce(st: &mut State, i: usize, sap: Option<bool>, ravenna: Option<bool>) {
    if let Some(on) = sap {
        st.wrapped[i].sap = on;
    }
    if let Some(on) = ravenna {
        st.wrapped[i].ravenna = on;
    }
    reconcile(st, i);
}

fn remove_wrapped(st: &mut State, i: usize) {
    set_nmos(st, i, false);
    set_announce(st, i, Some(false), Some(false));
    let w = st.wrapped.remove(i);
    event(st, format!("removed {} ({})", w.name, w.id));
}

fn rename_wrapped(st: &mut State, i: usize, name: &str) {
    let name = unique_name(st, name, Some(&st.wrapped[i].id.clone()));
    if name == st.wrapped[i].name {
        return;
    }
    let (sap, rav) = (st.wrapped[i].sap, st.wrapped[i].ravenna);
    set_announce(st, i, Some(false), Some(false));
    let w = &mut st.wrapped[i];
    w.name = name;
    w.sdp = sdp::rename(&w.sdp, &w.name);
    w.version = w.version.wrapping_add(1);
    w.nmos_at = now_f64();
    set_announce(st, i, Some(sap), Some(rav));
}

/// POST /api/discovery
pub fn control(body: &Map<String, Value>) -> Result<Value, String> {
    let b = |k: &str| body.get(k).and_then(|v| v.as_bool());
    let name = body.get("name").and_then(|v| v.as_str()).and_then(clean_name);
    if let Some(a) = body.get("auto").and_then(|v| v.as_object()) {
        let mut st = state();
        let g = |k: &str, d: bool| a.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        st.auto = Auto { sap: g("sap", st.auto.sap), ravenna: g("ravenna", st.auto.ravenna), local: g("local", st.auto.local) };
        let msg = format!("AUTO: RAVENNA→SAP {}, SAP→RAVENNA {}, local→both {}", st.auto.sap, st.auto.ravenna, st.auto.local);
        event(&mut st, msg);
        save(&st);
    } else if let Some(w) = body.get("wrap").and_then(|v| v.as_object()) {
        // An RTSP URL is fetched without the lock held
        let fetched = match w.get("rtsp").and_then(|v| v.as_str()) {
            Some(url) => Some((url.to_string(), sdp::describe(url.trim(), Duration::from_secs(3)).map_err(|e| format!("Get SDP for {url} failed, {e}"))?)),
            None => None,
        };
        let mut st = state();
        let local = st.auto.local;
        let (sap, rav) = (b("sap").unwrap_or(local), b("ravenna").unwrap_or(local));
        let id = if let Some((url, text)) = fetched {
            add_wrapped(&mut st, &text, name, "rtsp".into(), Some(url), sap, rav, false)?
        } else if let Some(text) = w.get("sdp").and_then(|v| v.as_str()) {
            add_wrapped(&mut st, text, name, "sdp".into(), None, sap, rav, false)?
        } else if let Some(key) = w.get("from").and_then(|v| v.as_str()) {
            let src = st.wild.iter().find(|x| x.key == key).cloned().ok_or_else(|| format!("no source {key}"))?;
            let text = src.sdp.clone().ok_or_else(|| format!("{} has no SDP (yet)", src.name))?;
            if let Some(dup) = st.wrapped.iter().find(|x| x.from == key) {
                return Err(format!("{} is already wrapped as {}", src.name, dup.name));
            }
            // Never a double: the other side must lack it
            if let Some(d) = other_side(&src, &st.wild) {
                return Err(format!("{} is already {d}: wrapping it would announce it twice", src.name));
            }
            // From RAVENNA: SAP by default; from SAP: RAVENNA by default
            let (sap, rav) = (b("sap").unwrap_or(src.protocol == "ravenna"), b("ravenna").unwrap_or(src.protocol == "sap"));
            add_wrapped(&mut st, &text, name, key.to_string(), src.rtsp.clone(), sap, rav, false)?
        } else {
            return Err("wrap needs from, sdp or rtsp".into());
        };
        if b("nmos") == Some(true) {
            if let Some(i) = st.wrapped.iter().position(|w| w.id == id) {
                set_nmos(&mut st, i, true);
            }
        }
        save(&st);
    } else if let Some(text) = body.get("import").and_then(|v| v.as_str()) {
        let mut st = state();
        let mut n = 0;
        for s in sdp::split_r2s(text) {
            let f = sdp::facts(&s);
            let dup = st.wrapped.iter().any(|w| sdp::facts(&w.sdp).group == f.group && sdp::facts(&w.sdp).port == f.port);
            if !dup && add_wrapped(&mut st, &s, None, "sdp".into(), None, false, false, false).is_ok() {
                n += 1;
            }
        }
        event(&mut st, format!("imported {n} SDP records"));
        save(&st);
    } else if let Some(id) = body.get("id").and_then(|v| v.as_str()) {
        let mut st = state();
        let i = st.wrapped.iter().position(|w| w.id == id).ok_or_else(|| format!("no wrapped stream {id}"))?;
        if b("remove") == Some(true) {
            remove_wrapped(&mut st, i);
        } else {
            if let Some(text) = body.get("sdp").and_then(|v| v.as_str()) {
                // Like RAV2SAP: the SDP is edited only while it is not announced
                if st.wrapped[i].sap || st.wrapped[i].ravenna {
                    return Err("withdraw it from SAP and RAVENNA before editing its SDP".into());
                }
                let h = sdp::homogenize(text);
                let n = st.wrapped[i].name.clone();
                st.wrapped[i].sdp = sdp::rename(&h, &n);
            }
            if let Some(n) = name {
                rename_wrapped(&mut st, i, &n);
            }
            st.wrapped[i].auto = false; // touched by hand: kept
            set_announce(&mut st, i, b("sap"), b("ravenna"));
            if let Some(on) = b("nmos") {
                set_nmos(&mut st, i, on);
            }
        }
        save(&st);
    } else {
        return Err("expected auto, wrap, import or id".into());
    }
    Ok(status())
}

// ---- SAP: listening and announcing ----

static LISTENING: OnceLock<bool> = OnceLock::new();

fn sap_socket_out() -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_multicast_ttl_v4(std::env::var("WBS_AES67_TTL").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(16))?;
    s.set_multicast_loop_v4(true)?;
    let host = wbs_net::host_v4();
    if !host.is_loopback() {
        let _ = s.set_multicast_if_v4(&host);
    }
    Ok(s)
}

fn send_sap(w: &Wrapped, delete: bool) {
    if quiet() && !(delete && GOODBYE.load(std::sync::atomic::Ordering::SeqCst)) {
        return;
    }
    match sap_socket_out() {
        Ok(s) => {
            let p = sdp::sap_packet(w.hash(), wbs_net::host_v4(), &w.sdp, delete);
            if let Err(e) = s.send_to(&p, &SockAddr::from(SocketAddrV4::new(SAP_GROUP, SAP_PORT))) {
                wbs_log::warn("Discovery", &format!("SAP {}: {e}", w.name));
            }
        }
        Err(e) => wbs_log::warn("Discovery", &format!("SAP socket: {e}")),
    }
}

/// The SAP listener (shares the port with the AoIP listener).
fn sap_listener() {
    let sock = (|| -> std::io::Result<std::net::UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_reuse_address(true)?;
        wbs_sys::reuse_port(&s);
        s.bind(&SockAddr::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, SAP_PORT)))?;
        let mut joined = 0;
        for (idx, _) in wbs_sys::interfaces() {
            if s.join_multicast_v4_n(&SAP_GROUP, &socket2::InterfaceIndexOrAddress::Index(idx)).is_ok() {
                joined += 1;
            }
        }
        if joined == 0 {
            s.join_multicast_v4(&SAP_GROUP, &Ipv4Addr::UNSPECIFIED)?;
        }
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        Ok(s.into())
    })();
    let sock = match sock {
        Ok(s) => s,
        Err(e) => {
            let _ = LISTENING.set(false);
            let mut st = state();
            event(&mut st, format!("Start SAP listening failed: {e}"));
            return;
        }
    };
    let _ = LISTENING.set(true);
    let mut buf = vec![0u8; 65536];
    while !wbs_common::is_shutting_down() {
        let n = match sock.recv(&mut buf) {
            Ok(n) => n,
            Err(_) => {
                prune();
                continue;
            }
        };
        if let Some((origin, hash, delete, text)) = sdp::parse_sap(&buf[..n]) {
            heard_sap(&origin, hash, delete, &text, now_f64());
        }
    }
}

/// One SAP announcement or deletion heard.
pub fn heard_sap(origin: &str, hash: u16, delete: bool, text: &str, now: f64) {
    let host = wbs_net::host_v4().to_string();
    let mut st = state();
    // Our own wrapped streams and our own transmitters are not wild: heard, they light UPSTREAM instead
    if origin == host {
        if st.wrapped.iter().any(|w| w.hash() == hash) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
        let g = sdp::facts(text).group.unwrap_or_default();
        if services::aes67().groups().contains(&g) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
    }
    let key = format!("sap:{origin}#{hash:04x}");
    let pos = st.wild.iter().position(|w| w.key == key);
    if delete {
        if let Some(i) = pos {
            let w = st.wild.remove(i);
            event(&mut st, format!("SAP deleted: {} ({origin})", w.name));
        }
        return;
    }
    let name = sdp::field(text, "s").unwrap_or("").trim().to_string();
    match pos {
        Some(i) => {
            let w = &mut st.wild[i];
            w.last_seen = now;
            w.sdp = Some(text.to_string());
            w.name = name;
        }
        None => {
            st.wild.push(Wild {
                key,
                protocol: "sap",
                name: name.clone(),
                origin_ip: origin.to_string(),
                port: None,
                sdp: Some(text.to_string()),
                rtsp: None,
                first_seen: now,
                last_seen: now,
                error: None,
            });
            event(&mut st, format!("SAP heard: {name} from {origin}"));
        }
    }
}

/// Drop SAP sessions gone quiet.
fn prune() {
    let now = now_f64();
    let mut st = state();
    let before = st.wild.len();
    st.wild.retain(|w| w.protocol != "sap" || now - w.last_seen < SAP_TIMEOUT);
    if st.wild.len() != before {
        let msg = format!("{} SAP session(s) timed out", before - st.wild.len());
        event(&mut st, msg);
    }
}

// ---- Bonjour: browsing and announcing ----

pub(crate) fn mdns() -> Option<&'static ServiceDaemon> {
    static D: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    D.get_or_init(|| {
        match ServiceDaemon::new() {
            Ok(d) => {
                if let Ok(rx) = d.monitor() {
                    std::thread::Builder::new().name("discovery-mdns-names".into()).spawn(move || name_watch(rx)).ok();
                }
                Some(d)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("Bonjour off: {e}"));
                None
            }
        }
    })
    .as_ref()
}

/// Bonjour renamed one of our records ("Stage" -> "Stage (2)"): another device owns that
/// name. A second record of it is a double, so both go and the wrap says why.
fn name_watch(rx: mdns_sd::Receiver<DaemonEvent>) {
    while let Ok(ev) = rx.recv() {
        let DaemonEvent::NameChange(c) = ev else { continue };
        let mut st = state();
        let Some(i) = st.wrapped.iter().position(|w| w.mdns.as_deref() == Some(c.original.as_str())) else { continue };
        if let Some(d) = mdns() {
            for n in [&c.original, &c.new_name] {
                if let Ok(rx) = d.unregister(n) {
                    let _ = rx.recv_timeout(Duration::from_millis(500));
                }
            }
        }
        st.wrapped[i].mdns = None;
        st.wrapped[i].ravenna = false;
        let why = format!("the name {} is taken on RAVENNA by another device", st.wrapped[i].name);
        st.wrapped[i].dup = Some(why.clone());
        let n = st.wrapped[i].name.clone();
        event(&mut st, format!("{n} withdrawn from RAVENNA: {why} (Bonjour offered {})", instance_of(&c.new_name)));
        save(&st);
    }
}

/// "Stage A._rtsp._tcp.local." -> "Stage A".
pub fn instance_of(fullname: &str) -> String {
    let n = fullname.split("._").next().unwrap_or(fullname);
    n.replace("\\032", " ").replace("\\.", ".")
}

fn browser(ty: &'static str, protocol: &'static str) {
    let Some(d) = mdns() else { return };
    let rx = match d.browse(ty) {
        Ok(rx) => rx,
        Err(e) => {
            wbs_log::warn("Discovery", &format!("browse {ty}: {e}"));
            return;
        }
    };
    let host = wbs_net::host_v4();
    while !wbs_common::is_shutting_down() {
        let Ok(ev) = rx.recv_timeout(Duration::from_secs(1)) else { continue };
        match ev {
            ServiceEvent::ServiceResolved(info) => {
                let full = info.get_fullname().to_string();
                let addrs = info.get_addresses_v4();
                let port = info.get_port();
                // Our own RAVENNA records (transmitters and wrapped streams) are not wild: our
                // ports, at our address or loopback (mdns-sd also lists them on lo)
                let ours = addrs.iter().any(|a| a.is_loopback() || *a == host);
                if protocol == "ravenna" && ours && (port == aes67_rtsp_port() || port == rtsp_port()) {
                    wbs_common::profile::heard_self("ravenna");
                    continue;
                }
                if protocol == "nmos" && ours && port == nmos::port() {
                    wbs_common::profile::heard_self("nmos");
                    continue;
                }
                // The LAN address first (not loopback)
                let ip = addrs.iter().filter(|a| !a.is_loopback()).chain(addrs.iter()).next().map(|a| a.to_string()).unwrap_or_default();
                let name = instance_of(&full);
                let key = format!("{protocol}:{full}");
                let rtsp = (protocol == "ravenna").then(|| format!("rtsp://{ip}:{port}/by-name/{}", sdp::pct(&name)));
                let now = now_f64();
                {
                    let mut st = state();
                    if let Some(w) = st.wild.iter_mut().find(|w| w.key == key) {
                        w.last_seen = now;
                        w.origin_ip = ip.clone();
                        w.port = Some(port);
                        w.rtsp = rtsp.clone();
                    } else {
                        st.wild.push(Wild { key: key.clone(), protocol, name: name.clone(), origin_ip: ip.clone(), port: Some(port), sdp: None, rtsp: rtsp.clone(), first_seen: now, last_seen: now, error: None });
                        event(&mut st, format!("{} found: {name} ({ip}:{port})", protocol.to_uppercase()));
                    }
                }
                // A RAVENNA session's SDP, by RTSP DESCRIBE (outside the lock)
                if let Some(url) = rtsp {
                    std::thread::spawn(move || {
                        let r = sdp::describe(&url, Duration::from_secs(3));
                        let mut st = state();
                        let msg = match (&r, st.wild.iter_mut().find(|w| w.key == key)) {
                            (Ok(text), Some(w)) => {
                                w.sdp = Some(text.clone());
                                w.error = None;
                                None
                            }
                            (Err(e), Some(w)) => {
                                w.error = Some(e.clone());
                                Some(format!("Get SDP for {url} failed, {e}"))
                            }
                            _ => None,
                        };
                        if let Some(m) = msg {
                            event(&mut st, m);
                        }
                    });
                }
            }
            ServiceEvent::ServiceRemoved(_, full) => {
                let key = format!("{protocol}:{full}");
                let mut st = state();
                if let Some(i) = st.wild.iter().position(|w| w.key == key) {
                    let w = st.wild.remove(i);
                    event(&mut st, format!("{} gone: {}", protocol.to_uppercase(), w.name));
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn mdns_host() -> String {
    sdp::mdns_host()
}

fn bonjour_register(w: &mut Wrapped) {
    if quiet() {
        return;
    }
    let (Some(d), Some(port)) = (mdns(), rtsp_listening()) else {
        w.error = Some("RAVENNA off: no Bonjour or no RTSP port".into());
        return;
    };
    bonjour_unregister(w);
    let props = [("id", w.id.clone()), ("wrapped", w.from.clone())];
    match ServiceInfo::new(RAVENNA, &w.name, &mdns_host(), wbs_net::host_v4().to_string(), port, &props[..]) {
        Ok(info) => {
            let full = info.get_fullname().to_string();
            match d.register(info) {
                Ok(()) => {
                    w.mdns = Some(full);
                    w.error = None;
                }
                Err(e) => w.error = Some(format!("Bonjour: {e}")),
            }
        }
        Err(e) => w.error = Some(format!("Bonjour: {e}")),
    }
}

fn bonjour_unregister(w: &mut Wrapped) {
    if let (Some(full), Some(d)) = (w.mdns.take(), mdns()) {
        if let Ok(rx) = d.unregister(&full) {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }
}

// ---- RTSP responder for the wrapped streams ----

static RTSP: OnceLock<Option<u16>> = OnceLock::new();

/// The RTSP responder's port, bound the first time announcing is allowed (never while quiet).
fn rtsp_listening() -> Option<u16> {
    if quiet() && RTSP.get().is_none() {
        return None;
    }
    *RTSP.get_or_init(|| {
        let port = rtsp_port();
        match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => {
                std::thread::spawn(move || {
                    for c in l.incoming().flatten() {
                        // quiet again (the profile changed live): the port stays bound, nobody is answered
                        if quiet() {
                            continue;
                        }
                        std::thread::spawn(move || rtsp_conn(c));
                    }
                });
                wbs_log::info("Discovery", &format!("RTSP on :{port} for wrapped streams"));
                Some(port)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("Check RTSP server port {port} failed: {e}"));
                None
            }
        }
    })
}

/// The SDP for an RTSP URL: /by-name/<name> or /by-id/<id> of a wrapped stream on RAVENNA.
pub fn rtsp_lookup(url: &str) -> Option<String> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|p| &rest[p..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let st = state();
    let w = if let Some(n) = path.strip_prefix("/by-name/") {
        let n = sdp::pct_decode(n);
        st.wrapped.iter().find(|w| w.name == n)
    } else {
        let id = path.strip_prefix("/by-id/")?;
        st.wrapped.iter().find(|w| w.id == id)
    }?;
    w.ravenna.then(|| w.sdp.clone())
}

fn rtsp_conn(c: TcpStream) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(60)));
    let Ok(mut out) = c.try_clone() else { return };
    let mut r = BufReader::new(c);
    loop {
        let mut req = String::new();
        loop {
            let mut line = String::new();
            match r.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if line.trim().is_empty() {
                if req.is_empty() {
                    continue;
                }
                break;
            }
            req += &line;
            if req.len() > 8192 {
                return;
            }
        }
        let reply = match sdp::rtsp_request(&req) {
            None => sdp::rtsp_response(400, "Bad Request", None, "", None),
            Some((m, url, cseq)) => match m.as_str() {
                "OPTIONS" => sdp::rtsp_response(200, "OK", cseq.as_deref(), "Public: OPTIONS, DESCRIBE\r\n", None),
                "DESCRIBE" => match rtsp_lookup(&url) {
                    Some(s) => sdp::rtsp_response(200, "OK", cseq.as_deref(), &format!("Content-Base: {}/\r\n", url.trim_end_matches('/')), Some(&s)),
                    None => sdp::rtsp_response(404, "Not Found", cseq.as_deref(), "", None),
                },
                _ => sdp::rtsp_response(404, "Not Found", cseq.as_deref(), "", None),
            },
        };
        if out.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}

// ---- AUTO and the announcer ----

/// What AUTO wants wrapped now: (wild key, sap, ravenna) for each source not yet wrapped.
pub fn auto_wanted(wild: &[Wild], wrapped: &[Wrapped], auto: Auto, now: f64) -> Vec<(String, bool, bool)> {
    let on_sap: Vec<String> = wild.iter().filter(|w| w.protocol == "sap").filter_map(|w| w.stream()).collect();
    let on_rav: Vec<String> = wild.iter().filter(|w| w.protocol == "ravenna").filter_map(|w| w.stream()).collect();
    wild.iter()
        .filter(|w| w.sdp.is_some() && !wrapped.iter().any(|x| x.from == w.key))
        .filter_map(|w| {
            let s = w.stream()?;
            match w.protocol {
                // RAVENNA -> SAP after the wait, unless its device (or anyone) is on SAP with it
                "ravenna" if auto.sap && now - w.first_seen >= SAP_WAIT && !on_sap.contains(&s) => Some((w.key.clone(), true, false)),
                "sap" if auto.ravenna && !on_rav.contains(&s) => Some((w.key.clone(), false, true)),
                _ => None,
            }
        })
        .collect()
}

// When the announcer started (saved streams wait SAP_WAIT after it).
// ---- streams other plugins own (DISTRIBUTION's DA outputs) ----

/// A wrapped stream another plugin wants announced: its id ("DA.2/3"), the name it wants, the SDP named so.
#[derive(Clone, Debug, PartialEq)]
pub struct Owned {
    pub owner: String,
    pub id: String,
    pub name: String,
    /// the stream it is a copy of (a wild key, "mine:<flow>"), and that stream's name (for the log)
    pub from: String,
    pub src: String,
    pub sdp: String,
    pub sap: bool,
    pub ravenna: bool,
    pub nmos: bool,
}

impl Owned {
    fn from_json(owner: &str, v: &Value) -> Option<Owned> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let b = |k: &str| v[k].as_bool().unwrap_or(false);
        Some(Owned { owner: owner.to_string(), id: v["id"].as_str()?.to_string(), name: s("name"), from: s("from"), src: s("src"), sdp: v["sdp"].as_str()?.to_string(), sap: b("sap"), ravenna: b("ravenna"), nmos: b("nmos") })
    }
}

/// Discovery's own devices (GET /api/plugins): every wrapped stream (a pseudo device this Tap announces on SAP /
/// RAVENNA / NMOS), the RTSP responder (:9011) and the read-only NMOS node (:9012) that carry them. The wild streams
/// are other devices, not listed. Cheap: the state under its lock; nothing is bound or browsed.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let wrapped = state().wrapped.clone();
    devices_of(&wrapped, RTSP.get().copied().flatten(), nmos::live())
}

fn devices_of(wrapped: &[Wrapped], rtsp: Option<u16>, nmos_live: bool) -> Vec<wbs_plugin::Device> {
    let mut v: Vec<wbs_plugin::Device> = wrapped
        .iter()
        .map(|w| {
            let f = sdp::facts(&w.sdp);
            wbs_plugin::Device {
                id: w.id.clone(),
                label: w.name.clone(),
                kind: "wrapped-stream".into(),
                on: w.sap_sent || w.mdns.is_some() || (w.nmos && nmos_live),
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/discovery#{}", w.id)],
                extra: json!({"from": w.from, "group": f.group, "port": f.port, "channels": f.channels, "sample_rate": f.sample_rate,
                              "on_sap": w.sap_sent, "on_ravenna": w.mdns.is_some(), "on_nmos": w.nmos && nmos_live,
                              "auto": w.auto, "dist": w.dist, "double": w.dup, "error": w.error}),
            }
        })
        .collect();
    let on_ravenna = wrapped.iter().filter(|w| w.ravenna).count();
    let on_nmos = wrapped.iter().filter(|w| w.nmos).count();
    v.push(wbs_plugin::Device {
        id: "rtsp".into(),
        label: "RTSP RESPONDER".into(),
        kind: "rtsp-server".into(),
        on: rtsp.is_some(),
        writes: Vec::new(),
        reads: Vec::new(),
        endpoints: vec!["/api/discovery#rtsp".into()],
        extra: json!({"port": rtsp.unwrap_or_else(rtsp_port), "streams": on_ravenna}),
    });
    v.push(wbs_plugin::Device {
        id: "nmos-node".into(),
        label: "NMOS NODE".into(),
        kind: "nmos-node".into(),
        on: nmos_live,
        writes: Vec::new(),
        reads: Vec::new(),
        endpoints: vec!["/api/discovery#nmos".into()],
        extra: json!({"port": nmos::port(), "streams": on_nmos, "api": "IS-04 v1.3 (read-only) + IS-05 transport files"}),
    });
    v
}

/// The streams heard with an SDP, by name: what a DA can take.
pub fn sources() -> Vec<Value> {
    let st = state();
    let mut v: Vec<&Wild> = st.wild.iter().filter(|w| w.sdp.is_some()).collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.protocol.cmp(b.protocol)));
    v.into_iter().map(|w| json!({"key": w.key, "name": w.name, "protocol": w.protocol, "sdp": w.sdp})).collect()
}

/// `owner`'s streams are these now: made, renamed, re-announced, withdrawn.
pub fn put_owned(owner: &str, outs: &[Value]) {
    let mut st = state();
    st.owned.retain(|o| o.owner != owner);
    let new: Vec<Owned> = outs.iter().filter_map(|v| Owned::from_json(owner, v)).collect();
    st.owned.extend(new);
    let ready = started().is_some_and(|t| now_f64() - t >= SAP_WAIT);
    sync_owned(&mut st, ready);
}

/// How `owner`'s streams stand on the wire, by id.
pub fn owned_status(owner: &str) -> Value {
    let st = state();
    Value::Object(
        st.wrapped
            .iter()
            .filter(|w| w.dist.as_deref() == Some(owner))
            .map(|w| {
                (w.id.clone(), json!({
                    "name": w.name, "on_sap": w.sap_sent, "on_ravenna": w.mdns.is_some(), "on_nmos": w.nmos && nmos::live(),
                    "double": w.dup, "error": w.error, "sdp": w.sdp,
                }))
            })
            .collect(),
    )
}

/// Bring the owned wrapped streams in line with what their owners asked. `ready`: past the start-up SAP wait (only
/// then is anything put on the wire). An owned stream is never a "double" of its own source (doubles()).
fn sync_owned(st: &mut State, ready: bool) {
    let gone: Vec<usize> = st
        .wrapped
        .iter()
        .enumerate()
        .filter(|(_, w)| w.dist.as_ref().is_some_and(|o| !st.owned.iter().any(|x| &x.owner == o && x.id == w.id)))
        .map(|(i, _)| i)
        .rev()
        .collect();
    for i in gone {
        remove_wrapped(st, i);
    }
    let want = st.owned.clone();
    for o in want {
        let name = unique_name(st, &o.name, Some(&o.id));
        let sdp_now = if name == o.name { o.sdp.clone() } else { sdp::rename(&o.sdp, &name) };
        let i = match st.wrapped.iter().position(|w| w.id == o.id) {
            Some(i) => i,
            None => {
                st.wrapped.push(Wrapped {
                    id: o.id.clone(), name: name.clone(), from: o.from.clone(), rtsp_source: None, sdp: sdp_now.clone(),
                    sap: false, ravenna: false, nmos: false, nmos_at: now_f64(), auto: false, version: 0, mdns: None,
                    sap_sent: false, dup: None, error: None, dist: Some(o.owner.clone()),
                });
                event(st, format!("{}: {name} (the stream of {})", o.id.replace('/', " OUT "), o.src));
                st.wrapped.len() - 1
            }
        };
        if st.wrapped[i].name != name {
            // a new name is a new announcement: the old one withdrawn first
            set_announce(st, i, Some(false), Some(false));
            st.wrapped[i].name = name.clone();
            st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
            st.wrapped[i].nmos_at = now_f64();
        }
        if st.wrapped[i].sdp != sdp_now {
            // the source changed: the SAP announcement goes again under a new version (RTSP serves the new one)
            if st.wrapped[i].sap_sent {
                let w = st.wrapped[i].clone();
                send_sap(&w, true);
                st.wrapped[i].sap_sent = false;
            }
            st.wrapped[i].sdp = sdp_now;
            st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
            st.wrapped[i].nmos_at = now_f64();
            st.wrapped[i].from = o.from.clone();
        }
        st.wrapped[i].sap = o.sap;
        st.wrapped[i].ravenna = o.ravenna;
        if ready {
            reconcile(st, i);
            set_nmos(st, i, o.nmos);
        }
    }
}

static STARTED: OnceLock<f64> = OnceLock::new();
pub(crate) fn started() -> Option<f64> {
    STARTED.get().copied()
}

fn announcer() {
    let started = *STARTED.get_or_init(now_f64);
    let mut last_sap = 0.0;
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_secs(1));
        let now = now_f64();
        let mut st = state();
        // the owned streams (DISTRIBUTION's DA outputs) kept on the wire as their owners last asked
        sync_owned(&mut st, now - started >= SAP_WAIT);
        // AUTO: wrap what should be, drop AUTO wraps whose source went away
        let want = auto_wanted(&st.wild, &st.wrapped, st.auto, now);
        for (key, sap, rav) in want {
            if let Some(src) = st.wild.iter().find(|w| w.key == key).cloned() {
                let _ = add_wrapped(&mut st, src.sdp.as_deref().unwrap_or(""), None, key, src.rtsp.clone(), sap, rav, true);
            }
        }
        let gone: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, w)| w.auto && !st.wild.iter().any(|x| x.key == w.from))
            .map(|(i, _)| i)
            .rev()
            .collect();
        for i in gone {
            remove_wrapped(&mut st, i);
        }
        // AUTO off: its wraps go
        let (a_sap, a_rav) = (st.auto.sap, st.auto.ravenna);
        let off: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, w)| w.auto && ((w.sap && !a_sap) || (w.ravenna && !a_rav)))
            .map(|(i, _)| i)
            .rev()
            .collect();
        for i in off {
            remove_wrapped(&mut st, i);
        }
        // Doubles come and go with the wild list; saved wraps wait a SAP round after start
        if now - started >= SAP_WAIT {
            for i in 0..st.wrapped.len() {
                reconcile(&mut st, i);
            }
        }
        if now - last_sap >= SAP_INTERVAL {
            last_sap = now;
            for w in st.wrapped.iter().filter(|w| w.sap_sent) {
                send_sap(w, false);
            }
        }
    }
}

/// Withdraws every announcement (at shutdown). Returns what was announced.
pub fn stop_all() -> Vec<String> {
    let mut st = state();
    let mut out = Vec::new();
    if nmos::live() {
        out.push("Discovery NMOS node".into());
    }
    if let Ok(mut m) = nmos::NODE_MDNS.lock() {
        nmos::advertise(false, &mut m);
    }
    for i in 0..st.wrapped.len() {
        let (s, r) = (st.wrapped[i].sap_sent, st.wrapped[i].mdns.is_some());
        if s || r {
            out.push(format!("Discovery {}", st.wrapped[i].name));
            if s {
                let w = st.wrapped[i].clone();
                send_sap(&w, true);
                st.wrapped[i].sap_sent = false;
            }
            if r {
                bonjour_unregister(&mut st.wrapped[i]);
            }
        }
    }
    out
}

/// Start the listeners, browsers and the announcer; re-announce saved streams.
pub fn start() {
    {
        let mut st = state();
        let n = st.wrapped.len();
        event(&mut st, format!("Discovery started: {n} wrapped stream(s) restored, announced after {SAP_WAIT:.0} s unless they are doubles"));
    }
    std::thread::Builder::new().name("discovery-sap".into()).spawn(sap_listener).ok();
    for (ty, p) in [(RAVENNA, "ravenna"), (NMOS, "nmos"), (DANTE, "dante")] {
        std::thread::Builder::new().name(format!("discovery-{p}")).spawn(move || browser(ty, p)).ok();
    }
    std::thread::Builder::new().name("discovery-announce".into()).spawn(announcer).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_follows_the_profile() {
        use wbs_common::profile::{self, Profile};
        // the test process is no dry run unless the environment says so: then everything stays quiet
        let dry = wbs_common::dry_run() && std::env::var("WBS_DISCOVERY_LIVE").as_deref() != Ok("1");
        profile::set_unsaved(Profile::Listen);
        assert!(quiet() && announce_off(), "listen announces nothing");
        assert!(nmos::serving().is_none(), "no NMOS node while quiet");
        profile::set_unsaved(Profile::Local);
        assert!(quiet());
        profile::set_unsaved(Profile::Full);
        assert_eq!(quiet(), dry, "full announces (a dry run does not)");
        assert_eq!(status()["announce"], !dry);
    }

    #[test]
    fn an_owned_copy_is_not_a_double_of_its_source() {
        // a DA output (DISTRIBUTION, owner "dist"): the source's stream under its own session and name
        const SRC: &str = "v=0\r\no=- 1234 7 IN IP4 10.0.0.9\r\ns=32ME STREAM\r\nc=IN IP4 239.1.1.1/32\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\na=rtpmap:97 L24/48000/8\r\n";
        let src = Wild {
            key: "sap:10.0.0.9#0001".into(), protocol: "sap", name: "32ME STREAM".into(), origin_ip: "10.0.0.9".into(), port: None,
            sdp: Some(SRC.into()), rtsp: None, first_seen: 0.0, last_seen: 0.0, error: None,
        };
        let copy = sdp::rename(&SRC.replace("o=- 1234 ", "o=- 99887766 "), "STUDIO A");
        let w = Wrapped {
            id: "DA/1".into(), name: "STUDIO A".into(), from: src.key.clone(), rtsp_source: None, sdp: copy,
            sap: true, ravenna: true, nmos: false, nmos_at: 0.0, auto: false, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: Some("dist".into()),
        };
        assert_eq!(doubles(&w, std::slice::from_ref(&src)), (None, None));
        // a RAVENNA name someone else has is still taken
        let mut r = src.clone();
        r.protocol = "ravenna";
        r.name = "STUDIO A".into();
        assert!(doubles(&w, &[r]).1.is_some());
    }

    fn wild(key: &str, protocol: &'static str, group: &str, first: f64) -> Wild {
        Wild {
            key: key.into(),
            protocol,
            name: key.into(),
            origin_ip: "10.0.0.9".into(),
            port: None,
            sdp: Some(format!("v=0\r\no=- 1 1 IN IP4 10.0.0.9\r\ns={key}\r\nc=IN IP4 {group}/32\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\na=rtpmap:97 L24/48000/2\r\n")),
            rtsp: None,
            first_seen: first,
            last_seen: first,
            error: None,
        }
    }

    #[test]
    fn auto_waits_and_never_doubles() {
        let a = Auto { sap: true, ravenna: true, local: false };
        let w = vec![
            wild("ravenna:A", "ravenna", "239.1.1.1", 100.0),
            wild("ravenna:B", "ravenna", "239.1.1.2", 100.0),
            wild("sap:B", "sap", "239.1.1.2", 100.0), // B's device is on SAP already
            wild("sap:C", "sap", "239.1.1.3", 100.0),
        ];
        // Before the wait: no RAVENNA -> SAP; SAP -> RAVENNA at once (C only: B is on RAVENNA)
        assert_eq!(auto_wanted(&w, &[], a, 110.0), vec![("sap:C".to_string(), false, true)]);
        // After the wait: A goes to SAP, B does not (already there)
        assert_eq!(auto_wanted(&w, &[], a, 100.0 + SAP_WAIT), vec![("ravenna:A".to_string(), true, false), ("sap:C".to_string(), false, true)]);
        assert!(auto_wanted(&w, &[], Auto::default(), 1000.0).is_empty(), "AUTO off: nothing");
        assert_eq!(state_letter(&w[0], None, 110.0), "W");
        assert_eq!(state_letter(&w[0], None, 200.0), "");
    }

    fn wrapped_of(w: &Wild) -> Wrapped {
        Wrapped { id: "w1".into(), name: w.name.clone(), from: "sdp".into(), rtsp_source: None, sdp: w.sdp.clone().unwrap(), sap: true, ravenna: true, nmos: false, nmos_at: 0.0, auto: false, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: None }
    }

    #[test]
    fn devices_wrapped_streams_rtsp_and_node() {
        let src = wild("sap:A", "sap", "239.1.1.1", 0.0);
        let mut w = wrapped_of(&src);
        w.sap_sent = true;
        let d = devices_of(&[w], Some(9011), false);
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["w1", "rtsp", "nmos-node"]);
        assert!(d[0].on && d[1].on && !d[2].on);
        assert_eq!((d[0].kind.as_str(), d[0].endpoints[0].as_str()), ("wrapped-stream", "/api/discovery#w1"));
        assert_eq!(d[0].extra["group"], "239.1.1.1");
        assert_eq!(d[1].extra["streams"], 1);
    }

    #[test]
    fn never_a_double() {
        // A device announcing the same stream on both sides (the 32ME, the preMO)
        let both = vec![wild("sap:A", "sap", "239.1.1.1", 0.0), {
            let mut r = wild("ravenna:A", "ravenna", "239.1.1.1", 0.0);
            r.name = "Stage".into();
            r
        }];
        assert!(other_side(&both[0], &both).unwrap().starts_with("on RAVENNA from"));
        assert!(other_side(&both[1], &both).unwrap().starts_with("on SAP from"));
        // A stream only on SAP may be wrapped onto RAVENNA
        let only = vec![wild("sap:B", "sap", "239.1.1.2", 0.0)];
        assert_eq!(other_side(&only[0], &only), None);
        // A wrap of it: a SAP double (the device), RAVENNA free
        let (s, r) = doubles(&wrapped_of(&only[0]), &only);
        assert!(s.unwrap().starts_with("already on SAP from 10.0.0.9"));
        assert_eq!(r, None);
        // A RAVENNA name taken by someone else is a double even on another stream
        let mut other = wild("ravenna:C", "ravenna", "239.9.9.9", 0.0);
        other.name = "sap:B".into();
        let (_, r) = doubles(&wrapped_of(&only[0]), &[other]);
        assert!(r.is_some(), "same Bonjour name");
    }

    #[test]
    fn instance_names() {
        assert_eq!(instance_of("Stage A._ravenna_session._sub._rtsp._tcp.local."), "Stage A");
        assert_eq!(instance_of("32ME\\032STREAM._rtsp._tcp.local."), "32ME STREAM");
    }
}
