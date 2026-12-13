// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the listeners heard: the SAP sessions, the PTP clocks, the SIP messages and the state of each listener
//! (`Registry`), and its JSON snapshot.
//!
//! Why a separate file: to keep and age what the network says is one job, apart from the sockets and the parsers.
//! listen.rs, ptp_apk.rs and ptp_mqtt.rs write into the registry; lib.rs reads its snapshot.

use crate::{apk_mode, config, iface, parse_ptp, parse_sap, parse_sip, py, sockets_mode};
use crate::{PTP_EXPIRY_S, PTP_GROUP, PTP_PORTS, SAP_EXPIRY_S, SAP_GROUPS, SIP_GROUP, SIP_MAX_ENTRIES};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The state of one listener: listening, error, groups, packet count and joins.
///
/// Why: the snapshot shows each listener's state, so that the user sees a listener that cannot bind or join.
#[derive(Debug, Clone)]
pub(crate) struct ListenerState {
    pub(crate) listening: bool,
    pub(crate) error: Option<String>,
    pub(crate) groups: Vec<String>,
    pub(crate) packets: u64,
    pub(crate) joined_interfaces: Vec<String>,
    pub(crate) join_errors: Vec<String>,
}

impl ListenerState {
    /// Makes the state of a listener on `groups` that does not listen yet. Why: `Registry::new`.
    fn new(groups: Vec<String>) -> Self {
        ListenerState { listening: false, error: None, groups, packets: 0, joined_interfaces: vec![], join_errors: vec![] }
    }
    /// Gives the state as a JSON object in the key order of the Python port. Why: the snapshot contract.
    fn public(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("listening".into(), json!(self.listening));
        m.insert("error".into(), json!(self.error));
        m.insert("groups".into(), json!(self.groups));
        m.insert("packets".into(), json!(self.packets));
        m.insert("joined_interfaces".into(), json!(self.joined_interfaces));
        m.insert("join_errors".into(), json!(self.join_errors));
        m
    }
}

/// A map in insertion order, with the semantics of a Python dict. An update keeps the position; a remove and an
/// insert put the item at the end.
///
/// Why: the snapshot lists the sessions, clocks and messages in the order of the Python port.
#[derive(Debug, Clone, Default)]
pub(crate) struct OrderedMap<K: PartialEq, V> {
    pub(crate) items: Vec<(K, V)>,
}

impl<K: PartialEq, V> OrderedMap<K, V> {
    /// Gives the value of `k` to change. Why: the handlers update an entry in place.
    fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.items.iter_mut().find(|(kk, _)| kk == k).map(|(_, v)| v)
    }
    /// Gives the value of `k`. Why: the handlers look for an entry.
    fn get(&self, k: &K) -> Option<&V> {
        self.items.iter().find(|(kk, _)| kk == k).map(|(_, v)| v)
    }
    /// Sets the value of `k`. A new key goes at the end. Why: as `dict[k] = v` in Python.
    fn insert(&mut self, k: K, v: V) {
        match self.get_mut(&k) {
            Some(slot) => *slot = v,
            None => self.items.push((k, v)),
        }
    }
    /// Removes `k`. Why: a SAP deletion.
    fn remove(&mut self, k: &K) {
        self.items.retain(|(kk, _)| kk != k);
    }
    /// Gives the number of entries. Why: the SIP list has a maximum.
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }
    /// Gives the values in order. Why: the snapshot.
    fn values(&self) -> impl Iterator<Item = &V> {
        self.items.iter().map(|(_, v)| v)
    }
    /// Removes each entry. Why: `Registry::clear`.
    fn clear(&mut self) {
        self.items.clear();
    }
}

/// The state of the PTP source of the MQTT or APK mode: connected, error, fix, events, messages, updated.
///
/// Why: the APK sniffer and the MQTT client write it; the snapshot shows it as the "ptp" listener.
#[derive(Debug, Clone, Default)]
pub(crate) struct MqttState {
    pub(crate) connected: bool,
    pub(crate) error: Option<String>,
    /// The built-in sniffer only: the runtime prompt when it cannot hear the wire.
    pub(crate) fix: Option<Value>,
    /// The built-in sniffer only: what changed, newest last (`ptp_events`).
    pub(crate) events: std::collections::VecDeque<Value>,
    pub(crate) messages: u64,
    pub(crate) updated: Option<f64>,
}

/// All that the listeners heard on the multicast groups (Python: the module-level dicts).
///
/// Why: the receive threads write into one registry, and the snapshot reads it. The tests make their own registry.
pub struct Registry {
    pub(crate) sap: ListenerState,
    pub(crate) sap_sessions: OrderedMap<(String, u16), Map<String, Value>>,
    pub(crate) ptp: ListenerState,
    pub(crate) ptp_errors: BTreeMap<u16, String>,
    pub(crate) ptp_bound: BTreeSet<u16>,
    pub(crate) ptp_clocks: OrderedMap<(i64, Value, String), Map<String, Value>>,
    pub(crate) sip: ListenerState,
    pub(crate) sip_messages: OrderedMap<(String, Value), Map<String, Value>>,
    pub(crate) mqtt: MqttState,
    pub(crate) mqtt_rows: Vec<Value>,
    /// None = use AOIP_PTP_MODE. Some(true) = sockets. Some(false) = mqtt (the tests).
    pub(crate) ptp_sockets_override: Option<bool>,
}

/// Gives an empty registry. Why: clippy asks for `Default` beside `new`.
impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    /// Makes an empty registry, with each listener not listening. Why: the global registry and the tests.
    pub fn new() -> Self {
        Registry {
            sap: ListenerState::new(SAP_GROUPS.iter().map(|(g, p)| format!("{g}:{p}")).collect()),
            sap_sessions: OrderedMap::default(),
            ptp: ListenerState::new(PTP_PORTS.iter().map(|p| format!("{PTP_GROUP}:{p}")).collect()),
            ptp_errors: BTreeMap::new(),
            ptp_bound: BTreeSet::new(),
            ptp_clocks: OrderedMap::default(),
            sip: ListenerState::new(vec![format!("{}:{}", SIP_GROUP.0, SIP_GROUP.1)]),
            sip_messages: OrderedMap::default(),
            mqtt: MqttState::default(),
            mqtt_rows: vec![],
            ptp_sockets_override: None,
        }
    }

    /// Sets the PTP source to sockets (true) or MQTT (false). Why: the tests (Python sets al.PTP_MODE = "sockets").
    pub fn set_ptp_sockets_mode(&mut self, sockets: bool) {
        self.ptp_sockets_override = Some(sockets);
    }

    /// Removes each session, clock and message. Why: the tests start from an empty registry.
    pub fn clear(&mut self) {
        self.sap_sessions.clear();
        self.ptp_clocks.clear();
        self.sip_messages.clear();
    }

    /// Gives true when the PTP source is the sockets. Why: the snapshot shows the clocks of that source.
    fn ptp_sockets(&self) -> bool {
        self.ptp_sockets_override.unwrap_or_else(sockets_mode)
    }

    /// Adds, updates or removes a SAP session from one SAP packet. A bad packet does nothing.
    ///
    /// Why: the SAP listener calls it for each packet. A session counts its announcements. A deletion removes the
    /// session by its key or by its o= line.
    pub fn handle_sap(&mut self, data: &[u8], src_ip: &str, now: f64) {
        let pkt = match parse_sap(data) {
            Ok(p) => p,
            Err(_) => return,
        };
        let origin_ip = pkt["origin_ip"].as_str().unwrap_or("").to_string();
        let hash = pkt["msg_id_hash"].as_u64().unwrap_or(0) as u16;
        let key = (origin_ip.clone(), hash);
        // The Tap hears its own announcement: the UPSTREAM lamp. The session stays in the list, marked "own".
        if !pkt["deletion"].as_bool().unwrap_or(false) && origin_ip == wbs_net::host_v4().to_string() {
            wbs_common::profile::heard_self("sap");
        }
        if pkt["deletion"].as_bool().unwrap_or(false) {
            self.sap_sessions.remove(&key);
            // A deletion can have a different hash. Thus also compare the o= line.
            let origin = pkt["sdp"].get("origin").cloned().unwrap_or(Value::Null);
            if py::truthy(&origin) {
                self.sap_sessions.items.retain(|(_, s)| s.get("origin") != Some(&origin));
            }
            return;
        }
        let sdp = match pkt["sdp"].as_object() {
            Some(s) => s,
            None => return,
        };
        let mut s = sdp.clone();
        s.insert("id".into(), json!(format!("{}#{:04x}", origin_ip, hash)));
        s.insert("origin_ip".into(), json!(origin_ip));
        s.insert("source_ip".into(), json!(src_ip));
        s.insert("last_seen".into(), json!(now));
        let count = self
            .sap_sessions
            .get(&key)
            .and_then(|p| p.get("announce_count"))
            .and_then(|v| v.as_i64())
            .map(|c| c + 1)
            .unwrap_or(1);
        s.insert("announce_count".into(), json!(count));
        self.sap_sessions.insert(key, s);
    }

    /// Adds or updates a PTP clock from one PTP message (sockets mode). A bad message does nothing.
    ///
    /// Why: the PTP listener calls it for each packet. The clock counts its messages and keeps the announce or
    /// sync data (grandmaster, priority, class).
    pub fn handle_ptp(&mut self, data: &[u8], src_ip: &str, now: f64) {
        let m = match parse_ptp(data) {
            Ok(m) => m,
            Err(_) => return,
        };
        let version = m["version"].as_i64().unwrap_or(0);
        let domain = if version == 2 { m["domain"].clone() } else { m["subdomain"].clone() };
        let cid = m["clock_identity"].as_str().unwrap_or("").to_string();
        let key = (version, domain.clone(), cid.clone());
        if self.ptp_clocks.get(&key).is_none() {
            let mut c = Map::new();
            c.insert("clock_identity".into(), json!(cid));
            c.insert("version".into(), json!(version));
            c.insert("domain".into(), domain);
            c.insert("source_ip".into(), json!(src_ip));
            c.insert("network".into(), json!(if version == 1 { "dante" } else { "ravenna/aes67" }));
            c.insert("grandmaster_identity".into(), Value::Null);
            c.insert("is_grandmaster".into(), json!(false));
            for k in ["priority1", "priority2", "clock_class", "clock_accuracy", "offset_scaled_log_variance", "steps_removed", "time_source"] {
                c.insert(k.into(), Value::Null);
            }
            for k in ["sync_count", "follow_up_count", "delay_req_count", "announce_count", "other_count"] {
                c.insert(k.into(), json!(0));
            }
            c.insert("last_message".into(), Value::Null);
            c.insert("last_seen".into(), json!(now));
            self.ptp_clocks.insert(key.clone(), c);
        }
        let c = self.ptp_clocks.get_mut(&key).expect("clock just inserted");
        c.insert("source_ip".into(), json!(src_ip));
        c.insert("last_seen".into(), json!(now));
        c.insert("last_message".into(), m["message_name"].clone());
        let name = m["message_name"].as_str().unwrap_or("");
        let counter = match name {
            "Sync" => "sync_count",
            "Follow_Up" => "follow_up_count",
            "Delay_Req" => "delay_req_count",
            "Announce" => "announce_count",
            _ => "other_count",
        };
        let n = c.get(counter).and_then(|v| v.as_i64()).unwrap_or(0);
        c.insert(counter.into(), json!(n + 1));
        if let Some(a) = m.get("announce").and_then(|a| a.as_object()) {
            for f in ["priority1", "priority2", "clock_class", "clock_accuracy", "offset_scaled_log_variance", "steps_removed", "time_source", "grandmaster_identity"] {
                c.insert(f.into(), a[f].clone());
            }
            c.insert("is_grandmaster".into(), json!(a["grandmaster_identity"] == m["clock_identity"]));
        }
        if let Some(s) = m.get("sync").and_then(|s| s.as_object()) {
            if name == "Sync" {
                c.insert("grandmaster_identity".into(), s["grandmaster_identity"].clone());
                c.insert("steps_removed".into(), s["steps_removed"].clone());
                c.insert("clock_class".into(), s["grandmaster_stratum"].clone());
                c.insert("clock_identifier".into(), s["grandmaster_identifier"].clone());
                c.insert("grandmaster_preferred".into(), s["grandmaster_preferred"].clone());
                c.insert("is_grandmaster".into(), json!(s["grandmaster_identity"] == m["clock_identity"]));
            }
        }
    }

    /// Adds or updates a SIP entry from one SIP message. A bad message does nothing.
    ///
    /// Why: the SIP listener calls it for each packet. The oldest entries go when there are more than
    /// SIP_MAX_ENTRIES.
    pub fn handle_sip(&mut self, data: &[u8], src_ip: &str, now: f64) {
        let m = match parse_sip(data) {
            Ok(m) => m,
            Err(_) => return,
        };
        let method = m["method"].as_str().unwrap_or("").to_string();
        let key = (method.clone(), m["from"].clone());
        if self.sip_messages.get(&key).is_none() {
            let mut e = Map::new();
            e.insert("method".into(), json!(method));
            e.insert("from".into(), m["from"].clone());
            e.insert("count".into(), json!(0));
            self.sip_messages.insert(key.clone(), e);
        }
        let e = self.sip_messages.get_mut(&key).expect("entry just inserted");
        for (k, src) in [("to", "to"), ("call_id", "call_id"), ("contact", "contact"), ("user_agent", "user_agent"), ("start_line", "start_line")] {
            e.insert(k.into(), m[src].clone());
        }
        e.insert("source_ip".into(), json!(src_ip));
        e.insert("last_seen".into(), json!(now));
        let n = e.get("count").and_then(|v| v.as_i64()).unwrap_or(0);
        e.insert("count".into(), json!(n + 1));
        if self.sip_messages.len() > SIP_MAX_ENTRIES {
            let excess = self.sip_messages.len() - SIP_MAX_ENTRIES;
            let mut order: Vec<(f64, usize)> = self
                .sip_messages
                .items
                .iter()
                .enumerate()
                .map(|(i, (_, e))| (e["last_seen"].as_f64().unwrap_or(0.0), i))
                .collect();
            order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let drop: HashSet<usize> = order.iter().take(excess).map(|(_, i)| *i).collect();
            let mut i = 0;
            self.sip_messages.items.retain(|_| {
                let keep = !drop.contains(&i);
                i += 1;
                keep
            });
        }
    }

    /// Removes the SAP sessions and PTP clocks that are older than their expiry. Why: each snapshot first prunes.
    fn prune(&mut self, now: f64) {
        let age = |m: &Map<String, Value>| now - m.get("last_seen").and_then(|v| v.as_f64()).unwrap_or(0.0);
        // `!(a > b)` keeps NaN ages, as the Python comparison does.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        self.sap_sessions.items.retain(|(_, s)| !(age(s) > SAP_EXPIRY_S));
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        self.ptp_clocks.items.retain(|(_, c)| !(age(c) > PTP_EXPIRY_S));
    }

    /// Gives the "ptp" part of the snapshot from the rows of the APK sniffer or of the MQTT topic.
    ///
    /// Why: in the APK and MQTT modes, the clocks come from the rows, not from the sockets.
    fn ptp_mqtt_snapshot(&self, now: f64) -> Value {
        let cfg = config();
        let online: Vec<&Value> = self.mqtt_rows.iter().filter(|c| c["online"].as_bool().unwrap_or(false)).collect();
        let mut gms: Vec<Value> = online
            .iter()
            .filter(|c| {
                // A PTPv1 (Dante) master does not announce a GM role. The clock that sends Sync is the master.
                c["is_grandmaster"].as_bool().unwrap_or(false)
                    || (c["version"].as_i64() == Some(1) && c["sync_count"].as_i64().unwrap_or(0) > 0)
            })
            .map(|c| {
                let mut g = Map::new();
                g.insert("version".into(), c["version"].clone());
                g.insert("domain".into(), c["domain"].clone());
                g.insert("network".into(), c["network"].clone());
                g.insert("identity".into(), c["clock_identity"].clone());
                g.insert("source_ip".into(), c["source_ip"].clone());
                g.insert("priority1".into(), c["priority1"].clone());
                g.insert("sync_health".into(), c["sync_health"].clone());
                g.insert("interface".into(), c["interface"].clone());
                g.insert("ptp_offset".into(), c["ptp_offset"].clone());
                Value::Object(g)
            })
            .collect();
        gms.sort_by(|a, b| {
            let ka = (a["version"].as_i64().unwrap_or(0), py::str_of(&a["domain"]), a["priority1"].as_i64().unwrap_or(999));
            let kb = (b["version"].as_i64().unwrap_or(0), py::str_of(&b["domain"]), b["priority1"].as_i64().unwrap_or(999));
            ka.cmp(&kb)
        });
        let upd = self.mqtt.updated;
        let upd_v = upd.map(|u| json!(u)).unwrap_or(Value::Null);
        let clocks: Vec<Value> = self
            .mqtt_rows
            .iter()
            .map(|c| {
                let mut d = c.as_object().cloned().unwrap_or_default();
                d.insert("age_s".into(), Value::Null);
                d.insert("last_seen".into(), upd_v.clone());
                Value::Object(d)
            })
            .collect();
        let mut m = Map::new();
        m.insert("listening".into(), json!(self.mqtt.connected));
        m.insert("error".into(), json!(self.mqtt.error));
        // A set mode (the tests) means the MQTT source. Else use AOIP_PTP_MODE.
        if self.ptp_sockets_override.is_none() && apk_mode() {
            m.insert("mode".into(), json!("apk-ptp"));
            m.insert("source".into(), json!("apk-ptp"));
            m.insert("groups".into(), json!([format!("{PTP_GROUP}:319"), format!("{PTP_GROUP}:320"), "gPTP 0x88F7"]));
            m.insert("fix".into(), self.mqtt.fix.clone().unwrap_or(Value::Null));
            m.insert("events".into(), Value::Array(self.mqtt.events.iter().cloned().collect()));
        } else {
            m.insert("mode".into(), json!("passive"));
            m.insert("source".into(), json!(format!("mqtt://{}:{}", cfg.mqtt_host, cfg.mqtt_port)));
            m.insert("groups".into(), json!([cfg.ptp_topic]));
            m.insert("fix".into(), Value::Null);
            m.insert("events".into(), json!([]));
        }
        m.insert("packets".into(), json!(self.mqtt.messages));
        m.insert("joined_interfaces".into(), json!([]));
        m.insert("join_errors".into(), json!([]));
        m.insert("bound_ports".into(), json!([]));
        m.insert(
            "updated_age_s".into(),
            match upd {
                Some(u) if u != 0.0 => json!(py::round(now - u, 1)),
                _ => Value::Null,
            },
        );
        m.insert("clocks".into(), Value::Array(clocks));
        m.insert("grandmasters".into(), Value::Array(gms));
        Value::Object(m)
    }

    /// Gives all that the registry heard as JSON at the time `now` (Python: snapshot()).
    ///
    /// Why: `snapshot` calls it. The tests give a fixed time. `dante` marks the PTPv2 clocks of Dante devices.
    pub fn snapshot_at(&mut self, now: f64, dante: &HashSet<String>) -> Value {
        self.prune(now);
        let age = |m: &Map<String, Value>| py::round(now - m.get("last_seen").and_then(|v| v.as_f64()).unwrap_or(0.0), 1);
        let by_age = |v: &mut Vec<Value>| {
            v.sort_by(|a, b| a["age_s"].as_f64().unwrap_or(0.0).partial_cmp(&b["age_s"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
        };

        let mut sap = self.sap.public();
        let mut sessions: Vec<Value> = self
            .sap_sessions
            .values()
            .map(|s| {
                let mut d = s.clone();
                d.insert("age_s".into(), json!(age(s)));
                Value::Object(d)
            })
            .collect();
        by_age(&mut sessions);
        sap.insert("sessions".into(), Value::Array(sessions));

        let mut ptp = self.ptp.public();
        ptp.insert("listening".into(), json!(!self.ptp_bound.is_empty()));
        ptp.insert("bound_ports".into(), json!(self.ptp_bound.iter().collect::<Vec<_>>()));
        let mut clocks: Vec<Map<String, Value>> = self
            .ptp_clocks
            .values()
            .map(|c| {
                let mut d = c.clone();
                if d["version"].as_i64() == Some(2) && d["source_ip"].as_str().map(|ip| dante.contains(ip)).unwrap_or(false) {
                    d.insert("network".into(), json!("dante (aes67 mode)"));
                }
                d.insert("age_s".into(), json!(age(c)));
                d
            })
            .collect();
        let ckey = |c: &Map<String, Value>| {
            (c["version"].as_i64().unwrap_or(0), py::str_of(&c["domain"]), c["clock_identity"].as_str().unwrap_or("").to_string())
        };
        clocks.sort_by_key(|a| ckey(a));

        // The grandmasters, by (version, domain), made in the order of last_seen.
        let mut by_last: Vec<&Map<String, Value>> = clocks.iter().collect();
        by_last.sort_by(|a, b| {
            a["last_seen"].as_f64().unwrap_or(0.0).partial_cmp(&b["last_seen"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut gms: OrderedMap<(i64, Value), Value> = OrderedMap::default();
        for c in by_last {
            let gid = &c["grandmaster_identity"];
            if !py::truthy(gid) {
                continue;
            }
            let ver = c["version"].as_i64().unwrap_or(0);
            let gm_clock = clocks.iter().rev().find(|o| {
                o["version"].as_i64() == Some(ver) && o["domain"] == c["domain"] && &o["clock_identity"] == gid
            });
            let src = gm_clock.unwrap_or(c);
            let mut g = Map::new();
            g.insert("version".into(), json!(ver));
            g.insert("domain".into(), c["domain"].clone());
            g.insert("network".into(), src["network"].clone());
            g.insert("identity".into(), gid.clone());
            g.insert(
                "source_ip".into(),
                if gm_clock.is_some() || c["is_grandmaster"].as_bool().unwrap_or(false) { src["source_ip"].clone() } else { Value::Null },
            );
            g.insert("announced_by".into(), c["source_ip"].clone());
            gms.insert((ver, c["domain"].clone()), Value::Object(g));
        }
        let mut gm_list: Vec<(i64, String, Value)> =
            gms.items.into_iter().map(|((v, d), g)| (v, py::str_of(&d), g)).collect();
        gm_list.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        ptp.insert("clocks".into(), Value::Array(clocks.into_iter().map(Value::Object).collect()));
        ptp.insert("grandmasters".into(), Value::Array(gm_list.into_iter().map(|(_, _, g)| g).collect()));
        ptp.insert("mode".into(), json!("sockets"));
        let ptp = if self.ptp_sockets() { Value::Object(ptp) } else { self.ptp_mqtt_snapshot(now) };

        let mut sip = self.sip.public();
        let mut msgs: Vec<Value> = self
            .sip_messages
            .values()
            .map(|e| {
                let mut d = e.clone();
                d.insert("age_s".into(), json!(age(e)));
                Value::Object(d)
            })
            .collect();
        by_age(&mut msgs);
        sip.insert("messages".into(), Value::Array(msgs));

        let mut out = Map::new();
        out.insert("iface".into(), json!(iface()));
        out.insert("sap".into(), Value::Object(sap));
        out.insert("ptp".into(), ptp);
        out.insert("sip".into(), Value::Object(sip));
        Value::Object(out)
    }
}

/// Gives the global registry, locked. A poisoned lock gives its value.
///
/// Why: the receive threads and the snapshot share one registry.
pub(crate) fn registry() -> MutexGuard<'static, Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry::new())).lock().unwrap_or_else(|e| e.into_inner())
}

