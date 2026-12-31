// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) of a telephone call: one audio stream of Opus, G.722 or G.711.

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
    describe_again(local, codecs, 1, "sendrecv")
}

/// Our description number `version` of this call, for a far side that asks for a change. `direction` is what we do with
/// the stream (`answer_direction`). Why: a far side takes a description with the number it has as no change (RFC 3264).
pub fn describe_again(local: SocketAddr, codecs: &[Codec], version: u32, direction: &str) -> String {
    let family = if local.is_ipv4() { "IP4" } else { "IP6" };
    let types: Vec<String> = codecs.iter().map(|codec| codec.payload_type().to_string()).collect();
    let mut text = format!(
        "v=0\r\no=wbs {port} {version} IN {family} {ip}\r\ns=Ward-Beck telephone line\r\nc=IN {family} {ip}\r\nt=0 0\r\nm=audio {port} RTP/AVP {types}\r\n",
        ip = local.ip(),
        port = local.port(),
        types = types.join(" ")
    );
    for codec in codecs {
        match codec {
            // RFC 7587: always named at 48000 with two channels, though one voice goes in it
            Codec::Opus(payload_type) => text.push_str(&format!("a=rtpmap:{payload_type} opus/48000/2\r\na=fmtp:{payload_type} useinbandfec=1;maxaveragebitrate={}\r\n", crate::codec::OPUS_BIT_RATE)),
            // 8000 for G.722 too: that is its clock in the packets (RFC 3551)
            _ => text.push_str(&format!("a=rtpmap:{} {}/8000\r\n", codec.payload_type(), codec.name())),
        }
    }
    text.push_str(&format!("a=ptime:20\r\na={direction}\r\n"));
    text
}

/// The direction that answers the one in `offer`: a far side that puts the call on hold only sends (its music), or
/// neither sends nor hears.
pub fn answer_direction(offer: &[u8]) -> &'static str {
    let offered = String::from_utf8_lossy(offer);
    match offered.lines().map(str::trim_end).find(|line| ["a=sendonly", "a=recvonly", "a=inactive", "a=sendrecv"].contains(line)) {
        Some("a=sendonly") => "recvonly",
        Some("a=recvonly") => "sendonly",
        Some("a=inactive") => "inactive",
        _ => "sendrecv",
    }
}

/// Reads the far side's answer to our offer: the first audio stream, the first codec of its list that we have.
/// Gives None for an encrypted stream, no codec of ours, a refused stream (port 0) or no address.
pub fn read(text: &[u8]) -> Option<Remote> {
    read_stream(text, |listed| listed.first().copied())
}

/// Reads the far side's offer: as `read`, but Opus and then G.722 are taken wherever they stand in the list, so that a
/// caller who can do more than the telephone band gets it. Without them the caller's own order decides between the two laws of G.711.
pub fn read_offer(text: &[u8]) -> Option<Remote> {
    read_stream(text, |listed| {
        let opus = listed.iter().copied().find(|codec| matches!(codec, Codec::Opus(_)));
        opus.or_else(|| listed.iter().copied().find(|codec| *codec == Codec::G722)).or_else(|| listed.first().copied())
    })
}

/// Reads the change that the far side of a call asks for: as `read_offer`, but the codec that the call has stays when it
/// is still listed.
pub fn read_change(text: &[u8], now: Codec) -> Option<Remote> {
    let kept = read_stream(text, |listed| listed.iter().copied().find(|codec| *codec == now));
    kept.or_else(|| read_offer(text))
}

fn read_stream(text: &[u8], choose: impl Fn(&[Codec]) -> Option<Codec>) -> Option<Remote> {
    let text = std::str::from_utf8(text).ok()?;
    let (mut session_address, mut stream_address) = (None, None);
    let mut stream: Option<(u16, Vec<&str>)> = None;
    let mut opus_type: Option<u8> = None;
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
                stream = Some((port, words.collect()));
            }
        } else if let Some(map) = line.strip_prefix("a=rtpmap:").filter(|_| in_stream) {
            let mut words = map.split_whitespace();
            let payload_type = words.next().and_then(|word| word.parse::<u8>().ok());
            if words.next().is_some_and(|name| name.to_ascii_lowercase().starts_with("opus/48000")) {
                opus_type = payload_type.filter(|number| (96..=127).contains(number));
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
    let (port, words) = stream?;
    let listed: Vec<Codec> = words
        .into_iter()
        .filter_map(|word| match opus_type.filter(|number| word == number.to_string()) {
            Some(number) => Some(Codec::Opus(number)),
            None => Codec::of_payload_type(word),
        })
        .collect();
    let codec = choose(&listed)?;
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
    fn opus_is_known_by_its_name_with_the_far_sides_number() {
        let text = "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 9 96 0\na=rtpmap:96 OPUS/48000/2\n";
        assert_eq!(read_offer(text.as_bytes()).map(|remote| remote.codec), Some(Codec::Opus(96)));
        assert_eq!(read(text.as_bytes()).map(|remote| remote.codec), Some(Codec::G722));
        // a number with no name is not Opus
        assert_eq!(read(b"c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 96 0\n").map(|remote| remote.codec), Some(Codec::G711(Law::MuLaw)));
    }

    #[test]
    fn our_own_description_reads_back() {
        let local: SocketAddr = "192.0.2.7:40000".parse().unwrap();
        let offer = describe(local, &crate::codec::OFFERED);
        assert!(offer.contains("m=audio 40000 RTP/AVP 111 9 8 0\r\n") && offer.contains("a=rtpmap:9 G722/8000\r\n") && offer.contains("a=rtpmap:111 opus/48000/2\r\n"));
        assert_eq!(read(offer.as_bytes()), Some(Remote { address: local, codec: Codec::Opus(111) }));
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
