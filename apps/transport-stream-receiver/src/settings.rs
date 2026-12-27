// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a person sets: where the stream comes from, what is taken out of it and where the picture goes.
//!
//! Why a separate file: reading and checking the settings needs no network. There is no default address: the receiver
//! is off until an address is given by hand or by an SDP (Session Description Protocol, RFC (Request For Comments)
//! 8866) text.

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddrV4};

use serde_json::{json, Map, Value};

/// A lowest and a highest value.
pub type Range = (u64, u64);
/// The range of the receive buffer, milliseconds.
pub const BUFFER_RANGE: Range = (10, 5000);
/// The range of the offset after the presentation time, milliseconds.
pub const OFFSET_RANGE: Range = (0, 5000);

/// The settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    /// the two paths of ST 2022-7: unicast (the address of this computer, or 0.0.0.0) or a multicast group
    pub paths: [Option<SocketAddrV4>; 2],
    /// true: the datagrams carry RTP (Real-time Transport Protocol)
    pub real_time_protocol: bool,
    /// ST 2022-1 FEC (Forward Error Correction) on the ports 2 (columns) and 4 (rows) above each path
    pub forward_error_correction: bool,
    /// the own address of the network interface for multicast
    pub interface: Ipv4Addr,
    pub buffer_milliseconds: u64,
    /// added to the presentation time, so the decoder has its time and the sound can be held for the picture
    pub offset_milliseconds: u64,
    /// the programme to decode; 0: all of them
    pub program: u16,
    /// the packet identifiers to decode; `None`: every audio stream of the programme
    pub chosen: Option<BTreeSet<u16>>,
    /// where the stream is sent on to for an outside video function
    pub video_output: Option<SocketAddrV4>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, paths: [None, None], real_time_protocol: true, forward_error_correction: false, interface: Ipv4Addr::UNSPECIFIED, buffer_milliseconds: 500, offset_milliseconds: 500, program: 0, chosen: None, video_output: None }
    }
}

/// Reads "address:port"; an empty text is none.
fn address(value: &Value, what: &str) -> Result<Option<SocketAddrV4>, String> {
    let text = value.as_str().ok_or_else(|| format!("{what}: \"address:port\""))?.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<SocketAddrV4>().ok().filter(|address| address.port() > 0).map(Some).ok_or_else(|| format!("{what}: \"address:port\""))
}

/// Reads the paths of an SDP: one `m=` part for each, with MP2T (a transport stream).
pub fn from_session_description(text: &str) -> Result<([Option<SocketAddrV4>; 2], bool), String> {
    let mut session_address = None;
    // (port, real time protocol, address of the part)
    let mut parts: Vec<(u16, bool, Option<Ipv4Addr>)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(connection) = line.strip_prefix("c=") {
            let address = connection.split_whitespace().nth(2).and_then(|address| address.split('/').next()?.parse::<Ipv4Addr>().ok());
            match parts.last_mut() {
                Some(part) => part.2 = address,
                None => session_address = address,
            }
        } else if let Some(media) = line.strip_prefix("m=") {
            let words: Vec<&str> = media.split_whitespace().collect();
            let port = words.get(1).and_then(|port| port.parse().ok()).ok_or("sdp: no port")?;
            let transport = words.get(2).copied().unwrap_or("");
            let is_stream = words.get(3) == Some(&"33") || text.to_ascii_uppercase().contains("MP2T");
            if !is_stream {
                return Err("sdp: not a transport stream (MP2T)".into());
            }
            parts.push((port, transport.starts_with("RTP"), None));
        }
    }
    let first = parts.first().ok_or("sdp: no m= line")?;
    let real_time_protocol = first.1;
    let mut paths = [None, None];
    for (path, (port, _, address)) in paths.iter_mut().zip(&parts) {
        *path = Some(SocketAddrV4::new(address.or(session_address).ok_or("sdp: no c= address")?, *port));
    }
    Ok((paths, real_time_protocol))
}

impl Settings {
    /// Applies the keys of one POST; an error changes nothing.
    pub fn apply(&mut self, body: &Map<String, Value>) -> Result<(), String> {
        // `reset` changes nothing here: every POST starts the receiver again, with its counters and meters
        let mut next = self.clone();
        let get = |name: &str| body.get(name).filter(|value| !value.is_null());
        let flag = |value: &Value, what: &str| value.as_bool().or_else(|| value.as_f64().map(|number| number != 0.0)).ok_or_else(|| format!("{what}: true or false"));
        let whole = |value: &Value, what: &str, (lowest, highest): Range| value.as_f64().map(|number| (number.max(0.0) as u64).clamp(lowest, highest)).ok_or_else(|| format!("{what}: {lowest} … {highest}"));
        if let Some(value) = get("sdp") {
            (next.paths, next.real_time_protocol) = from_session_description(value.as_str().ok_or("sdp: text")?)?;
        }
        for (path, name) in [(0, "address"), (1, "second_address")] {
            if let Some(value) = get(name) {
                next.paths[path] = address(value, name)?;
            }
        }
        if let Some(value) = get("real_time_protocol") {
            next.real_time_protocol = flag(value, "real_time_protocol")?;
        }
        if let Some(value) = get("forward_error_correction") {
            next.forward_error_correction = flag(value, "forward_error_correction")?;
        }
        if let Some(value) = get("interface") {
            let text = value.as_str().ok_or("interface: an address")?.trim();
            next.interface = if text.is_empty() { Ipv4Addr::UNSPECIFIED } else { text.parse().map_err(|_| "interface: an address")? };
        }
        if let Some(value) = get("buffer_milliseconds") {
            next.buffer_milliseconds = whole(value, "buffer_milliseconds", BUFFER_RANGE)?;
        }
        if let Some(value) = get("offset_milliseconds") {
            next.offset_milliseconds = whole(value, "offset_milliseconds", OFFSET_RANGE)?;
        }
        if let Some(value) = get("program") {
            next.program = whole(value, "program", (0, 65535))? as u16;
        }
        if let Some(value) = body.get("packet_identifiers") {
            next.chosen = match value {
                Value::Null => None,
                _ => Some(value.as_array().ok_or("packet_identifiers: a list, or null for all")?.iter().map(|one| one.as_u64().and_then(|one| u16::try_from(one).ok()).filter(|one| *one < 0x1fff).ok_or("packet_identifiers: 0 … 8190")).collect::<Result<_, _>>()?),
            };
        }
        if let Some(value) = get("video_output") {
            next.video_output = address(value, "video_output")?;
        }
        if let Some(value) = get("enabled") {
            next.enabled = flag(value, "enabled")?;
        }
        if next.enabled && next.paths[0].is_none() {
            return Err("no address: give \"address\" or \"sdp\" first".into());
        }
        if next.forward_error_correction && !next.real_time_protocol {
            return Err("forward_error_correction needs real_time_protocol".into());
        }
        *self = next;
        Ok(())
    }

    /// The settings as GET gives them and the settings file keeps them.
    pub fn json(&self) -> Value {
        let text = |address: Option<SocketAddrV4>| address.map(|address| address.to_string()).unwrap_or_default();
        json!({
            "enabled": self.enabled, "address": text(self.paths[0]), "second_address": text(self.paths[1]),
            "real_time_protocol": self.real_time_protocol, "forward_error_correction": self.forward_error_correction,
            "interface": if self.interface.is_unspecified() { String::new() } else { self.interface.to_string() },
            "buffer_milliseconds": self.buffer_milliseconds, "offset_milliseconds": self.offset_milliseconds,
            "program": self.program, "packet_identifiers": self.chosen, "video_output": text(self.video_output),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn there_is_no_default_address_and_an_sdp_gives_both_paths() {
        let mut settings = Settings::default();
        assert!(settings.apply(&body(json!({"enabled": true}))).is_err());
        let text = "v=0\r\no=- 0 0 IN IP4 10.0.0.1\r\ns=x\r\nt=0 0\r\nm=video 5000 RTP/AVP 33\r\nc=IN IP4 239.1.1.1/32\r\nm=video 5000 RTP/AVP 33\r\nc=IN IP4 239.2.2.2/32\r\n";
        settings.apply(&body(json!({"sdp": text, "enabled": true}))).unwrap();
        assert_eq!(settings.paths, [Some("239.1.1.1:5000".parse().unwrap()), Some("239.2.2.2:5000".parse().unwrap())]);
        assert!(from_session_description("v=0\r\nm=audio 5004 RTP/AVP 96\r\nc=IN IP4 239.1.1.1\r\n").is_err());
        let mut kept = Settings::default();
        kept.apply(&body(settings.json())).unwrap();
        assert_eq!(kept, settings);
    }

    #[test]
    fn a_wrong_key_changes_nothing() {
        let mut settings = Settings::default();
        assert!(settings.apply(&body(json!({"address": "239.1.1.1:5000", "program": 2, "packet_identifiers": [9000]}))).is_err());
        assert_eq!(settings, Settings::default());
        assert!(settings.apply(&body(json!({"address": "239.1.1.1:5000", "real_time_protocol": false, "forward_error_correction": true}))).is_err());
    }
}
