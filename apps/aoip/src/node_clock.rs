// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock status of this node, and the list of the nodes of the network with their offset and lock state
//! (XTM.WBSps.ca#280).
//!
//! The Tap does not discipline a clock: the time service of the operating system does that. It measures. The PTP
//! (Precision Time Protocol) sniffer gives the offset of this host's clock from the grandmaster, and this file judges
//! it:
//!
//! - not_used: no PTPv2 grandmaster was heard since the start.
//! - locked: the grandmaster is heard and the offset (the smallest of the last samples) is within
//!   LOCK_LIMIT_NANOSECONDS. The offset counts only when the last Announce of the grandmaster set the ptpTimescale
//!   flag (ptp_announced.rs) and gave the offset of TAI (International Atomic Time) from UTC (Coordinated Universal
//!   Time).
//! - unlocked: a grandmaster was heard, but this node was never locked to it.
//! - lost: this node was locked, and now the grandmaster is silent, or the offset is over the limit or not measured.
//!   This is the loss of lock that raises the alarm.
//!
//! Used by: GET /api/aoip/clock (the node list), the aoip service clock_status (the IS-04 (NMOS (Networked Media Open
//! Specifications) Interface Specification 04) node of Discovery, and the BCP-008 (Best Current Practice 008) status
//! monitors), and ptp_apk.rs, which calls status() each second so that a lock is remembered with no page open.

use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The largest offset of this host's clock from the grandmaster that counts as locked: 1 millisecond.
///
/// Why: a passive listener takes its time stamps in the program, so the measurement has some tens of microseconds of
/// delay and jitter in it. A clock that the time service holds on PTP is well inside 1 millisecond.
pub const LOCK_LIMIT_NANOSECONDS: i64 = 1_000_000;
/// The number of offset samples of which the smallest is taken.
///
/// Why: the network and a busy program only make a datagram arrive late, so each sample is the offset plus a delay that
/// is never negative. The smallest sample holds the least delay, and one late packet does not drop the lock.
const SAMPLES_KEPT: usize = 8;
/// The time between two offset samples. Why: status() has several callers, and each sample must be a new second.
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// An offset whose sample count does not grow for this long is not a measurement any more.
///
/// Why: a grandmaster that stops sends no Sync, but the sniffer keeps its last offset until the clock expires.
const STALE_AFTER: Duration = Duration::from_secs(10);

/// The grandmaster that is heard now, with the offset that the sniffer measured. Why: Tracker::observe takes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Heard {
    pub identity: String,
    pub domain: i64,
    /// This host's clock minus the grandmaster, or None when it cannot be measured.
    pub offset_nanoseconds: Option<i64>,
    /// The number of offset samples that the sniffer took, when it tells.
    pub samples: Option<u64>,
    /// Why a measured offset does not count, when that is so (see `heard_grandmaster`).
    pub not_comparable: Option<&'static str>,
}

/// The message for a grandmaster whose last Announce did not set the ptpTimescale flag.
const ARBITRARY_TIMESCALE: &str = "the grandmaster announces an arbitrary timescale, not PTP time: its offset cannot be judged";
/// The message for a grandmaster whose Announce, with the offset of TAI from UTC, the sniffer did not use yet.
const NO_UTC_OFFSET: &str = "the offset of TAI from UTC is not announced yet";

/// Gives the grandmaster that this node follows, from the "ptp" part of the snapshot.
///
/// Why: the offset counts only when the grandmaster marks its time as the PTP timescale and announced the TAI
/// (International Atomic Time) to UTC (Coordinated Universal Time) offset. Else it holds an unknown number of seconds.
/// `ptp_timescale` is the flag of the grandmaster's last Announce (ptp_announced.rs), where IEEE (Institute of
/// Electrical and Electronics Engineers) 1588 carries it; `utc_offset_applied` tells that the sniffer had the
/// `currentUtcOffset` of an Announce when it took the sample.
pub(crate) fn heard_grandmaster(ptp: &Value, transmit_interface: Option<&str>) -> Option<Heard> {
    let grandmasters = &ptp["grandmasters"];
    let (identity, domain) = crate::pick_ptp_leader(grandmasters, transmit_interface)?;
    let entry = grandmasters.as_array()?.iter().find(|grandmaster| grandmaster["identity"] == identity.as_str() && grandmaster["domain"].as_i64() == Some(domain))?;
    let offset = &entry["ptp_offset"];
    let measured = offset["ptp_minus_ntp_ns"].as_f64();
    let not_comparable = match (measured, offset["ptp_timescale"] == true, offset["utc_offset_applied"] == true) {
        (None, ..) | (Some(_), true, true) => None,
        (Some(_), false, _) => Some(ARBITRARY_TIMESCALE),
        (Some(_), true, false) => Some(NO_UTC_OFFSET),
    };
    let offset_nanoseconds = measured.filter(|_| not_comparable.is_none()).map(|ptp_minus_host| (-ptp_minus_host) as i64);
    // IS-04 wants the identity in small letters.
    Some(Heard { identity: identity.to_lowercase(), domain, offset_nanoseconds, samples: offset["samples"].as_u64(), not_comparable })
}

/// What the node remembers of its clock between two looks. Why: a loss of lock needs the lock that came before it.
#[derive(Default)]
pub(crate) struct Tracker {
    /// The last grandmaster heard: (identity, domain).
    last: Option<(String, i64)>,
    /// True after the first lock. It stays for the life of the program.
    was_locked: bool,
    offsets: VecDeque<i64>,
    sampled: Option<Instant>,
    /// The sniffer's sample count, and when it last grew.
    counted: Option<(u64, Instant)>,
    /// What was published last, and the time (Unix seconds) at which it changed.
    published: (String, Option<String>),
    changed: f64,
}

impl Tracker {
    /// Takes one look at the grandmaster and gives the status of this node's clock.
    ///
    /// Why: status() calls it, and the tests step it in time.
    pub(crate) fn observe(&mut self, heard: Option<Heard>, now: Instant, unix_seconds: f64) -> Value {
        let mut offset = None;
        if let Some(heard) = &heard {
            let grandmaster = (heard.identity.clone(), heard.domain);
            if self.last.as_ref() != Some(&grandmaster) {
                self.offsets.clear();
                self.sampled = None;
                self.counted = None;
                self.last = Some(grandmaster);
            }
            if let Some(samples) = heard.samples {
                if self.counted.map(|(count, _)| count) != Some(samples) {
                    self.counted = Some((samples, now));
                }
            }
            let stale = self.counted.is_some_and(|(_, at)| now.saturating_duration_since(at) > STALE_AFTER);
            match heard.offset_nanoseconds.filter(|_| !stale) {
                Some(sample) => {
                    if self.sampled.is_none_or(|at| now.saturating_duration_since(at) >= SAMPLE_EVERY) {
                        self.sampled = Some(now);
                        self.offsets.push_back(sample);
                        while self.offsets.len() > SAMPLES_KEPT {
                            self.offsets.pop_front();
                        }
                    }
                    offset = self.offsets.iter().copied().min();
                }
                None => self.offsets.clear(),
            }
        } else {
            self.offsets.clear();
            self.sampled = None;
            self.counted = None;
        }
        let locked = offset.is_some_and(|offset| offset.unsigned_abs() <= LOCK_LIMIT_NANOSECONDS as u64);
        self.was_locked |= locked;
        let state = if locked {
            "locked"
        } else if self.was_locked {
            "lost"
        } else if self.last.is_some() {
            "unlocked"
        } else {
            "not_used"
        };
        let identity = self.last.as_ref().map(|(identity, _)| identity.clone());
        let message = match (&identity, &heard, offset) {
            _ if locked => None,
            (None, _, _) => None,
            (Some(identity), None, _) => Some(format!("grandmaster {identity} is not heard")),
            (Some(_), Some(heard), None) => Some(heard.not_comparable.unwrap_or("the offset from the grandmaster is not measured").to_string()),
            (Some(_), Some(_), Some(offset)) => Some(format!("offset {} microseconds is over the limit of {}", offset / 1000, LOCK_LIMIT_NANOSECONDS / 1000)),
        };
        let published = (state.to_string(), identity.clone());
        if self.published != published {
            self.published = published;
            self.changed = unix_seconds;
        }
        json!({
            "state": state, "locked": locked, "grandmaster": identity, "domain": self.last.as_ref().map(|(_, domain)| *domain),
            "offset_nanoseconds": offset, "limit_nanoseconds": LOCK_LIMIT_NANOSECONDS, "message": message, "changed": self.changed,
        })
    }
}

/// The clock memory of this process. Why: there is one host clock.
static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);

/// Gives the clock status of this node now.
///
/// Why: the aoip service and GET /api/aoip/clock give it.
pub fn status() -> Value {
    let snapshot = crate::snapshot();
    let heard = heard_grandmaster(&snapshot["ptp"], crate::host_interface().as_deref());
    let mut tracker = TRACKER.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    tracker.get_or_insert_with(Tracker::default).observe(heard, Instant::now(), wbs_common::now_seconds())
}

/// Gives the row of another node, from its IS-04 node resource and the address it was found at.
///
/// Why: IS-04 tells the reference, the grandmaster and the lock of a node. A Tap also tells its offset and state in
/// its tags.
fn other_row(node: &Value) -> Value {
    let resource = &node["node"];
    let clock = resource["clocks"].as_array().into_iter().flatten().find(|clock| clock["ref_type"] == "ptp");
    let tag = |name: &str| resource["tags"][name][0].as_str();
    let locked = clock.is_some_and(|clock| clock["locked"] == true);
    let state = match clock {
        None => "not_used",
        Some(_) if locked => "locked",
        Some(_) => tag("urn:x-wbs:tag:clock-state").filter(|state| *state == "lost").unwrap_or("unlocked"),
    };
    json!({
        "id": node["id"], "name": node["label"], "address": node["ip"], "local": false, "state": state, "locked": locked,
        "grandmaster": clock.and_then(|clock| clock["gmid"].as_str()).map(str::to_lowercase),
        "offset_nanoseconds": clock.and_then(|_| tag("urn:x-wbs:tag:clock-offset-nanoseconds")).and_then(|text| text.parse::<i64>().ok()),
    })
}

/// Gives the key of a node in the memory of the list: its id, or its address when it tells no id.
fn row_key(row: &Value) -> String {
    row["id"].as_str().or_else(|| row["address"].as_str()).unwrap_or("").to_string()
}

/// The most nodes that the list remembers. Why: a node with a new id at each start must not grow the memory for ever.
const NODES_REMEMBERED: usize = 256;

/// Gives the list of the nodes, this node first, each with its alarm.
///
/// A node raises the alarm when it lost its lock, when it follows PTP but is not locked, when it follows another
/// grandmaster than this node, or when it had a PTP reference and is now missing or has none. A node that never had a
/// PTP reference raises no alarm. `remembered` holds each node that had one.
pub(crate) fn node_rows(local: &Value, local_name: &str, nodes: &[Value], remembered: &mut BTreeMap<String, Value>) -> Vec<Value> {
    let local_grandmaster = local["grandmaster"].as_str();
    let mut own = local.clone();
    own["id"] = Value::Null;
    own["name"] = json!(local_name);
    own["local"] = json!(true);
    own["alarm"] = json!(own["state"] == "lost" || own["state"] == "unlocked");
    let mut rows: Vec<Value> = vec![own];
    let mut present = std::collections::HashSet::new();
    for node in nodes {
        let mut row = other_row(node);
        let key = row_key(&row);
        present.insert(key.clone());
        if row["state"] == "not_used" {
            if remembered.contains_key(&key) {
                row["state"] = json!("lost");
                row["message"] = json!("it has no PTP reference any more");
            }
        } else if remembered.len() < NODES_REMEMBERED || remembered.contains_key(&key) {
            remembered.insert(key, row.clone());
        }
        let differs = local_grandmaster.is_some() && row["grandmaster"].as_str().is_some_and(|grandmaster| Some(grandmaster) != local_grandmaster);
        if differs {
            row["message"] = json!("it follows another grandmaster than this node");
        }
        row["alarm"] = json!(row["state"] == "lost" || row["state"] == "unlocked" || differs);
        rows.push(row);
    }
    for (_, last) in remembered.iter().filter(|(key, _)| !present.contains(*key)) {
        let mut row = last.clone();
        row["state"] = json!("missing");
        row["locked"] = json!(false);
        row["offset_nanoseconds"] = Value::Null;
        row["message"] = json!("the node does not answer any more");
        row["alarm"] = json!(true);
        rows.push(row);
    }
    rows
}

/// Gives GET /api/aoip/clock: {nodes: [{name, address, local, state, locked, grandmaster, offset_nanoseconds, alarm,
/// message}], alarms, limit_nanoseconds, flows: [{id, label, sample_rate, written, slips, overruns, underruns,
/// drift_parts_per_million, window_seconds}]}. The nodes are this node and each NMOS node that the Tap found; the
/// flows are this node's own (flow_clock.rs).
///
/// Why: the XTM (Ward-Beck XTM console) lists each node with its offset and lock state.
pub fn report() -> Value {
    static REMEMBERED: Mutex<BTreeMap<String, Value>> = Mutex::new(BTreeMap::new());
    let local = status();
    let nodes = wbs_plugin::services::nmos().nodes();
    let rows = node_rows(&local, &wbs_sdp::host_name(), &nodes, &mut REMEMBERED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    let alarms = rows.iter().filter(|row| row["alarm"] == true).count();
    json!({"nodes": rows, "alarms": alarms, "limit_nanoseconds": LOCK_LIMIT_NANOSECONDS, "flows": crate::flow_clock::sample()})
}

/// The unit tests of the lock rules and of the node list.
#[cfg(test)]
mod tests {
    use super::*;

    fn heard(offset: Option<i64>, samples: u64) -> Option<Heard> {
        Some(Heard { identity: "aa-bb".into(), domain: 0, offset_nanoseconds: offset, samples: Some(samples), not_comparable: None })
    }

    #[test]
    fn a_pulled_grandmaster_is_a_loss_of_lock() {
        let (mut tracker, start) = (Tracker::default(), Instant::now());
        let at = |second: u64| start + Duration::from_secs(second);
        assert_eq!(tracker.observe(None, at(0), 0.0)["state"], "not_used");
        let locked = tracker.observe(heard(Some(20_000), 1), at(1), 1.0);
        assert_eq!((locked["state"].as_str(), locked["locked"].as_bool()), (Some("locked"), Some(true)));
        assert_eq!(locked["offset_nanoseconds"], 20_000);
        let lost = tracker.observe(None, at(2), 2.0);
        assert_eq!((lost["state"].as_str(), lost["grandmaster"].as_str(), lost["changed"].as_f64()), (Some("lost"), Some("aa-bb"), Some(2.0)));
        assert_eq!(tracker.observe(heard(Some(10_000), 2), at(3), 3.0)["state"], "locked", "it comes back");
    }

    #[test]
    fn a_silent_grandmaster_is_lost_before_the_clock_table_drops_it() {
        let (mut tracker, start) = (Tracker::default(), Instant::now());
        let at = |second: u64| start + Duration::from_secs(second);
        assert_eq!(tracker.observe(heard(Some(1_000), 7), at(0), 0.0)["state"], "locked");
        assert_eq!(tracker.observe(heard(Some(1_000), 7), at(10), 10.0)["state"], "locked");
        assert_eq!(tracker.observe(heard(Some(1_000), 7), at(11), 11.0)["state"], "lost");
    }

    #[test]
    fn one_late_packet_keeps_the_lock_and_a_wrong_clock_never_locks() {
        let (mut tracker, start) = (Tracker::default(), Instant::now());
        let at = |second: u64| start + Duration::from_secs(second);
        for second in 0..3 {
            tracker.observe(heard(Some(5_000), second), at(second), 0.0);
        }
        assert_eq!(tracker.observe(heard(Some(9_000_000), 3), at(3), 0.0)["state"], "locked");
        for second in 4..12 {
            tracker.observe(heard(Some(9_000_000), second), at(second), 0.0);
        }
        assert_eq!(tracker.observe(heard(Some(9_000_000), 12), at(12), 0.0)["state"], "lost", "each sample is late: the clock is off");
        let mut wrong = Tracker::default();
        assert_eq!(wrong.observe(heard(Some(37_000_000_000), 1), at(0), 0.0)["state"], "unlocked");
        assert_eq!(wrong.observe(None, at(1), 0.0)["state"], "unlocked", "no lock, so no loss of lock");
    }

    #[test]
    fn the_offset_counts_only_on_the_ptp_timescale() {
        let ptp = |timescale: bool| {
            json!({"grandmasters": [{"version": 2, "domain": 0, "identity": "AA-BB", "network": "aes67", "priority1": 1,
                "ptp_offset": {"ptp_minus_ntp_ns": -1500.0, "ptp_timescale": timescale, "utc_offset_applied": true, "samples": 3}}]})
        };
        let heard = heard_grandmaster(&ptp(true), None).unwrap();
        assert_eq!((heard.identity.as_str(), heard.offset_nanoseconds, heard.samples), ("aa-bb", Some(1500), Some(3)));
        let arbitrary = heard_grandmaster(&ptp(false), None).unwrap();
        assert_eq!((arbitrary.offset_nanoseconds, arbitrary.not_comparable), (None, Some(ARBITRARY_TIMESCALE)));
        let status = Tracker::default().observe(Some(arbitrary), Instant::now(), 0.0);
        assert_eq!((status["state"].as_str(), status["message"].as_str()), (Some("unlocked"), Some(ARBITRARY_TIMESCALE)));
        assert_eq!(heard_grandmaster(&json!({"grandmasters": []}), None), None);
    }

    #[test]
    fn each_node_is_listed_and_a_missing_one_alarms() {
        let node = |id: &str, clock: Value| json!({"id": id, "label": id, "ip": "192.0.2.1", "node": {"clocks": [clock], "tags": {"urn:x-wbs:tag:clock-offset-nanoseconds": ["2000"]}}});
        let locked = node("one", json!({"name": "clk0", "ref_type": "ptp", "gmid": "aa-bb", "locked": true}));
        let other = node("two", json!({"name": "clk0", "ref_type": "ptp", "gmid": "cc-dd", "locked": true}));
        let plain = node("three", json!({"name": "clk0", "ref_type": "internal"}));
        let local = json!({"state": "locked", "locked": true, "grandmaster": "aa-bb", "offset_nanoseconds": 10});
        let mut remembered = BTreeMap::new();
        let rows = node_rows(&local, "here", &[locked.clone(), other, plain.clone()], &mut remembered);
        let alarms: Vec<(&str, bool)> = rows.iter().map(|row| (row["name"].as_str().unwrap(), row["alarm"] == true)).collect();
        assert_eq!(alarms, [("here", false), ("one", false), ("two", true), ("three", false)]);
        assert_eq!(rows[1]["offset_nanoseconds"], 2000);
        let rows = node_rows(&local, "here", &[plain], &mut remembered);
        let states: Vec<(&str, &str)> = rows.iter().map(|row| (row["name"].as_str().unwrap(), row["state"].as_str().unwrap())).collect();
        assert_eq!(states, [("here", "locked"), ("three", "not_used"), ("one", "missing"), ("two", "missing")]);
    }
}
