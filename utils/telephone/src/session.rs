// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) of a telephone call: one audio stream of Opus, G.722 or G.711, plain or,
//! on a secure line, encrypted (protection.rs) with the key of each direction in its `a=crypto` line (RFC 4568).

use crate::codec::Codec;
use crate::protection::{MasterKey, SUITE};
use std::net::{IpAddr, SocketAddr};

/// The key of one direction of an encrypted stream, and the number of its line in the description: an answer repeats
/// the number of the line it takes from the offer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Protection {
    pub tag: u32,
    pub key: MasterKey,
}

/// What the far side asks for: where to send, in which codec, and the key of what it sends when the stream is encrypted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Remote {
    pub address: SocketAddr,
    pub codec: Codec,
    pub protection: Option<Protection>,
}

/// Our description: an offer carries every codec, an answer the one chosen. With `protection` the stream is encrypted
/// and the description carries the key of what we send.
pub fn describe(local: SocketAddr, codecs: &[Codec], protection: Option<Protection>) -> String {
    describe_again(local, codecs, 1, "sendrecv", protection)
}

/// Our description number `version` of this call, for a far side that asks for a change. `direction` is what we do with
/// the stream (`answer_direction`). Why: a far side takes a description with the number it has as no change (RFC 3264).
pub fn describe_again(local: SocketAddr, codecs: &[Codec], version: u32, direction: &str, protection: Option<Protection>) -> String {
    let family = if local.is_ipv4() { "IP4" } else { "IP6" };
    let types: Vec<String> = codecs.iter().map(|codec| codec.payload_type().to_string()).collect();
    let profile = if protection.is_some() { SECURE_PROFILE } else { PLAIN_PROFILE };
    let mut text = format!(
        "v=0\r\no=wbs {port} {version} IN {family} {ip}\r\ns=Ward-Beck telephone line\r\nc=IN {family} {ip}\r\nt=0 0\r\nm=audio {port} {profile} {types}\r\n",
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
    if let Some(protection) = protection {
        text.push_str(&format!("a=crypto:{} {SUITE} {}\r\n", protection.tag, protection.key.inline()));
    }
    text.push_str(&format!("a=ptime:20\r\na={direction}\r\n"));
    text
}

/// The name of the plain stream in a description, and of the encrypted one (RFC 3711).
const PLAIN_PROFILE: &str = "RTP/AVP";
const SECURE_PROFILE: &str = "RTP/SAVP";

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
/// Gives None for no codec of ours, a refused stream (port 0) or no address. A line that is not `secure` gives None for
/// an encrypted stream; a `secure` line gives None for a plain stream and for an encrypted one with no key of our suite,
/// so that a call is never plain when the operator asked for an encrypted one.
pub fn read(text: &[u8], secure: bool) -> Option<Remote> {
    read_stream(text, secure, |listed| listed.first().copied())
}

/// Reads the far side's offer: as `read`, but Opus and then G.722 are taken wherever they stand in the list, so that a
/// caller who can do more than the telephone band gets it. Without them the caller's own order decides between the two laws of G.711.
pub fn read_offer(text: &[u8], secure: bool) -> Option<Remote> {
    read_stream(text, secure, |listed| {
        let opus = listed.iter().copied().find(|codec| matches!(codec, Codec::Opus(_)));
        opus.or_else(|| listed.iter().copied().find(|codec| *codec == Codec::G722)).or_else(|| listed.first().copied())
    })
}

/// Reads the change that the far side of a call asks for: as `read_offer`, but the codec that the call has stays when it
/// is still listed.
pub fn read_change(text: &[u8], now: Codec, secure: bool) -> Option<Remote> {
    let kept = read_stream(text, secure, |listed| listed.iter().copied().find(|codec| *codec == now));
    kept.or_else(|| read_offer(text, secure))
}

/// Reads one `a=crypto` line after its name: the number, the suite and the key. None for another suite or a key that
/// this line cannot use.
fn read_protection(line: &str) -> Option<Protection> {
    let mut words = line.split_whitespace();
    let tag = words.next()?.parse::<u32>().ok()?;
    if words.next()? != SUITE {
        return None;
    }
    Some(Protection { tag, key: MasterKey::from_inline(words.next()?)? })
}

fn read_stream(text: &[u8], secure: bool, choose: impl Fn(&[Codec]) -> Option<Codec>) -> Option<Remote> {
    let text = std::str::from_utf8(text).ok()?;
    let (mut session_address, mut stream_address) = (None, None);
    let mut stream: Option<(u16, Vec<&str>)> = None;
    let mut opus_type: Option<u8> = None;
    let mut protection: Option<Protection> = None;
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
                if words.next() != Some(if secure { SECURE_PROFILE } else { PLAIN_PROFILE }) {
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
        } else if let Some(offered) = line.strip_prefix("a=crypto:").filter(|_| in_stream && secure) {
            // the first key of our suite, as the far side lists them in its order of liking
            protection = protection.or_else(|| read_protection(offered));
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
    if secure && protection.is_none() {
        return None;
    }
    Some(Remote { address: SocketAddr::new(address, port), codec, protection })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companding::Law;

    const ALAW: Codec = Codec::G711(Law::ALaw);

    #[test]
    fn an_offer_gets_the_wideband_and_an_answer_its_own_first() {
        let text = "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 0 8 9 101\n";
        assert_eq!(read_offer(text.as_bytes(), false).map(|remote| remote.codec), Some(Codec::G722));
        assert_eq!(read(text.as_bytes(), false).map(|remote| remote.codec), Some(Codec::G711(Law::MuLaw)));
        for (listed, first) in [("0 8", Codec::G711(Law::MuLaw)), ("8 0", ALAW)] {
            let narrow = format!("c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP {listed}\n");
            assert_eq!(read_offer(narrow.as_bytes(), false).map(|remote| remote.codec), Some(first), "{listed}");
        }
    }

    #[test]
    fn opus_is_known_by_its_name_with_the_far_sides_number() {
        let text = "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 9 96 0\na=rtpmap:96 OPUS/48000/2\n";
        assert_eq!(read_offer(text.as_bytes(), false).map(|remote| remote.codec), Some(Codec::Opus(96)));
        assert_eq!(read(text.as_bytes(), false).map(|remote| remote.codec), Some(Codec::G722));
        // a number with no name is not Opus
        assert_eq!(read(b"c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 96 0\n", false).map(|remote| remote.codec), Some(Codec::G711(Law::MuLaw)));
    }

    #[test]
    fn our_own_description_reads_back() {
        let local: SocketAddr = "192.0.2.7:40000".parse().unwrap();
        let offer = describe(local, &crate::codec::OFFERED, None);
        assert!(offer.contains("m=audio 40000 RTP/AVP 111 9 8 0\r\n") && offer.contains("a=rtpmap:9 G722/8000\r\n") && offer.contains("a=rtpmap:111 opus/48000/2\r\n"));
        assert_eq!(read(offer.as_bytes(), false), Some(Remote { address: local, codec: Codec::Opus(111), protection: None }));
    }

    #[test]
    fn the_stream_address_wins_and_what_we_cannot_carry_is_refused() {
        let text = "v=0\nc=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 18 0\nc=IN IP4 192.0.2.2\n";
        assert_eq!(read(text.as_bytes(), false), Some(Remote { address: "192.0.2.2:5000".parse().unwrap(), codec: Codec::G711(Law::MuLaw), protection: None }));
        for refused in [
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/AVP 18\n",
            "c=IN IP4 192.0.2.1\nm=audio 5000 RTP/SAVP 0\n",
            "c=IN IP4 192.0.2.1\nm=audio 0 RTP/AVP 0\n",
            "c=IN IP4 224.0.0.1\nm=audio 5000 RTP/AVP 0\n",
            "m=audio 5000 RTP/AVP 0\n",
        ] {
            assert_eq!(read(refused.as_bytes(), false), None, "{refused}");
        }
    }

    #[test]
    fn a_secure_description_carries_the_key_and_reads_back() {
        let local: SocketAddr = "192.0.2.7:40000".parse().unwrap();
        let ours = Protection { tag: 1, key: MasterKey::from_bytes(&[7; 30]).unwrap() };
        let offer = describe(local, &crate::codec::OFFERED, Some(ours));
        assert!(offer.contains("m=audio 40000 RTP/SAVP 111 9 8 0\r\n"), "{offer}");
        assert!(offer.contains("a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcH\r\n"), "{offer}");
        assert_eq!(read(offer.as_bytes(), true), Some(Remote { address: local, codec: Codec::Opus(111), protection: Some(ours) }));
        assert_eq!(read(offer.as_bytes(), false), None, "a line that is not secure takes no encrypted stream");
    }

    #[test]
    fn a_secure_line_takes_no_plain_stream_and_no_key_that_it_cannot_use() {
        let key = "inline:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcH";
        let stream = |profile: &str, lines: &str| format!("c=IN IP4 192.0.2.1\nm=audio 5000 {profile} 0\n{lines}");
        for refused in [
            stream("RTP/AVP", ""),
            // a plain stream with a key beside it is still plain
            stream("RTP/AVP", &format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 {key}\n")),
            stream("RTP/SAVP", ""),
            stream("RTP/SAVP", &format!("a=crypto:1 AES_256_CM_HMAC_SHA1_80 {key}\n")),
            stream("RTP/SAVP", &format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 {key}|2^31|1:4\n")),
            stream("RTP/SAVP", "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:c2hvcnQ=\n"),
            // a key of the session, before the stream, is not the key of the stream
            format!("a=crypto:1 AES_CM_128_HMAC_SHA1_80 {key}\n{}", stream("RTP/SAVP", "")),
        ] {
            for reading in [read(refused.as_bytes(), true), read_offer(refused.as_bytes(), true), read_change(refused.as_bytes(), Codec::G722, true)] {
                assert_eq!(reading, None, "{refused}");
            }
        }
        // the far side lists two suites: ours is taken, with its number, wherever it stands
        let two = stream("RTP/SAVP", &format!("a=crypto:1 AES_256_CM_HMAC_SHA1_80 {key}\na=crypto:2 AES_CM_128_HMAC_SHA1_80 {key}|2^31\n"));
        assert_eq!(read_offer(two.as_bytes(), true).and_then(|remote| remote.protection).map(|protection| protection.tag), Some(2));
    }
}
