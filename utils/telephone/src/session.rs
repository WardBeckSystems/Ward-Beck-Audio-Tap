// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) of a telephone call: one audio stream of G.722 or G.711.

use crate::codec::Codec;
use std::net::{IpAddr, SocketAddr};

/// What the far side asks for: where to send, and in which codec.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Remote {
    pub address: SocketAddr,
    pub codec: Codec,
}

/// Our description: an offer carries every codec, an answer the one chosen.
pub fn describe(local: SocketAddr, codecs: &[Codec]) -> String {
    let family = if local.is_ipv4() { "IP4" } else { "IP6" };
    let types: Vec<String> = codecs.iter().map(|codec| codec.payload_type().to_string()).collect();
    let mut text = format!(
        "v=0\r\no=wbs {port} 1 IN {family} {ip}\r\ns=Ward-Beck telephone line\r\nc=IN {family} {ip}\r\nt=0 0\r\nm=audio {port} RTP/AVP {types}\r\n",
        ip = local.ip(),
        port = local.port(),
        types = types.join(" ")
    );
    for codec in codecs {
        // 8000 for G.722 too: that is its clock in the packets (RFC 3551)
        text.push_str(&format!("a=rtpmap:{} {}/8000\r\n", codec.payload_type(), codec.name()));
    }
    text.push_str("a=ptime:20\r\na=sendrecv\r\n");
    text
}

/// Reads the far side's answer to our offer: the first audio stream, the first codec of its list that we have.
/// Gives None for an encrypted stream, no codec of ours, a refused stream (port 0) or no address.
pub fn read(text: &[u8]) -> Option<Remote> {
    read_stream(text, |listed| listed.first().copied())
}

/// Reads the far side's offer: as `read`, but G.722 is taken wherever it stands in the list, so that a caller who can
/// do the wideband gets it. Without it the caller's own order decides between the two laws of G.711.
pub fn read_offer(text: &[u8]) -> Option<Remote> {
    read_stream(text, |listed| listed.iter().copied().find(|codec| *codec == Codec::G722).or_else(|| listed.first().copied()))
}

fn read_stream(text: &[u8], choose: impl Fn(&[Codec]) -> Option<Codec>) -> Option<Remote> {
    let text = std::str::from_utf8(text).ok()?;
    let (mut session_address, mut stream_address) = (None, None);
    let mut stream: Option<(u16, Codec)> = None;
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
                let listed: Vec<Codec> = words.filter_map(Codec::of_payload_type).collect();
                stream = Some((port, choose(&listed)?));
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
    let (port, codec) = stream?;
    let address = stream_address.or(session_address).filter(|address| !address.is_unspecified() && !address.is_multicast())?;
    Some(Remote { address: SocketAddr::new(address, port), codec })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companding::Law;

    const ALAW: Codec = Codec::G711(Law::ALaw);

    #[test]
    fn an_offer_gets_the_wideband_and_an_answer_its_own_first() {
        let text = "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 0 8 9 101\n";
        assert_eq!(read_offer(text.as_bytes()).map(|remote| remote.codec), Some(Codec::G722));
        assert_eq!(read(text.as_bytes()).map(|remote| remote.codec), Some(Codec::G711(Law::MuLaw)));
        for (listed, first) in [("0 8", Codec::G711(Law::MuLaw)), ("8 0", ALAW)] {
            let narrow = format!("c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP {listed}\n");
            assert_eq!(read_offer(narrow.as_bytes()).map(|remote| remote.codec), Some(first), "{listed}");
        }
    }

    #[test]
    fn our_own_description_reads_back() {
        let local: SocketAddr = "192.0.2.7:40000".parse().unwrap();
        let offer = describe(local, &crate::codec::OFFERED);
        assert!(offer.contains("m=audio 40000 RTP/AVP 9 8 0\r\n") && offer.contains("a=rtpmap:9 G722/8000\r\n"));
        assert_eq!(read(offer.as_bytes()), Some(Remote { address: local, codec: Codec::G722 }));
    }

    #[test]
    fn the_stream_address_wins_and_what_we_cannot_carry_is_refused() {
        let text = "v=0\nc=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 18 0\nc=IN IP4 192.0.2.2\n";
        assert_eq!(read(text.as_bytes()), Some(Remote { address: "192.0.2.2:5000".parse().unwrap(), codec: Codec::G711(Law::MuLaw) }));
        for refused in [
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 18\n",
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/SAVP 0\n",
            "c=IN IP4 192.0.2.1\nm=audio 0 RTP/AVP 0\n",
            "c=IN IP4 224.0.0.1\nm=audio 5000 RTP/AVP 0\n",
            "m=audio 5000 RTP/AVP 0\n",
        ] {
            assert_eq!(read(refused.as_bytes()), None, "{refused}");
        }
    }
}
