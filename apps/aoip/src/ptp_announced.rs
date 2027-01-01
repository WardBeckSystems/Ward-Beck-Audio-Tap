// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What each PTP (Precision Time Protocol) clock told of its timescale in its last Announce (XTM.WBSps.ca#280).
//!
//! Why a separate file: the lock of this node rests on it. IEEE (Institute of Electrical and Electronics Engineers)
//! 1588 gives the ptpTimescale flag a meaning in the Announce only. The sniffer crate (apkaudio-ptp) reads the flag
//! from the Sync, where a conforming grandmaster such as linuxptp leaves it clear, so its `ptp_timescale` was false
//! for ever and this node could not lock. The Tap therefore reads the flag here, from the Announce, and does not use
//! the crate's field. ptp_apk.rs feeds `hear` with each message that it admits, and asks `by_row` each second.
//!
//! The offset of TAI (International Atomic Time) from UTC (Coordinated Universal Time) is not read here: the crate
//! already takes `currentUtcOffset` from the Announce and tells it as `utc_offset_applied`.

use apkaudio_ptp::flow::PortKey;
use apkaudio_ptp::message::{format_clock_id, PtpMessage, FLAG_PTP_TIMESCALE};
use serde_json::Value;
use std::collections::HashMap;

/// The ptpTimescale flag of the last Announce of each clock port.
///
/// Why by clock port: the port that sends the Sync is the port that sends the Announce, so one clock on an arbitrary
/// timescale does not change the verdict on another clock of the same domain.
#[derive(Default)]
pub(crate) struct AnnouncedTimescales {
    told: HashMap<PortKey, bool>,
}

impl AnnouncedTimescales {
    /// Notes the flag of `message` when it is an Announce. Each other message changes nothing.
    pub(crate) fn hear(&mut self, message: &PtpMessage) {
        if message.announce.is_some() {
            self.told.insert(PortKey::of(message), message.flags & FLAG_PTP_TIMESCALE != 0);
        }
    }

    /// Forgets each clock port that `keep` does not name. Why: a clock that left the table must not stay here.
    pub(crate) fn retain(&mut self, keep: impl Fn(&PortKey) -> bool) {
        self.told.retain(|key, _| keep(key));
    }

    /// Gives the flags under the key of the clock rows of the sniffer's snapshot (see `row_key`).
    pub(crate) fn by_row(&self) -> HashMap<String, bool> {
        self.told
            .iter()
            .map(|(key, on_ptp_timescale)| (key_text(&format_clock_id(&key.clock_identity), u64::from(key.port_number), u64::from(key.domain), key.variant.label()), *on_ptp_timescale))
            .collect()
    }
}

/// Makes the key text of one clock port: the identity, its own port number, the domain and the variant.
fn key_text(clock_identity: &str, port_number: u64, domain: u64, variant: &str) -> String {
    format!("{clock_identity}/{port_number}/{domain}/{variant}")
}

/// Gives the key of one clock row of the sniffer's snapshot, as `by_row` writes it. None for a row with a field missing.
pub(crate) fn row_key(clock: &Value) -> Option<String> {
    Some(key_text(clock["clock_id"].as_str()?, clock["port"].as_u64()?, clock["domain"].as_u64()?, clock["variant"].as_str()?))
}

/// The unit tests: the lock of this node against a grandmaster that sets ptpTimescale as the standard says.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_clock::{heard_grandmaster, Tracker};
    use crate::ptp_apk::apk_rows;
    use crate::ptp_rows::parse_ptp_discovery;
    use apkaudio_ptp::diagnostics::Diagnostics;
    use apkaudio_ptp::message::{parse, Variant};
    use apkaudio_ptp::monitor::{ClockTable, Meta, Transports};
    use apkaudio_ptp::report::{snapshot_json, Counters};
    use serde_json::json;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    const GRANDMASTER: [u8; 8] = [0x00, 0x1D, 0xC1, 0xFF, 0xFE, 0x0E, 0x10, 0x64];
    /// The seconds that TAI is ahead of UTC, as the Announce of the tests tells it.
    const UTC_OFFSET_SECONDS: u64 = 37;
    /// How late the Sync of the tests comes to this host: 250 microseconds.
    const LATE: Duration = Duration::from_micros(250);

    /// Makes the 34 octets of a PTPv2 header from GRANDMASTER, port 1. `flag_octet_1` is the second octet of
    /// flagField, where ptpTimescale is 0x08; twoStep is in the first octet.
    fn header(message_type: u8, two_step: bool, flag_octet_1: u8, sequence: u16) -> Vec<u8> {
        let mut payload = vec![0u8; 34];
        (payload[0], payload[1]) = (message_type, 0x02);
        (payload[6], payload[7]) = (if two_step { 0x02 } else { 0x00 }, flag_octet_1);
        payload[20..28].copy_from_slice(&GRANDMASTER);
        payload[28..30].copy_from_slice(&1u16.to_be_bytes());
        payload[30..32].copy_from_slice(&sequence.to_be_bytes());
        payload
    }

    /// Writes messageLength into the header and reads the octets as PTPv2 over UDP (User Datagram Protocol).
    fn parsed(mut payload: Vec<u8>) -> PtpMessage {
        let length = payload.len() as u16;
        payload[2..4].copy_from_slice(&length.to_be_bytes());
        parse(&payload, Variant::V2Udp).unwrap()
    }

    /// Makes an Announce in which GRANDMASTER names itself, with `flag_octet_1` and currentUtcOffset 37.
    fn announce(flag_octet_1: u8) -> PtpMessage {
        let mut payload = header(0x0B, false, flag_octet_1, 1);
        let mut body = vec![0u8; 30];
        body[10..12].copy_from_slice(&(UTC_OFFSET_SECONDS as i16).to_be_bytes());
        (body[13], body[14]) = (128, 6);
        body[19..27].copy_from_slice(&GRANDMASTER);
        payload.extend_from_slice(&body);
        parsed(payload)
    }

    /// Makes a Sync (0x0) or a Follow_Up (0x8) that carries the time `origin` on the PTP timescale.
    fn timed(message_type: u8, two_step: bool, flag_octet_1: u8, origin: Duration) -> PtpMessage {
        let mut payload = header(message_type, two_step, flag_octet_1, 7);
        payload.extend_from_slice(&origin.as_secs().to_be_bytes()[2..8]);
        payload.extend_from_slice(&origin.subsec_nanos().to_be_bytes());
        parsed(payload)
    }

    /// Feeds `messages` to the sniffer's own table and diagnostics and to the Tap's watch of the Announces, as
    /// `run_ptp_apk` does, and gives the state of this node's clock with the offset that it judged.
    fn judged(messages: &[(PtpMessage, SystemTime)]) -> (String, Option<i64>, Value) {
        let (status, row_offset) = judged_status(messages);
        (status["state"].as_str().unwrap().to_string(), status["offset_nanoseconds"].as_i64(), row_offset)
    }

    /// As `judged`, with the whole status of this node's clock.
    fn judged_status(messages: &[(PtpMessage, SystemTime)]) -> (Value, Value) {
        let (mut table, mut diagnostics, mut announced) = (ClockTable::default(), Diagnostics::default(), AnnouncedTimescales::default());
        for (message, wall) in messages {
            let metadata = Meta { source: "192.0.2.7".into(), port: Some(319), interface: "test0".into(), at: Instant::now(), wall: *wall };
            table.record(message, &metadata);
            announced.hear(message);
            diagnostics.observe(message, &metadata);
        }
        let transports = Transports { udp: Vec::new(), layer_2: None, interfaces: Vec::new(), problems: Vec::new() };
        let snapshot: Value = serde_json::from_str(&snapshot_json(&table, &diagnostics, &transports, &Counters::default(), 1.0)).unwrap();
        let timescales = announced.by_row();
        let rows = parse_ptp_discovery(&apk_rows(&snapshot, &|_| None, &|clock| row_key(clock).and_then(|key| timescales.get(&key).copied()))).unwrap();
        let row = &rows[0];
        // The registry copies these fields of a grandmaster's row into the "grandmasters" of the snapshot.
        let ptp = json!({"grandmasters": [{"version": row["version"], "domain": row["domain"], "network": row["network"],
            "identity": row["clock_identity"], "priority1": row["priority1"], "ptp_offset": row["ptp_offset"]}]});
        let status = Tracker::default().observe(heard_grandmaster(&ptp, None), Instant::now(), 0.0);
        (status, row["ptp_offset"].clone())
    }

    /// Gives the Announce with `announce_flag`, then a two-step Sync and its Follow_Up with `sync_flag`. The Sync left
    /// the grandmaster at the wall time of this host, and came LATE.
    fn two_step_exchange(announce_flag: u8, sync_flag: u8) -> Vec<(PtpMessage, SystemTime)> {
        let departure = SystemTime::now();
        let origin = departure.duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(UTC_OFFSET_SECONDS);
        vec![
            (announce(announce_flag), departure),
            (timed(0x0, true, sync_flag, Duration::ZERO), departure + LATE),
            (timed(0x8, false, sync_flag, origin), departure + 2 * LATE),
        ]
    }

    #[test]
    fn a_conforming_grandmaster_locks_with_the_flag_in_the_announce_only() {
        let (state, offset, row_offset) = judged(&two_step_exchange(0x08, 0x00));
        assert_eq!((state.as_str(), offset), ("locked", Some(250_000)));
        assert_eq!((row_offset["ptp_timescale"].as_bool(), row_offset["utc_offset_applied"].as_bool()), (Some(true), Some(true)));
    }

    #[test]
    fn a_one_step_sync_locks_with_the_flag_in_the_announce_only() {
        let departure = SystemTime::now();
        let origin = departure.duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(UTC_OFFSET_SECONDS);
        let (state, offset, _) = judged(&[(announce(0x08), departure), (timed(0x0, false, 0x00, origin), departure + LATE)]);
        assert_eq!((state.as_str(), offset), ("locked", Some(250_000)));
    }

    #[test]
    fn an_arbitrary_timescale_is_not_taken_as_ptp_time() {
        // The Announce says ARB (arbitrary timescale). The flag on the Sync means nothing, set or clear.
        for sync_flag in [0x00, 0x08] {
            let (state, offset, row_offset) = judged(&two_step_exchange(0x00, sync_flag));
            assert_eq!((state.as_str(), offset), ("unlocked", None), "Sync flag octet {sync_flag:#04x}");
            assert_eq!(row_offset["ptp_timescale"], false);
        }
        let message = judged_status(&two_step_exchange(0x00, 0x00)).0["message"].as_str().unwrap().to_string();
        assert!(message.contains("arbitrary timescale"), "{message}");
    }

    #[test]
    fn no_announce_is_no_ptp_time() {
        let exchange = two_step_exchange(0x08, 0x08);
        let (state, offset, row_offset) = judged(&exchange[1..]);
        assert_eq!((state.as_str(), offset), ("unlocked", None));
        assert_eq!((row_offset["ptp_timescale"].as_bool(), row_offset["utc_offset_applied"].as_bool()), (Some(false), Some(false)));
    }

    #[test]
    fn a_clock_that_left_is_forgotten_and_the_last_announce_counts() {
        let mut announced = AnnouncedTimescales::default();
        announced.hear(&announce(0x08));
        announced.hear(&timed(0x0, true, 0x00, Duration::ZERO));
        assert_eq!(announced.by_row().get("00:1D:C1:FF:FE:0E:10:64/1/0/PTPv2/UDP"), Some(&true), "a Sync changes nothing: {:?}", announced.by_row());
        announced.hear(&announce(0x00));
        assert_eq!(announced.by_row().values().collect::<Vec<_>>(), [&false]);
        announced.retain(|_| false);
        assert!(announced.by_row().is_empty());
    }
}
