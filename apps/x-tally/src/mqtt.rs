// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MQTT (Message Queuing Telemetry Transport) 3.1.1 packets that the lamps need, at QoS (Quality of Service) 0:
//! CONNECT with a user name, a password and a retained last will; retained PUBLISH; SUBSCRIBE; PINGREQ; and the
//! reading of what the broker sends.
//!
//! Why a separate file: the bytes on the wire, tested on their own. There is no TLS (Transport Layer Security): the
//! password travels as it is, so the broker belongs on a trusted network.

/// The fields of CONNECT.
pub struct Connect<'a> {
    pub client: &'a str,
    pub will_topic: &'a str,
    pub will: &'a str,
    /// Empty: no user name and no password.
    pub username: &'a str,
    pub password: &'a str,
    pub keep_alive_seconds: u16,
}

fn text_field(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u16).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

/// Gives a packet: its type byte, the remaining length (7 bits a byte, the lowest first) and the rest.
fn packet(first: u8, rest: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut remaining = rest.len();
    loop {
        let low = (remaining % 128) as u8;
        remaining /= 128;
        out.push(if remaining > 0 { low | 0x80 } else { low });
        if remaining == 0 {
            break;
        }
    }
    out.extend_from_slice(rest);
    out
}

/// CONNECT: clean session, a retained last will, and the user name and password when a user name is given.
pub fn connect(fields: &Connect) -> Vec<u8> {
    let mut body = Vec::new();
    text_field(&mut body, "MQTT");
    body.push(4); // 3.1.1
    let authentication = if fields.username.is_empty() { 0 } else if fields.password.is_empty() { 0x80 } else { 0xC0 };
    body.push(0x02 | 0x04 | 0x20 | authentication);
    body.extend_from_slice(&fields.keep_alive_seconds.to_be_bytes());
    text_field(&mut body, fields.client);
    text_field(&mut body, fields.will_topic);
    text_field(&mut body, fields.will);
    if authentication != 0 {
        text_field(&mut body, fields.username);
    }
    if authentication == 0xC0 {
        text_field(&mut body, fields.password);
    }
    packet(0x10, &body)
}

/// A retained PUBLISH.
pub fn publish(topic: &str, payload: &str) -> Vec<u8> {
    let mut body = Vec::new();
    text_field(&mut body, topic);
    body.extend_from_slice(payload.as_bytes());
    packet(0x31, &body)
}

/// SUBSCRIBE to one filter.
pub fn subscribe(filter: &str) -> Vec<u8> {
    let mut body = vec![0, 1];
    text_field(&mut body, filter);
    body.push(0);
    packet(0x82, &body)
}

pub const PING: [u8; 2] = [0xC0, 0];

/// Takes the first whole packet out of `bytes`: (type byte, body). None: more bytes are needed. A body over 64 KiB
/// (65536 bytes) is an error: the lamps' messages are short.
pub fn take(bytes: &mut Vec<u8>) -> Result<Option<(u8, Vec<u8>)>, String> {
    let (mut length, mut place) = (0usize, 1);
    loop {
        let Some(&byte) = bytes.get(place) else { return Ok(None) };
        length |= usize::from(byte & 0x7f) << (7 * (place - 1));
        place += 1;
        if byte & 0x80 == 0 {
            break;
        }
        if place > 4 {
            return Err("not an MQTT packet".into());
        }
    }
    if length > 65536 {
        return Err("an MQTT packet too long".into());
    }
    if bytes.len() < place + length {
        return Ok(None);
    }
    let first = bytes[0];
    let body = bytes[place..place + length].to_vec();
    bytes.drain(..place + length);
    Ok(Some((first, body)))
}

/// Gives (topic, payload) of the body of a QoS 0 PUBLISH.
pub fn published(body: &[u8]) -> Option<(&str, &[u8])> {
    let length = usize::from(u16::from_be_bytes([*body.first()?, *body.get(1)?]));
    Some((std::str::from_utf8(body.get(2..2 + length)?).ok()?, body.get(2 + length..)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_written_and_read() {
        let fields = Connect { client: "c", will_topic: "t", will: "offline", username: "user", password: "secret", keep_alive_seconds: 30 };
        let mut bytes = connect(&fields);
        assert_eq!(bytes[9], 0xE6, "clean session, will, will retain, user name, password");
        let (first, _) = take(&mut bytes).unwrap().unwrap();
        assert!(first == 0x10 && bytes.is_empty());
        assert_eq!(connect(&Connect { username: "", ..fields })[9], 0x26);
        let mut long = publish("a/b", &"x".repeat(200));
        long.extend(PING);
        let (first, body) = take(&mut long).unwrap().unwrap();
        assert_eq!((first, published(&body).unwrap().0, published(&body).unwrap().1.len()), (0x31, "a/b", 200));
        assert_eq!(take(&mut long).unwrap().unwrap().0, 0xC0);
        assert_eq!(take(&mut vec![0x30, 5, 0]).unwrap(), None);
        assert!(take(&mut vec![0x30, 0xff, 0xff, 0xff, 0xff, 1]).is_err());
    }
}
