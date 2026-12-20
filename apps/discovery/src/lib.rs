// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Discovery: the flow discovery engine, in three columns. The XTM shows it in the DISCOVERY tab.
//!
//! Why: the user must see each stream on the network, and must be able to announce a stream again on the other
//! protocol (the job of ALC NetworX's RAVENNA-2-SAP converter, "RAV2SAP").
//!
//! The columns and the rules:
//! - wild: the sources in the wild, each stream heard on the network. Nothing is made up: only what answered.
//!   - SAP: its own listener on 239.255.255.255 and 224.2.127.254 (:9875). It keeps the raw SDP, and writes each
//!     session as an `.sdp` file in `sdp/` beside the log (WBS_SDP_DIR; empty: off) for VLC and the like.
//!   - RAVENNA sessions: Bonjour _ravenna_session._sub._rtsp._tcp. The SDP comes by RTSP DESCRIBE.
//!   - The devices that announce no stream themselves: NMOS nodes (_nmos-node._tcp) and Dante (_netaudio-arc._udp).
//! - mine: the transmitters that this Tap makes (apps/aes67, native and ipMXL-67-30-gst). They are interpreted and
//!   never listed as wild.
//! - wrapped: the pseudo devices. A wrapped stream is a wild stream, a pasted SDP or an RTSP URL. Discovery
//!   homogenizes its SDP (one SDP form, in the line order that Dante accepts). It announces the stream again on SAP
//!   and / or RAVENNA (Bonjour and this crate's RTSP responder, :9011, WBS_DISCOVERY_RTSP_PORT). The Tap keeps the
//!   wrapped streams in discovery.json beside the log.
//! - doubles: Discovery never announces a wrapped stream on a side where another device already announces the same
//!   stream (group:port) or the same name. That would be a double. On Bonjour, a second record of a device's name
//!   makes the device's record lose its name. Thus:
//!   - → is offered only for a stream that the other side does not have.
//!   - A wrapped stream that is a double is withdrawn, and it tells why.
//!   - The saved wraps wait 35 s after the start (one SAP round) before they are announced again.
//! - nmos: a wrapped stream can also go on NMOS (nmos.rs). This is a read-only IS-04 node (v1.3) with a source, a
//!   flow and a sender for each stream, and their IS-05 transport files. It is on :9012 on each interface
//!   (WBS_NMOS_PORT; the Tap's own API stays on loopback). It is advertised as _nmos-node._tcp while a stream is on
//!   it.
//! - auto: {"sap": each RAVENNA session also on SAP, "ravenna": each SAP session also on RAVENNA, "local": a new
//!   wrapped stream on both}. A RAVENNA session waits 35 s ("W") before it goes on SAP, because its device can
//!   announce it there itself. A stream that is already on the other side is never doubled.
//! - events: the last 200 announcements in and out, newest last (RAV2SAP's message area).
//!
//! Discovery announces only when the install profile allows it (wbs_common::profile: "listen" and "local" announce
//! nothing), and not with WBS_DRY_RUN=1. WBS_DISCOVERY_LIVE=1 announces in all cases. Discovery always listens.
//! What it hears of itself (its own SAP sessions, its own RAVENNA and NMOS records) does not go into the wild list.
//! It lights the UPSTREAM lamp (wbs_common::profile::heard_self): the network carried the announcement there and
//! back.
//!
//! This file holds the state, the lists and the API. Other files:
//! - store.rs: the saved wrapped streams in discovery.json.
//! - wrap.rs: make, change and remove the wrapped streams; the doubles.
//! - sap.rs: the SAP listener and the SAP announcements.
//! - bonjour.rs: the Bonjour browsers and the RAVENNA records.
//! - rtsp.rs: the RTSP responder for the wrapped streams.
//! - owned.rs: the streams that other plugins own (DISTRIBUTION's DA outputs).
//! - announcer.rs: AUTO and the announcer thread.
//! - nmos.rs: the NMOS node (IS-04, IS-05) and its registrar.
//! - plugin.rs: the plugin that connects the crate to the Tap host.
//!
//! API:
//! - GET  /api/discovery: {wild, mine, wrapped, auto, rtsp_port, events}
//! - GET  /api/discovery/export: the wrapped SDPs as a .r2s list ("### ### ###" between them)
//! - POST /api/discovery:
//!   - {"wrap": {"from": <wild key>} | {"sdp": text} | {"rtsp": url}, "name"?, "sap"?, "ravenna"?, "nmos"?}:
//!     make a pseudo device.
//!   - {"id", "sap"?, "ravenna"?, "nmos"?, "name"?, "sdp"?, "remove"?}: change one.
//!   - {"auto": {"sap"?, "ravenna"?, "local"?}}
//!   - {"import": .r2s text}: wrapped streams from a list.

mod announcer;
mod bonjour;
pub mod nmos;
mod owned;
pub mod plugin;
mod rtsp;
mod sap;
mod store;
mod wrap;
/// The SDP helpers. They are a utility crate, because DISTRIBUTION writes SDPs too.
pub use wbs_sdp as sdp;
pub use plugin::plug;

pub use announcer::auto_wanted;
pub use bonjour::instance_of;
pub use owned::{owned_status, put_owned, sources, Owned};
pub use rtsp::rtsp_lookup;
pub use sap::heard_sap;
pub use wrap::{doubles, other_side};

use announcer::announcer;
use bonjour::{browser, bonjour_unregister};
pub(crate) use bonjour::{mdns, mdns_host};
use rtsp::RTSP;
use sap::{sap_listener, send_sap, LISTENING};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use store::{load, save};
use wbs_common::now_f64;
use wbs_plugin::services;
use wrap::{add_wrapped, clean_name, reconcile, remove_wrapped, rename_wrapped, set_announce, set_nmos};

/// The SAP multicast group (RFC 2974, global scope). Why: the listener joins it and the announcements go to it.
const SAP_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 255);
/// The SAP groups listened on: the global scope and the old SAP/SDP group (224.2.127.254), as the AoIP listener does.
/// Why: some devices still announce on the old group only.
const SAP_GROUPS: [Ipv4Addr; 2] = [SAP_GROUP, Ipv4Addr::new(224, 2, 127, 254)];
/// The SAP port. Why: the listener binds it and the announcements go to it.
const SAP_PORT: u16 = 9875;
/// The time between two SAP announcements of one stream, in s. Why: a receiver forgets a session that it does not hear.
const SAP_INTERVAL: f64 = 30.0;
/// The time after which a SAP session that is not heard is gone, in s. Why: RFC 2974 gives 10 announcement intervals.
const SAP_TIMEOUT: f64 = 300.0;
/// The time that a new RAVENNA session waits before AUTO puts it on SAP ("W"), in s.
///
/// Why: the session's device can announce it on SAP itself. One SAP round shows if it does.
pub const SAP_WAIT: f64 = 35.0;
/// The Bonjour type of a RAVENNA session. Why: the browser finds the sessions and the records use it.
const RAVENNA: &str = "_ravenna_session._sub._rtsp._tcp.local.";
/// The Bonjour type of an NMOS node. Why: the browser finds the NMOS nodes.
const NMOS: &str = "_nmos-node._tcp.local.";
/// The Bonjour type of a Dante device. Why: the browser finds the Dante devices.
const DANTE: &str = "_netaudio-arc._udp.local.";
/// The most events that the list keeps. Why: the message area shows the last 200.
const EVENTS: usize = 200;

/// Gives the port of the RTSP responder: WBS_DISCOVERY_RTSP_PORT, default 9011.
///
/// Why: the responder binds it and the RAVENNA records and URLs give it.
pub fn rtsp_port() -> u16 {
    std::env::var("WBS_DISCOVERY_RTSP_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9011)
}

/// Gives the RTSP port of the aes67 transmitters: WBS_AES67_RTSP_PORT, default 9010.
///
/// Why: the browser knows our own transmitters' RAVENNA records by this port.
fn aes67_rtsp_port() -> u16 {
    std::env::var("WBS_AES67_RTSP_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9010)
}

/// Tells if Discovery must only listen and announce nothing: the install profile says so, or WBS_DRY_RUN=1.
/// WBS_DISCOVERY_LIVE=1 announces in all cases (wbs_common::profile::announce_with).
///
/// Why: a Tap installed to listen must put nothing on the network.
fn quiet() -> bool {
    !wbs_common::profile::announce_with(Some("WBS_DISCOVERY_LIVE"))
}

/// Is set while the goodbyes go out (the profile turned announcing off).
///
/// Why: the SAP deletions must pass the quiet gate once, so that the receivers forget the sessions.
static GOODBYE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Takes a change of the install profile. When announcing turns off, it sends the goodbyes (SAP deletions, Bonjour
/// records withdrawn, the NMOS node leaves its registry) and then stays quiet. When announcing turns on, it puts each
/// announcement back. A change of TEST MODE withdraws the wraps (they stay saved), or announces them again.
///
/// Why: the user can change the profile and TEST MODE while the Tap runs (plugin.rs registers this function).
pub fn profile_changed(old: &wbs_common::profile::Gates, new: &wbs_common::profile::Gates) {
    let escape = std::env::var("WBS_DISCOVERY_LIVE").map(|v| v.trim() == "1").unwrap_or(false);
    let was = wbs_common::profile::announce_rule(old.announce, wbs_common::dry_run(), escape);
    let now = wbs_common::profile::announce_rule(new.announce, wbs_common::dry_run(), escape);
    if old.test_mode != new.test_mode && now {
        // TEST MODE: the wraps are withdrawn (and stay saved), or announced again as they were left.
        let mut st = state();
        event(&mut st, format!("TEST MODE {}: the wrapped streams are {}", if new.test_mode { "on" } else { "off" }, if new.test_mode { "back" } else { "held" }));
        for i in 0..st.wrapped.len() {
            reconcile(&mut st, i);
        }
    }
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

/// A source in the wild: a stream or a device that Discovery heard on the network.
///
/// Why: the wild column, AUTO and the doubles all work from this list.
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
    /// Gives the address of its stream ("239.1.2.3:5004"), when it has an SDP.
    ///
    /// Why: two announcements of one stream have the same address. The doubles are found by it.
    pub fn stream(&self) -> Option<String> {
        let f = sdp::facts(self.sdp.as_deref()?);
        Some(format!("{}:{}", f.group?, f.port?))
    }

    /// Gives the source as the wild column shows it. Why: GET /api/discovery lists it.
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
            // RAV2SAP's status letters: "" not translated, "W" waiting, "A" announced.
            "translated": by.map(|w| w.id.clone()),
            // → wraps it: it has an SDP, it is not wrapped, and the other side does not have it.
            "translatable": by.is_none() && self.sdp.is_some() && other_side(self, wild).is_none(),
            "state": state_letter(self, by, now),
            "sdp": self.sdp,
            // the SDP as a file at a URL: VLC / ffplay open it and play the stream
            "sdp_url": self.sdp.as_ref().map(|_| format!("/api/discovery/sdp/{}.sdp", sdp::files::tag(&self.key))),
        })
    }
}

/// Gives the name and SDP of the wild session whose tag (wbs_sdp::files::tag of its key) is `tag`. Why: GET
/// /api/discovery/sdp/<tag>.sdp serves it as an `application/sdp` file, for VLC.
pub fn sdp_of(tag: &str) -> Option<(String, String)> {
    let st = state();
    st.wild.iter().find(|w| sdp::files::tag(&w.key) == tag).and_then(|w| Some((w.name.clone(), w.sdp.clone()?)))
}

/// Gives RAV2SAP's status letter of a source: "A" announced, "W" waiting (a new RAVENNA session), "" not translated.
///
/// Why: the wild column shows the letter, as RAV2SAP did.
fn state_letter(w: &Wild, by: Option<&Wrapped>, now: f64) -> &'static str {
    match by {
        Some(x) if x.sap_sent || x.mdns.is_some() => "A",
        _ if w.protocol == "ravenna" && w.sdp.is_some() && now - w.first_seen < SAP_WAIT => "W",
        _ => "",
    }
}

/// A pseudo device: one stream that this Tap announces again.
///
/// Why: the wrapped column, the announcements and the NMOS node all work from this list.
#[derive(Clone, Debug)]
pub struct Wrapped {
    pub id: String,
    pub name: String,
    /// "sdp", "rtsp" or the wild key that it was made from.
    pub from: String,
    pub rtsp_source: Option<String>,
    /// The homogenized SDP. Its s= line is `name`.
    pub sdp: String,
    pub sap: bool,
    pub ravenna: bool,
    /// On the NMOS node (nmos.rs). `nmos_at` is the time since then (the version of its resources).
    pub nmos: bool,
    pub nmos_at: f64,
    /// Made by AUTO. It goes away with its source.
    pub auto: bool,
    pub version: u32,
    pub mdns: Option<String>,
    /// A SAP announcement is out. A deletion must go out when it stops.
    pub sap_sent: bool,
    /// Why a wanted side is not announced: another device already announces it.
    pub dup: Option<String>,
    pub error: Option<String>,
    /// One of a DA's outputs (dist.rs): the owner's id. It is made from the DA and is not saved by Discovery.
    pub dist: Option<String>,
}

impl Wrapped {
    /// Gives the SAP message id hash: from the id and the version.
    ///
    /// Why: a new version (a rename, a new SDP) is a new SAP announcement. The listener knows our own announcements by
    /// the hash.
    fn hash(&self) -> u16 {
        ((sdp::fnv(&self.id) ^ self.version.wrapping_mul(0x9e37_79b1)) & 0xffff) as u16
    }

    /// Gives the wrapped stream as the wrapped column shows it. Why: GET /api/discovery lists it.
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
            // What is on the wire now. A double is wanted but not sent.
            "on_sap": self.sap_sent,
            "on_ravenna": self.mdns.is_some(),
            "nmos": self.nmos,
            "on_nmos": self.nmos && nmos::live(),
            "nmos_sender": self.nmos.then(|| nmos::ids(self).2),
            "double": self.dup,
            "auto": self.auto,
            "dist": self.dist,
            "rtsp": self.ravenna.then(|| format!("rtsp://{}:{}/by-name/{}", wbs_net::host_v4(), rtsp_port(), sdp::percent_encode(&self.name))),
            "error": self.error,
            "sdp": self.sdp,
        })
    }
}

/// The AUTO switches: RAVENNA → SAP, SAP → RAVENNA, and a new local wrap on both.
///
/// Why: the user can let Discovery translate each stream with no click.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Auto {
    pub sap: bool,
    pub ravenna: bool,
    pub local: bool,
}

/// The state of Discovery: the wild list, the wrapped streams, AUTO, the events and the owned streams.
///
/// Why: the listeners, the browsers, the announcer and the API share this state through one mutex.
struct State {
    wild: Vec<Wild>,
    wrapped: Vec<Wrapped>,
    auto: Auto,
    events: VecDeque<(f64, String)>,
    next_id: u64,
    /// The wrapped streams that other plugins want announced (DISTRIBUTION's DA outputs: owner "dist"), as they last
    /// said.
    owned: Vec<Owned>,
    /// The DAs as discovery.json kept them before DISTRIBUTION had its own file. Discovery writes them back with no
    /// change, so that DISTRIBUTION can still take them over (Distribution.WBSps.ca rust/).
    legacy_dist: Value,
}

/// Locks and gives the state. The first call reads discovery.json. A poisoned lock still gives the state.
///
/// Why: all files of the crate read and write the state through this one call.
fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let (wrapped, auto, next_id, legacy_dist) = load();
        Mutex::new(State { wild: Vec::new(), wrapped, auto, events: VecDeque::new(), next_id, owned: Vec::new(), legacy_dist })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// Adds an event to the list (max. EVENTS) and to the log.
///
/// Why: the message area shows each announcement in and out, as RAV2SAP did.
fn event(st: &mut State, msg: String) {
    wbs_log::info("Discovery", &msg);
    st.events.push_back((now_f64(), msg));
    while st.events.len() > EVENTS {
        st.events.pop_front();
    }
}

/// Gives the wrapped streams on NMOS (none while TEST MODE holds them). Why: the NMOS node's API (nmos.rs) gives
/// these streams.
pub(crate) fn nmos_on() -> Vec<Wrapped> {
    if held() {
        return Vec::new();
    }
    state().wrapped.iter().filter(|w| w.nmos).cloned().collect()
}

/// Tells if TEST MODE is off, so that every wrapped stream is held off the wire (its settings stay).
/// Why: Tap #10, the wraps are test transmitters; reconcile, nmos_on and the POST route ask it.
pub(crate) fn held() -> bool {
    wbs_common::profile::refuse_test_mode().is_some()
}

/// Gives true when this POST /api/discovery body puts a wrap on the wire: a new wrap, or SAP / RAVENNA / NMOS
/// switched on. Why: while TEST MODE is off the route refuses it with 409; a stop or a rename passes.
pub fn would_announce(body: &Map<String, Value>) -> bool {
    let on = |k: &str| body.get(k).and_then(Value::as_bool) == Some(true);
    body.contains_key("wrap") || (body.contains_key("id") && (on("sap") || on("ravenna") || on("nmos")))
}

/// Tells if Discovery must announce nothing (see `quiet`). Why: nmos.rs and plugin.rs read the quiet state.
pub(crate) fn announce_off() -> bool {
    quiet()
}

/// Gives this machine's name. Why: the NMOS node gives it as its label.
pub(crate) fn host_name() -> String {
    sdp::host_name()
}

/// Gives the Tap's own transmitters, as the aes67 app gives them.
///
/// Why: the mine column shows them. They are never wild.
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
                        // A running transmitter is on SAP and RAVENNA.
                        "sap": t["running"], "ravenna": t["running"],
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Gives GET /api/discovery: the three columns, AUTO, the ports, the NMOS mode, the quiet state and the events.
///
/// Why: the DISCOVERY tab polls it.
pub fn status() -> Value {
    let now = now_f64();
    let mine = mine();
    let st = state();
    let mut wild: Vec<&Wild> = st.wild.iter().collect();
    wild.sort_by(|a, b| a.protocol.cmp(b.protocol).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    json!({
        "wild": wild.iter().map(|w| w.json(now, &st.wrapped, &st.wild)).collect::<Vec<_>>(),
        "mine": mine,
        // The DISTRIBUTION tab (/api/dist) shows a DA's outputs. They are not shown twice.
        "wrapped": st.wrapped.iter().filter(|w| w.dist.is_none()).map(|w| w.json()).collect::<Vec<_>>(),
        "auto": {"sap": st.auto.sap, "ravenna": st.auto.ravenna, "local": st.auto.local},
        "rtsp_port": RTSP.get().copied().flatten(),
        "nmos_port": nmos::live().then(nmos::port),
        "nmos": nmos::mode(),
        "listening": LISTENING.get().copied().unwrap_or(false) && wbs_common::profile::receive(),
        // Local only (Tap #9): the Tap does not listen on the network; the face says why the wild list is empty.
        "local_only": !wbs_common::profile::receive(),
        "dry_run": wbs_common::dry_run(),
        // Announcing is allowed now (the install profile, WBS_DRY_RUN, WBS_DISCOVERY_LIVE), and why not.
        "announce": !quiet(),
        "quiet_reason": quiet().then(|| wbs_common::profile::quiet_reason().unwrap_or_else(|| "quiet".into())),
        // TEST MODE off holds every wrap (Tap #10): the reason for the yellow dot alarm, or null.
        "refused": wbs_common::profile::refuse_test_mode(),
        // UPSTREAM: this Tap heard its own announcement come back (wbs_common::profile::heard_self).
        "upstream": wbs_common::profile::upstream(),
        "events": st.events.iter().map(|(t, m)| json!({"t": t, "msg": m})).collect::<Vec<_>>(),
    })
}

/// Gives GET /api/discovery/export: the wrapped SDPs (not a DA's) as a .r2s list.
///
/// Why: the user can keep the list or load it into RAV2SAP or into another Tap ({"import"}).
pub fn export() -> String {
    let st = state();
    sdp::join_ravenna_to_sap_list(&st.wrapped.iter().filter(|w| w.dist.is_none()).map(|w| w.sdp.clone()).collect::<Vec<_>>())
}

/// Does one POST /api/discovery: auto, wrap, import, or a change to one wrapped stream. It gives the new status.
///
/// Why: the DISCOVERY tab makes and changes the pseudo devices with this call.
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
        // Fetch an RTSP URL without the lock.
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
            // Never a double: the other side must not have it.
            if let Some(d) = other_side(&src, &st.wild) {
                return Err(format!("{} is already {d}: wrapping it would announce it twice", src.name));
            }
            // From RAVENNA: SAP by default. From SAP: RAVENNA by default.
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
        for s in sdp::split_ravenna_to_sap_list(text) {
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
                // As in RAV2SAP: the user can edit the SDP only while it is not announced.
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
            st.wrapped[i].auto = false; // The user changed it by hand: keep it.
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

/// Gives Discovery's own devices for GET /api/plugins: each wrapped stream (a pseudo device that this Tap announces
/// on SAP / RAVENNA / NMOS), the RTSP responder (:9011) and the read-only NMOS node (:9012).
///
/// Why: the plugins list shows each instance of each plugin. The wild streams are other devices and are not listed.
/// The call is fast: it reads the state under its lock, and binds or browses nothing.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let wrapped = state().wrapped.clone();
    devices_of(&wrapped, RTSP.get().copied().flatten(), nmos::live())
}

/// Makes the device list from the wrapped streams, the RTSP port and the NMOS state.
///
/// Why: a test can check it with no network.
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
        extra: json!({"port": nmos::port(), "streams": on_nmos, "api": "IS-04 v1.3 + IS-05 (transport files; RX 1-16 connect in full and lab)"}),
    });
    v
}

/// Withdraws each announcement (SAP, RAVENNA, the NMOS node) and gives what was announced.
///
/// Why: the shutdown and the profile's goodbyes must leave nothing on the network.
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

/// Starts the SAP listener, the Bonjour browsers and the announcer. The announcer announces the saved streams again.
///
/// Why: the host calls it when the Tap starts (plugin.rs).
pub fn start() {
    {
        let mut st = state();
        let n = st.wrapped.len();
        event(&mut st, format!("Discovery started: {n} wrapped stream(s) restored, announced after {SAP_WAIT:.0} s unless they are doubles"));
        if !wbs_common::profile::receive() {
            event(&mut st, "Local only: not listening on the network".into());
        }
    }
    // Local only (Tap #9): no SAP listener and no Bonjour browsers. A switch back to a listening profile needs a restart.
    if wbs_common::profile::receive() {
        std::thread::Builder::new().name("discovery-sap".into()).spawn(sap_listener).ok();
        for (ty, p) in [(RAVENNA, "ravenna"), (NMOS, "nmos"), (DANTE, "dante")] {
            std::thread::Builder::new().name(format!("discovery-{p}")).spawn(move || browser(ty, p)).ok();
        }
    }
    std::thread::Builder::new().name("discovery-announce".into()).spawn(announcer).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_follows_the_profile() {
        use wbs_common::profile::{self, Profile};
        // The test process is no dry run, except when the environment says so. Then all stays quiet.
        let dry = wbs_common::dry_run() && std::env::var("WBS_DISCOVERY_LIVE").as_deref() != Ok("1");
        let _g = profile::serial();
        profile::set_unsaved(Profile::Listen);
        assert!(quiet() && announce_off(), "listen announces nothing");
        assert!(nmos::serving().is_none(), "no NMOS node while quiet");
        assert_eq!(status()["local_only"], false, "listen still listens");
        profile::set_unsaved(Profile::Local);
        assert!(quiet());
        assert_eq!(status()["local_only"], true, "local listens to nothing (Tap #9)");
        assert_eq!(status()["listening"], false);
        profile::set_unsaved(Profile::Full);
        assert_eq!(quiet(), dry, "full announces (a dry run does not)");
        assert_eq!(status()["announce"], !dry);
        assert_eq!(status()["local_only"], false);
    }

    /// Checks that TEST MODE off holds the wraps: reconcile puts nothing on the wire (the wanted sides stay), NMOS
    /// lists none, and the route refuses a new wrap or a side switched on with 409 but lets a stop through.
    /// Why: Tap #10. Nothing is sent: everything checked here is held.
    #[test]
    fn test_mode_off_holds_the_wraps() {
        use wbs_common::profile::{self, Profile};
        use wbs_plugin::{Plugin, Reply};
        let _g = profile::serial();
        profile::set_unsaved(Profile::Full);
        profile::set_test_mode_unsaved(false);
        assert!(held());
        let mut st = State { wild: Vec::new(), wrapped: Vec::new(), auto: Auto::default(), events: VecDeque::new(), next_id: 0, owned: Vec::new(), legacy_dist: Value::Null };
        let sdp = wild("x", "sap", "239.9.9.9", 0.0).sdp.unwrap();
        st.wrapped.push(Wrapped {
            id: "W1".into(), name: "HELD".into(), from: "sdp".into(), rtsp_source: None, sdp,
            sap: true, ravenna: true, nmos: false, nmos_at: 0.0, auto: false, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: None,
        });
        reconcile(&mut st, 0);
        let w = &st.wrapped[0];
        assert!(w.sap && w.ravenna, "the wanted sides stay saved");
        assert!(!w.sap_sent && w.mdns.is_none(), "nothing on the wire");
        assert!(nmos_on().is_empty());
        let code = |b: &str| match plugin::Discovery.post("/api/discovery", b) {
            Some(Ok(Reply::Json(c, _))) => c,
            Some(Ok(_)) => 200,
            Some(Err(_)) => 400,
            None => 404,
        };
        assert_eq!(code(r#"{"wrap": {"sdp": "v=0"}}"#), 409);
        assert_eq!(code(r#"{"id": "W1", "sap": true}"#), 409);
        assert!(would_announce(&serde_json::from_str(r#"{"id": "W1", "nmos": true}"#).unwrap()));
        assert!(!would_announce(&serde_json::from_str(r#"{"id": "W1", "sap": false}"#).unwrap()), "a stop passes");
        assert!(!would_announce(&serde_json::from_str(r#"{"auto": {"sap": true}}"#).unwrap()));
        assert_eq!(status()["refused"], profile::TEST_MODE_OFF);
    }

    #[test]
    fn an_owned_copy_is_not_a_double_of_its_source() {
        // A DA output (DISTRIBUTION, owner "dist"): the source's stream with its own session and name.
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
        // A RAVENNA name that another device has is still taken.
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
            wild("sap:B", "sap", "239.1.1.2", 100.0), // B's device is already on SAP.
            wild("sap:C", "sap", "239.1.1.3", 100.0),
        ];
        // Before the wait: no RAVENNA -> SAP. SAP -> RAVENNA at once (C only: B is on RAVENNA).
        assert_eq!(auto_wanted(&w, &[], a, 110.0), vec![("sap:C".to_string(), false, true)]);
        // After the wait: A goes to SAP, B does not (it is already there).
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
        // A device that announces the same stream on both sides (the 32ME, the preMO).
        let both = vec![wild("sap:A", "sap", "239.1.1.1", 0.0), {
            let mut r = wild("ravenna:A", "ravenna", "239.1.1.1", 0.0);
            r.name = "Stage".into();
            r
        }];
        assert!(other_side(&both[0], &both).unwrap().starts_with("on RAVENNA from"));
        assert!(other_side(&both[1], &both).unwrap().starts_with("on SAP from"));
        // A stream that is only on SAP can be wrapped onto RAVENNA.
        let only = vec![wild("sap:B", "sap", "239.1.1.2", 0.0)];
        assert_eq!(other_side(&only[0], &only), None);
        // A wrap of it: a SAP double (the device), RAVENNA free.
        let (s, r) = doubles(&wrapped_of(&only[0]), &only);
        assert!(s.unwrap().starts_with("already on SAP from 10.0.0.9"));
        assert_eq!(r, None);
        // A RAVENNA name that another device has is a double, also on another stream.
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
