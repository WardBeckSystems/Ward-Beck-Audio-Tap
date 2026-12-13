// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTPv1 (IEEE 1588-2002) and PTPv2 (IEEE 1588-2008) wire parsers.
//!
//! Why a separate file: to decode a PTP message is one job, apart from the socket and the registry.
//! registry.rs calls `parse_ptp` in the sockets mode.

use crate::{be16, fmt_id, nul_str};
use serde_json::{json, Map, Value};

/// Gives the name of a PTPv2 message type. Why: the clock list shows the last message by name.
fn ptp2_type(t: u8) -> String {
    match t {
        0x0 => "Sync".into(),
        0x1 => "Delay_Req".into(),
        0x2 => "Pdelay_Req".into(),
        0x3 => "Pdelay_Resp".into(),
        0x8 => "Follow_Up".into(),
        0x9 => "Delay_Resp".into(),
        0xA => "Pdelay_Resp_Follow_Up".into(),
        0xB => "Announce".into(),
        0xC => "Signaling".into(),
        0xD => "Management".into(),
        _ => format!("0x{:X}", t),
    }
}

/// Gives the name of a PTPv1 control field. Why: the clock list shows the last message by name.
fn ptp1_control(c: u8) -> String {
    match c {
        0 => "Sync".into(),
        1 => "Delay_Req".into(),
        2 => "Follow_Up".into(),
        3 => "Delay_Resp".into(),
        4 => "Management".into(),
        _ => format!("0x{:X}", c),
    }
}

/// Gives the name of a PTPv2 time source. Why: the clock list shows it by name.
fn time_source(t: u8) -> String {
    match t {
        0x10 => "ATOMIC_CLOCK".into(),
        0x20 => "GPS".into(),
        0x30 => "TERRESTRIAL_RADIO".into(),
        0x40 => "PTP".into(),
        0x50 => "NTP".into(),
        0x60 => "HAND_SET".into(),
        0x90 => "OTHER".into(),
        0xA0 => "INTERNAL_OSCILLATOR".into(),
        _ => format!("0x{:02X}", t),
    }
}

/// Decodes a PTPv1 or PTPv2 message. Gives Err when it is neither.
///
/// Why: the registry reads the clock, domain and message of each packet in the sockets mode.
pub fn parse_ptp(data: &[u8]) -> Result<Value, String> {
    if data.len() >= 40 && be16(data, 0) == 1 {
        return Ok(parse_ptp1(data));
    }
    if data.len() >= 34 && (data[1] & 0x0F) == 2 {
        return Ok(parse_ptp2(data));
    }
    Err("not a PTPv1/v2 message".into())
}

/// Decodes a PTPv2 message header and, for an Announce, its grandmaster data. Why: `parse_ptp`.
fn parse_ptp2(d: &[u8]) -> Value {
    let mtype = d[0] & 0x0F;
    let mut m = Map::new();
    m.insert("version".into(), json!(2));
    m.insert("message_type".into(), json!(mtype));
    m.insert("message_name".into(), json!(ptp2_type(mtype)));
    m.insert("domain".into(), json!(d[4]));
    m.insert("clock_identity".into(), json!(fmt_id(&d[20..28])));
    m.insert("port_number".into(), json!(be16(d, 28)));
    m.insert("sequence_id".into(), json!(be16(d, 30)));
    m.insert("log_message_interval".into(), json!(d[33] as i8));
    if mtype == 0xB && d.len() >= 64 {
        let mut a = Map::new();
        a.insert("current_utc_offset".into(), json!(be16(d, 44) as i16));
        a.insert("priority1".into(), json!(d[47]));
        a.insert("clock_class".into(), json!(d[48]));
        a.insert("clock_accuracy".into(), json!(format!("0x{:02X}", d[49])));
        a.insert("offset_scaled_log_variance".into(), json!(format!("0x{:04X}", be16(d, 50))));
        a.insert("priority2".into(), json!(d[52]));
        a.insert("grandmaster_identity".into(), json!(fmt_id(&d[53..61])));
        a.insert("steps_removed".into(), json!(be16(d, 61)));
        a.insert("time_source".into(), json!(time_source(d[63])));
        m.insert("announce".into(), Value::Object(a));
    }
    Value::Object(m)
}

/// Decodes a PTPv1 message header and, for Sync / Delay_Req, its grandmaster data. Why: `parse_ptp`.
fn parse_ptp1(d: &[u8]) -> Value {
    let control = d[32];
    let mut m = Map::new();
    m.insert("version".into(), json!(1));
    m.insert("version_network".into(), json!(be16(d, 2)));
    m.insert("subdomain".into(), json!(nul_str(&d[4..20])));
    m.insert("message_type".into(), json!(d[20]));
    m.insert("control".into(), json!(control));
    m.insert("message_name".into(), json!(ptp1_control(control)));
    m.insert("clock_identity".into(), json!(fmt_id(&d[22..28])));
    m.insert("port_number".into(), json!(be16(d, 28)));
    m.insert("sequence_id".into(), json!(be16(d, 30)));
    // The body of a Sync / Delay_Req has the grandmaster data (a 124-byte message).
    if (control == 0 || control == 1) && d.len() >= 124 {
        let mut s = Map::new();
        s.insert("grandmaster_identity".into(), json!(fmt_id(&d[54..60])));
        s.insert("grandmaster_port".into(), json!(be16(d, 60)));
        s.insert("grandmaster_stratum".into(), json!(d[67]));
        s.insert("grandmaster_identifier".into(), json!(nul_str(&d[68..72])));
        s.insert("grandmaster_variance".into(), json!(be16(d, 74) as i16));
        s.insert("grandmaster_preferred".into(), json!(d[77] != 0));
        s.insert("grandmaster_is_boundary_clock".into(), json!(d[79] != 0));
        s.insert("sync_interval".into(), json!(d[83] as i8));
        s.insert("local_clock_variance".into(), json!(be16(d, 86) as i16));
        s.insert("steps_removed".into(), json!(be16(d, 90)));
        s.insert("local_clock_stratum".into(), json!(d[95]));
        s.insert("local_clock_identifier".into(), json!(nul_str(&d[96..100])));
        s.insert("parent_uuid".into(), json!(fmt_id(&d[102..108])));
        m.insert("sync".into(), Value::Object(s));
    }
    Value::Object(m)
}
