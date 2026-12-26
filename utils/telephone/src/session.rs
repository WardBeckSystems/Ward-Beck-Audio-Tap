// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) of a telephone call: one audio stream of G.711.

use crate::companding::Law;
use std::net::{IpAddr, SocketAddr};

/// What the far side asks for: where to send, and in which law.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Remote {
    pub address: SocketAddr,
    pub law: Law,
}

/// Our description: an offer carries both laws, an answer the one chosen.
pub fn describe(local: SocketAddr, laws: &[Law]) -> String {
    let family = if local.is_ipv4() { "IP4" } else { "IP6" };
    let types: Vec<String> = laws.iter().map(|law| law.payload_type().to_string()).collect();
    let mut text = format!(
        "v=0\r\no=wbs {port} 1 IN {family} {ip}\r\ns=Ward-Beck telephone line\r\nc=IN {family} {ip}\r\nt=0 0\r\nm=audio {port} RTP/AVP {types}\r\n",
        ip = local.ip(),
        port = local.port(),
        types = types.join(" ")
    );
    for law in laws {
        text.push_str(&format!("a=rtpmap:{} {}/8000\r\n", law.payload_type(), law.name()));
    }
    text.push_str("a=ptime:20\r\na=sendrecv\r\n");
    text
}

/// Reads the far description: the first audio stream, the first G.711 law of its list.
/// Gives None for an encrypted stream, no G.711, a refused stream (port 0) or no address.
pub fn read(text: &[u8]) -> Option<Remote> {
    let text = std::str::from_utf8(text).ok()?;
    let (mut session_address, mut stream_address) = (None, None);
    let mut stream: Option<(u16, Law)> = None;
    let mut in_stream = false;
    for line in text.lines() {
        if let Some(media) = line.strip_prefix("m=") {
            if stream.is_some() {
                break;
            }
            let mut words = media.split_whitespace();
            in_stream = words.next() == Some("audio");
            if in_stream {
                let port = words.next()?.parse::<u16>().ok().filter(|port| *port != 0)?;
                if words.next() != Some("RTP/AVP") {
                    return None;
                }
                let law = words.find_map(|word| match word {
                    "0" => Some(Law::MuLaw),
                    "8" => Some(Law::ALaw),
                    _ => None,
                })?;
                stream = Some((port, law));
            }
        } else if let Some(connection) = line.strip_prefix("c=") {
            let address = connection.split_whitespace().nth(2).and_then(|word| word.parse::<IpAddr>().ok());
            if in_stream {
                stream_address = address;
            } else if stream.is_none() {
                session_address = address;
            }
        }
    }
    let (port, law) = stream?;
    let address = stream_address.or(session_address).filter(|address| !address.is_unspecified() && !address.is_multicast())?;
    Some(Remote { address: SocketAddr::new(address, port), law })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_description_reads_back() {
        let local: SocketAddr = "192.0.2.7:40000".parse().unwrap();
        let offer = describe(local, &[Law::ALaw, Law::MuLaw]);
        assert!(offer.contains("m=audio 40000 RTP/AVP 8 0\r\n"));
        assert_eq!(read(offer.as_bytes()), Some(Remote { address: local, law: Law::ALaw }));
    }

    #[test]
    fn the_stream_address_wins_and_what_we_cannot_carry_is_refused() {
        let text = "v=0\nc=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 9 0\nc=IN IP4 192.0.2.2\n";
        assert_eq!(read(text.as_bytes()), Some(Remote { address: "192.0.2.2:5000".parse().unwrap(), law: Law::MuLaw }));
        for refused in [
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 9\n",
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/SAVP 0\n",
            "c=IN IP4 192.0.2.1\nm=audio 0 RTP/AVP 0\n",
            "c=IN IP4 224.0.0.1\nm=audio 5000 RTP/AVP 0\n",
            "m=audio 5000 RTP/AVP 0\n",
        ] {
            assert_eq!(read(refused.as_bytes()), None, "{refused}");
        }
    }
}
