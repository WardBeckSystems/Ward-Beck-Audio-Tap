// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTPv1 (IEEE 1588-2002) and PTPv2 (IEEE 1588-2008) wire parsers.
//!
//! Why a separate file: to decode a PTP (Precision Time Protocol) message is one job, apart from the socket and the registry.
//! registry.rs calls `parse_ptp` in the sockets mode.

use crate::{big_endian_unsigned_16, format_identifier, null_terminated_text};
use serde_json::{json, Map, Value};

/// Gives the name of a PTPv2 message type. Why: the clock list shows the last message by name.
fn ptp2_type(message_type: u8) -> String {
    match message_type {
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
        _ => format!("0x{:X}", message_type),
    }
}

/// Gives the name of a PTPv1 control field. Why: the clock list shows the last message by name.
fn ptp1_control(control: u8) -> String {
    match control {
        0 => "Sync".into(),
        1 => "Delay_Req".into(),
        2 => "Follow_Up".into(),
        3 => "Delay_Resp".into(),
        4 => "Management".into(),
        _ => format!("0x{:X}", control),
    }
}

/// Gives the name of a PTPv2 time source. Why: the clock list shows it by name.
fn time_source(source_code: u8) -> String {
    match source_code {
        0x10 => "ATOMIC_CLOCK".into(),
        0x20 => "GPS".into(),
        0x30 => "TERRESTRIAL_RADIO".into(),
        0x40 => "PTP".into(),
        0x50 => "NTP".into(),
        0x60 => "HAND_SET".into(),
        0x90 => "OTHER".into(),
        0xA0 => "INTERNAL_OSCILLATOR".into(),
        _ => format!("0x{:02X}", source_code),
    }
}

/// Decodes a PTPv1 or PTPv2 message. Gives Err when it is neither.
///
/// Why: the registry reads the clock, domain and message of each packet in the sockets mode.
pub fn parse_ptp(data: &[u8]) -> Result<Value, String> {
    if data.len() >= 40 && big_endian_unsigned_16(data, 0) == 1 {
        return Ok(parse_ptp1(data));
    }
    if data.len() >= 34 && (data[1] & 0x0F) == 2 {
        return Ok(parse_ptp2(data));
    }
    Err("not a PTPv1/v2 message".into())
}

/// Decodes a PTPv2 message header and, for an Announce, its grandmaster data. Why: `parse_ptp`.
fn parse_ptp2(bytes: &[u8]) -> Value {
    let message_type = bytes[0] & 0x0F;
    let mut message = Map::new();
    message.insert("version".into(), json!(2));
    message.insert("message_type".into(), json!(message_type));
    message.insert("message_name".into(), json!(ptp2_type(message_type)));
    message.insert("domain".into(), json!(bytes[4]));
    message.insert("clock_identity".into(), json!(format_identifier(&bytes[20..28])));
    message.insert("port_number".into(), json!(big_endian_unsigned_16(bytes, 28)));
    message.insert("sequence_id".into(), json!(big_endian_unsigned_16(bytes, 30)));
    message.insert("log_message_interval".into(), json!(bytes[33] as i8));
    if message_type == 0xB && bytes.len() >= 64 {
        let mut announce = Map::new();
        announce.insert("current_utc_offset".into(), json!(big_endian_unsigned_16(bytes, 44) as i16));
        announce.insert("priority1".into(), json!(bytes[47]));
        announce.insert("clock_class".into(), json!(bytes[48]));
        announce.insert("clock_accuracy".into(), json!(format!("0x{:02X}", bytes[49])));
        announce.insert("offset_scaled_log_variance".into(), json!(format!("0x{:04X}", big_endian_unsigned_16(bytes, 50))));
        announce.insert("priority2".into(), json!(bytes[52]));
        announce.insert("grandmaster_identity".into(), json!(format_identifier(&bytes[53..61])));
        announce.insert("steps_removed".into(), json!(big_endian_unsigned_16(bytes, 61)));
        announce.insert("time_source".into(), json!(time_source(bytes[63])));
        message.insert("announce".into(), Value::Object(announce));
    }
    Value::Object(message)
}

/// Decodes a PTPv1 message header and, for Sync / Delay_Req, its grandmaster data. Why: `parse_ptp`.
fn parse_ptp1(bytes: &[u8]) -> Value {
    let control = bytes[32];
    let mut message = Map::new();
    message.insert("version".into(), json!(1));
    message.insert("version_network".into(), json!(big_endian_unsigned_16(bytes, 2)));
    message.insert("subdomain".into(), json!(null_terminated_text(&bytes[4..20])));
    message.insert("message_type".into(), json!(bytes[20]));
    message.insert("control".into(), json!(control));
    message.insert("message_name".into(), json!(ptp1_control(control)));
    message.insert("clock_identity".into(), json!(format_identifier(&bytes[22..28])));
    message.insert("port_number".into(), json!(big_endian_unsigned_16(bytes, 28)));
    message.insert("sequence_id".into(), json!(big_endian_unsigned_16(bytes, 30)));
    // The body of a Sync / Delay_Req has the grandmaster data (a 124-byte message).
    if (control == 0 || control == 1) && bytes.len() >= 124 {
        let mut sync = Map::new();
        sync.insert("grandmaster_identity".into(), json!(format_identifier(&bytes[54..60])));
        sync.insert("grandmaster_port".into(), json!(big_endian_unsigned_16(bytes, 60)));
        sync.insert("grandmaster_stratum".into(), json!(bytes[67]));
        sync.insert("grandmaster_identifier".into(), json!(null_terminated_text(&bytes[68..72])));
        sync.insert("grandmaster_variance".into(), json!(big_endian_unsigned_16(bytes, 74) as i16));
        sync.insert("grandmaster_preferred".into(), json!(bytes[77] != 0));
        sync.insert("grandmaster_is_boundary_clock".into(), json!(bytes[79] != 0));
        sync.insert("sync_interval".into(), json!(bytes[83] as i8));
        sync.insert("local_clock_variance".into(), json!(big_endian_unsigned_16(bytes, 86) as i16));
        sync.insert("steps_removed".into(), json!(big_endian_unsigned_16(bytes, 90)));
        sync.insert("local_clock_stratum".into(), json!(bytes[95]));
        sync.insert("local_clock_identifier".into(), json!(null_terminated_text(&bytes[96..100])));
        sync.insert("parent_uuid".into(), json!(format_identifier(&bytes[102..108])));
        message.insert("sync".into(), Value::Object(sync));
    }
    Value::Object(message)
}
