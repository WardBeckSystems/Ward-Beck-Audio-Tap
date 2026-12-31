// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the listeners heard: the SAP (Session Announcement Protocol) sessions, the PTP (Precision Time Protocol) clocks, the SIP messages and the state of each listener
//! (`Registry`), and its JSON (JavaScript Object Notation) snapshot.
//!
//! Why a separate file: to keep and age what the network says is one job, apart from the sockets and the parsers.
//! listen.rs, ptp_apk.rs and ptp_mqtt.rs write into the registry; lib.rs reads its snapshot.

use crate::{apk_mode, configuration, interface_address, parse_ptp, parse_sap, parse_sip, sockets_mode};
use crate::{PTP_EXPIRY_SECONDS, PTP_GROUP, PTP_PORTS, SAP_EXPIRY_SECONDS, SAP_GROUPS, SIP_GROUP, SIP_MAXIMUM_ENTRIES};
use crate::{PTP_MAXIMUM_CLOCKS, PTP_SOURCE_BURST, PTP_SOURCE_PER_SECOND};
use crate::{SAP_MAXIMUM_SESSIONS, SAP_MAXIMUM_SESSIONS_PER_SOURCE, SAP_SOURCE_BURST, SAP_SOURCE_PER_SECOND};
use wbs_sdp::limit::SourceLimiter;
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
        let mut object = Map::new();
        object.insert("listening".into(), json!(self.listening));
        object.insert("error".into(), json!(self.error));
        object.insert("groups".into(), json!(self.groups));
        object.insert("packets".into(), json!(self.packets));
        object.insert("joined_interfaces".into(), json!(self.joined_interfaces));
        object.insert("join_errors".into(), json!(self.join_errors));
        object
    }
}

/// A map in insertion order, with the semantics of a Python dict. An update keeps the position; a remove and an
/// insert put the item at the end.
///
/// Why: the snapshot lists the sessions, clocks and messages in the order of the Python port.
#[derive(Debug, Clone, Default)]
pub(crate) struct OrderedMap<Key: PartialEq, Entry> {
    pub(crate) items: Vec<(Key, Entry)>,
}

impl<Key: PartialEq, Entry> OrderedMap<Key, Entry> {
    /// Gives the value of `key` to change. Why: the handlers update an entry in place.
    fn get_mutable(&mut self, key: &Key) -> Option<&mut Entry> {
        self.items.iter_mut().find(|(item_key, _)| item_key == key).map(|(_, value)| value)
    }
    /// Gives the value of `key`. Why: the handlers look for an entry.
    fn get(&self, key: &Key) -> Option<&Entry> {
        self.items.iter().find(|(item_key, _)| item_key == key).map(|(_, value)| value)
    }
    /// Sets the value of `key`. A new key goes at the end. Why: as `dict[k] = v` in Python.
    fn insert(&mut self, key: Key, value: Entry) {
        match self.get_mutable(&key) {
            Some(slot) => *slot = value,
            None => self.items.push((key, value)),
        }
    }
    /// Removes `key`. Why: a SAP deletion.
    fn remove(&mut self, key: &Key) {
        self.items.retain(|(item_key, _)| item_key != key);
    }
    /// Gives the number of entries. Why: the SIP list has a maximum.
    pub(crate) fn entry_count(&self) -> usize {
        self.items.len()
    }
    /// Gives the values in order. Why: the snapshot.
    fn values(&self) -> impl Iterator<Item = &Entry> {
        self.items.iter().map(|(_, value)| value)
    }
    /// Removes each entry. Why: `Registry::clear`.
    fn clear(&mut self) {
        self.items.clear();
    }
}

/// The state of the PTP source of the MQTT (Message Queuing Telemetry Transport) or APK (APK.audio (the two-rack APK.audio layout and site)) mode: connected, error, fix, events, messages, updated.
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
    sap_limiter: SourceLimiter,
    ptp_limiter: SourceLimiter,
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
            sap: ListenerState::new(SAP_GROUPS.iter().map(|(group, port)| format!("{group}:{port}")).collect()),
            sap_sessions: OrderedMap::default(),
            sap_limiter: SourceLimiter::new(SAP_SOURCE_BURST, SAP_SOURCE_PER_SECOND),
            ptp_limiter: SourceLimiter::new(PTP_SOURCE_BURST, PTP_SOURCE_PER_SECOND),
            ptp: ListenerState::new(PTP_PORTS.iter().map(|port| format!("{PTP_GROUP}:{port}")).collect()),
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
    /// session by its key or by its o= line. A sender that sends too fast loses packets (before they are unpacked),
    /// and a full list takes no new session.
    pub fn handle_sap(&mut self, data: &[u8], source_address: &str, now: f64) {
        if !self.sap_limiter.admit(source_address, now) {
            return;
        }
        let packet = match parse_sap(data) {
            Ok(parsed) => parsed,
            Err(_) => return,
        };
        let origin_ip = packet["origin_ip"].as_str().unwrap_or("").to_string();
        let hash = packet["msg_id_hash"].as_u64().unwrap_or(0) as u16;
        let key = (origin_ip.clone(), hash);
        // The Tap hears its own announcement: the UPSTREAM lamp. The session stays in the list, marked "own".
        if !packet["deletion"].as_bool().unwrap_or(false) && origin_ip == wbs_net::host_ip_version_4().to_string() {
            wbs_common::profile::heard_self("sap");
        }
        if packet["deletion"].as_bool().unwrap_or(false) {
            self.sap_sessions.remove(&key);
            // A deletion can have a different hash. Thus also compare the o= line.
            let origin = packet["sdp"].get("origin").cloned().unwrap_or(Value::Null);
            if wbs_values::is_switched_on(&origin) {
                self.sap_sessions.items.retain(|(_, session)| session.get("origin") != Some(&origin));
            }
            return;
        }
        let sdp = match packet["sdp"].as_object() {
            Some(session) => session,
            None => return,
        };
        if self.sap_sessions.get(&key).is_none() && !self.sap_has_room(source_address) {
            // The list is pruned at each snapshot only, thus old sessions can still hold the places.
            self.prune(now);
            if !self.sap_has_room(source_address) {
                return;
            }
        }
        let mut session = sdp.clone();
        session.insert("id".into(), json!(format!("{}#{:04x}", origin_ip, hash)));
        session.insert("origin_ip".into(), json!(origin_ip));
        session.insert("source_ip".into(), json!(source_address));
        session.insert("last_seen".into(), json!(now));
        let count = self
            .sap_sessions
            .get(&key)
            .and_then(|parsed| parsed.get("announce_count"))
            .and_then(|value| value.as_i64())
            .map(|count_so_far| count_so_far + 1)
            .unwrap_or(1);
        session.insert("announce_count".into(), json!(count));
        self.sap_sessions.insert(key, session);
    }

    /// Tells if the list can take one more session of `source_address`. Why: `handle_sap` keeps the list bounded.
    fn sap_has_room(&self, source_address: &str) -> bool {
        self.sap_sessions.entry_count() < SAP_MAXIMUM_SESSIONS
            && self.sap_sessions.values().filter(|session| session.get("source_ip").and_then(|value| value.as_str()) == Some(source_address)).count()
                < SAP_MAXIMUM_SESSIONS_PER_SOURCE
    }

    /// Adds or updates a PTP clock from one PTP message (sockets mode). A bad message does nothing.
    ///
    /// Why: the PTP listener calls it for each packet. The clock counts its messages and keeps the announce or
    /// sync data (grandmaster, priority, class).
    pub fn handle_ptp(&mut self, data: &[u8], source_address: &str, now: f64) {
        if !self.ptp_limiter.admit(source_address, now) {
            return;
        }
        let message = match parse_ptp(data) {
            Ok(message) => message,
            Err(_) => return,
        };
        let version = message["version"].as_i64().unwrap_or(0);
        let domain = if version == 2 { message["domain"].clone() } else { message["subdomain"].clone() };
        let clock_identity = message["clock_identity"].as_str().unwrap_or("").to_string();
        let key = (version, domain.clone(), clock_identity.clone());
        if self.ptp_clocks.get(&key).is_none() {
            if self.ptp_clocks.entry_count() >= PTP_MAXIMUM_CLOCKS {
                self.prune(now);
                if self.ptp_clocks.entry_count() >= PTP_MAXIMUM_CLOCKS {
                    return;
                }
            }
            let mut clock = Map::new();
            clock.insert("clock_identity".into(), json!(clock_identity));
            clock.insert("version".into(), json!(version));
            clock.insert("domain".into(), domain);
            clock.insert("source_ip".into(), json!(source_address));
            clock.insert("network".into(), json!(if version == 1 { "dante" } else { "ravenna/aes67" }));
            clock.insert("grandmaster_identity".into(), Value::Null);
            clock.insert("is_grandmaster".into(), json!(false));
            for key_name in ["priority1", "priority2", "clock_class", "clock_accuracy", "offset_scaled_log_variance", "steps_removed", "time_source"] {
                clock.insert(key_name.into(), Value::Null);
            }
            for key_name in ["sync_count", "follow_up_count", "delay_req_count", "announce_count", "other_count"] {
                clock.insert(key_name.into(), json!(0));
            }
            clock.insert("last_message".into(), Value::Null);
            clock.insert("last_seen".into(), json!(now));
            self.ptp_clocks.insert(key.clone(), clock);
        }
        let clock = self.ptp_clocks.get_mutable(&key).expect("clock just inserted");
        clock.insert("source_ip".into(), json!(source_address));
        clock.insert("last_seen".into(), json!(now));
        clock.insert("last_message".into(), message["message_name"].clone());
        let name = message["message_name"].as_str().unwrap_or("");
        let counter = match name {
            "Sync" => "sync_count",
            "Follow_Up" => "follow_up_count",
            "Delay_Req" => "delay_req_count",
            "Announce" => "announce_count",
            _ => "other_count",
        };
        let count = clock.get(counter).and_then(|value| value.as_i64()).unwrap_or(0);
        clock.insert(counter.into(), json!(count + 1));
        if let Some(announce) = message.get("announce").and_then(|announce| announce.as_object()) {
            for field in ["priority1", "priority2", "clock_class", "clock_accuracy", "offset_scaled_log_variance", "steps_removed", "time_source", "grandmaster_identity"] {
                clock.insert(field.into(), announce[field].clone());
            }
            clock.insert("is_grandmaster".into(), json!(announce["grandmaster_identity"] == message["clock_identity"]));
        }
        if let Some(sync) = message.get("sync").and_then(|sync| sync.as_object()) {
            if name == "Sync" {
                clock.insert("grandmaster_identity".into(), sync["grandmaster_identity"].clone());
                clock.insert("steps_removed".into(), sync["steps_removed"].clone());
                clock.insert("clock_class".into(), sync["grandmaster_stratum"].clone());
                clock.insert("clock_identifier".into(), sync["grandmaster_identifier"].clone());
                clock.insert("grandmaster_preferred".into(), sync["grandmaster_preferred"].clone());
                clock.insert("is_grandmaster".into(), json!(sync["grandmaster_identity"] == message["clock_identity"]));
            }
        }
    }

    /// Adds or updates a SIP entry from one SIP message. A bad message does nothing.
    ///
    /// Why: the SIP listener calls it for each packet. The oldest entries go when there are more than
    /// SIP_MAX_ENTRIES.
    pub fn handle_sip(&mut self, data: &[u8], source_address: &str, now: f64) {
        let message = match parse_sip(data) {
            Ok(message) => message,
            Err(_) => return,
        };
        let method = message["method"].as_str().unwrap_or("").to_string();
        let key = (method.clone(), message["from"].clone());
        if self.sip_messages.get(&key).is_none() {
            let mut entry = Map::new();
            entry.insert("method".into(), json!(method));
            entry.insert("from".into(), message["from"].clone());
            entry.insert("count".into(), json!(0));
            self.sip_messages.insert(key.clone(), entry);
        }
        let entry = self.sip_messages.get_mutable(&key).expect("entry just inserted");
        for (key_name, source_key) in [("to", "to"), ("call_id", "call_id"), ("contact", "contact"), ("user_agent", "user_agent"), ("start_line", "start_line")] {
            entry.insert(key_name.into(), message[source_key].clone());
        }
        entry.insert("source_ip".into(), json!(source_address));
        entry.insert("last_seen".into(), json!(now));
        let count = entry.get("count").and_then(|value| value.as_i64()).unwrap_or(0);
        entry.insert("count".into(), json!(count + 1));
        if self.sip_messages.entry_count() > SIP_MAXIMUM_ENTRIES {
            let excess = self.sip_messages.entry_count() - SIP_MAXIMUM_ENTRIES;
            let mut order: Vec<(f64, usize)> = self
                .sip_messages
                .items
                .iter()
                .enumerate()
                .map(|(index, (_, entry))| (entry["last_seen"].as_f64().unwrap_or(0.0), index))
                .collect();
            order.sort_by(|first, second| first.0.partial_cmp(&second.0).unwrap_or(std::cmp::Ordering::Equal));
            let drop: HashSet<usize> = order.iter().take(excess).map(|(_, index)| *index).collect();
            let mut index = 0;
            self.sip_messages.items.retain(|_| {
                let keep = !drop.contains(&index);
                index += 1;
                keep
            });
        }
    }

    /// Removes the SAP sessions and PTP clocks that are older than their expiry. Why: each snapshot first prunes.
    fn prune(&mut self, now: f64) {
        let age = |entry: &Map<String, Value>| now - entry.get("last_seen").and_then(|value| value.as_f64()).unwrap_or(0.0);
        // `!(a > b)` keeps NaN ages, as the Python comparison does.
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        self.sap_sessions.items.retain(|(_, session)| !(age(session) > SAP_EXPIRY_SECONDS));
        #[allow(clippy::neg_cmp_op_on_partial_ord)]
        self.ptp_clocks.items.retain(|(_, clock)| !(age(clock) > PTP_EXPIRY_SECONDS));
    }

    /// Gives the "ptp" part of the snapshot from the rows of the APK sniffer or of the MQTT topic.
    ///
    /// Why: in the APK and MQTT modes, the clocks come from the rows, not from the sockets.
    fn ptp_mqtt_snapshot(&self, now: f64) -> Value {
        let configuration_now = configuration();
        let online: Vec<&Value> = self.mqtt_rows.iter().filter(|clock| clock["online"].as_bool().unwrap_or(false)).collect();
        let mut grandmasters: Vec<Value> = online
            .iter()
            .filter(|clock| {
                // A PTPv1 (Dante) master does not announce a GM role. The clock that sends Sync is the master.
                clock["is_grandmaster"].as_bool().unwrap_or(false)
                    || (clock["version"].as_i64() == Some(1) && clock["sync_count"].as_i64().unwrap_or(0) > 0)
            })
            .map(|clock| {
                let mut grandmaster = Map::new();
                grandmaster.insert("version".into(), clock["version"].clone());
                grandmaster.insert("domain".into(), clock["domain"].clone());
                grandmaster.insert("network".into(), clock["network"].clone());
                grandmaster.insert("identity".into(), clock["clock_identity"].clone());
                grandmaster.insert("source_ip".into(), clock["source_ip"].clone());
                grandmaster.insert("priority1".into(), clock["priority1"].clone());
                grandmaster.insert("sync_health".into(), clock["sync_health"].clone());
                grandmaster.insert("interface".into(), clock["interface"].clone());
                grandmaster.insert("ptp_offset".into(), clock["ptp_offset"].clone());
                Value::Object(grandmaster)
            })
            .collect();
        grandmasters.sort_by(|first, second| {
            let first_key = (first["version"].as_i64().unwrap_or(0), wbs_values::text_of(&first["domain"]), first["priority1"].as_i64().unwrap_or(999));
            let second_key = (second["version"].as_i64().unwrap_or(0), wbs_values::text_of(&second["domain"]), second["priority1"].as_i64().unwrap_or(999));
            first_key.cmp(&second_key)
        });
        let updated = self.mqtt.updated;
        let updated_value = updated.map(|updated_time| json!(updated_time)).unwrap_or(Value::Null);
        let clocks: Vec<Value> = self
            .mqtt_rows
            .iter()
            .map(|clock| {
                let mut row = clock.as_object().cloned().unwrap_or_default();
                row.insert("age_s".into(), Value::Null);
                row.insert("last_seen".into(), updated_value.clone());
                Value::Object(row)
            })
            .collect();
        let mut object = Map::new();
        object.insert("listening".into(), json!(self.mqtt.connected));
        object.insert("error".into(), json!(self.mqtt.error));
        // A set mode (the tests) means the MQTT source. Else use AOIP_PTP_MODE.
        if self.ptp_sockets_override.is_none() && apk_mode() {
            object.insert("mode".into(), json!("apk-ptp"));
            object.insert("source".into(), json!("apk-ptp"));
            object.insert("groups".into(), json!([format!("{PTP_GROUP}:319"), format!("{PTP_GROUP}:320"), "gPTP 0x88F7"]));
            object.insert("fix".into(), self.mqtt.fix.clone().unwrap_or(Value::Null));
            object.insert("events".into(), Value::Array(self.mqtt.events.iter().cloned().collect()));
        } else {
            object.insert("mode".into(), json!("passive"));
            object.insert("source".into(), json!(format!("mqtt://{}:{}", configuration_now.mqtt_host, configuration_now.mqtt_port)));
            object.insert("groups".into(), json!([configuration_now.ptp_topic]));
            object.insert("fix".into(), Value::Null);
            object.insert("events".into(), json!([]));
        }
        object.insert("packets".into(), json!(self.mqtt.messages));
        object.insert("joined_interfaces".into(), json!([]));
        object.insert("join_errors".into(), json!([]));
        object.insert("bound_ports".into(), json!([]));
        object.insert(
            "updated_age_s".into(),
            match updated {
                Some(updated_time) if updated_time != 0.0 => json!(wbs_values::round_to_places(now - updated_time, 1)),
                _ => Value::Null,
            },
        );
        object.insert("clocks".into(), Value::Array(clocks));
        object.insert("grandmasters".into(), Value::Array(grandmasters));
        Value::Object(object)
    }

    /// Gives all that the registry heard as JSON at the time `now` (Python: snapshot()).
    ///
    /// Why: `snapshot` calls it. The tests give a fixed time. `dante` marks the PTPv2 clocks of Dante devices.
    pub fn snapshot_at(&mut self, now: f64, dante: &HashSet<String>) -> Value {
        self.prune(now);
        let age = |entry: &Map<String, Value>| wbs_values::round_to_places(now - entry.get("last_seen").and_then(|list| list.as_f64()).unwrap_or(0.0), 1);
        let by_age = |list: &mut Vec<Value>| {
            list.sort_by(|first, second| first["age_s"].as_f64().unwrap_or(0.0).partial_cmp(&second["age_s"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
        };

        let mut sap = self.sap.public();
        let mut sessions: Vec<Value> = self
            .sap_sessions
            .values()
            .map(|session| {
                let mut row = session.clone();
                row.insert("age_s".into(), json!(age(session)));
                Value::Object(row)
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
            .map(|clock| {
                let mut row = clock.clone();
                if row["version"].as_i64() == Some(2) && row["source_ip"].as_str().map(|ip| dante.contains(ip)).unwrap_or(false) {
                    row.insert("network".into(), json!("dante (aes67 mode)"));
                }
                row.insert("age_s".into(), json!(age(clock)));
                row
            })
            .collect();
        let clock_key = |clock: &Map<String, Value>| {
            (clock["version"].as_i64().unwrap_or(0), wbs_values::text_of(&clock["domain"]), clock["clock_identity"].as_str().unwrap_or("").to_string())
        };
        clocks.sort_by_key(|first| clock_key(first));

        // The grandmasters, by (version, domain), made in the order of last_seen.
        let mut by_last: Vec<&Map<String, Value>> = clocks.iter().collect();
        by_last.sort_by(|first, second| {
            first["last_seen"].as_f64().unwrap_or(0.0).partial_cmp(&second["last_seen"].as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut grandmasters: OrderedMap<(i64, Value), Value> = OrderedMap::default();
        for clock in by_last {
            let grandmaster_identity = &clock["grandmaster_identity"];
            if !wbs_values::is_switched_on(grandmaster_identity) {
                continue;
            }
            let version = clock["version"].as_i64().unwrap_or(0);
            let gm_clock = clocks.iter().rev().find(|other| {
                other["version"].as_i64() == Some(version) && other["domain"] == clock["domain"] && &other["clock_identity"] == grandmaster_identity
            });
            let source = gm_clock.unwrap_or(clock);
            let mut grandmaster = Map::new();
            grandmaster.insert("version".into(), json!(version));
            grandmaster.insert("domain".into(), clock["domain"].clone());
            grandmaster.insert("network".into(), source["network"].clone());
            grandmaster.insert("identity".into(), grandmaster_identity.clone());
            grandmaster.insert(
                "source_ip".into(),
                if gm_clock.is_some() || clock["is_grandmaster"].as_bool().unwrap_or(false) { source["source_ip"].clone() } else { Value::Null },
            );
            grandmaster.insert("announced_by".into(), clock["source_ip"].clone());
            grandmasters.insert((version, clock["domain"].clone()), Value::Object(grandmaster));
        }
        let mut gm_list: Vec<(i64, String, Value)> =
            grandmasters.items.into_iter().map(|((version, domain), grandmaster)| (version, wbs_values::text_of(&domain), grandmaster)).collect();
        gm_list.sort_by(|first, second| (first.0, &first.1).cmp(&(second.0, &second.1)));
        ptp.insert("clocks".into(), Value::Array(clocks.into_iter().map(Value::Object).collect()));
        ptp.insert("grandmasters".into(), Value::Array(gm_list.into_iter().map(|(_, _, grandmaster)| grandmaster).collect()));
        ptp.insert("mode".into(), json!("sockets"));
        let ptp = if self.ptp_sockets() { Value::Object(ptp) } else { self.ptp_mqtt_snapshot(now) };

        let mut sip = self.sip.public();
        let mut messages: Vec<Value> = self
            .sip_messages
            .values()
            .map(|message| {
                let mut row = message.clone();
                row.insert("age_s".into(), json!(age(message)));
                Value::Object(row)
            })
            .collect();
        by_age(&mut messages);
        sip.insert("messages".into(), Value::Array(messages));

        let mut out = Map::new();
        out.insert("iface".into(), json!(interface_address()));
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
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::new())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

