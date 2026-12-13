// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SDP homogenization, SAP packets, RTSP pieces and the host's mDNS name (crate wbs-sdp).
//!
//! Why: Discovery and DISTRIBUTION both read and write SDPs. Each stream must have one form, whatever device
//! announced it. This crate was a part of Discovery. It became a utility when DISTRIBUTION (now the
//! Distribution.WBSps.ca rust/ plugin) also started to write SDPs.
//!
//! This file holds the SDP text functions. Other files:
//! - sap.rs: the SAP packets (RFC 2974) and the FNV hash.
//! - inflate.rs: the zlib decoder of compressed SAP payloads.
//! - files.rs: a live folder of .sdp files, one a heard session (VLC, ffplay, GStreamer open them).
//! - rtsp.rs: the RTSP client (DESCRIBE) and the server pieces.
//! - host.rs: the host's mDNS name.
//!
//! Users: apps/discovery, Distribution.WBSps.ca, NMOS-IS-12.WBSps.ca and other Tap crates (`wbs_sdp::...`).

mod host;
pub mod inflate;
pub mod files;
mod rtsp;
mod sap;
pub use host::{host_name, mdns_host};
pub use rtsp::{describe, pct, pct_decode, rtsp_parts, rtsp_request, rtsp_response};
pub use sap::{fnv, parse_sap, sap_packet};

/// Puts the lines of an SDP in the line order that a Dante receiver accepts (RAV2SAP's "DoSDPSort").
///
/// The order: the session lines v o s i u e p c b t r z k a. Then each media block as m, i, c, b, then recvonly /
/// sendonly, rtpmap, fmtp, ptime, maxptime, ts-refclk, mediaclk, then all other attributes in the given order. The
/// line ends are CRLF. There are no blank lines.
///
/// Why: a Dante receiver refuses an SDP with lines in a different order. Discovery and DISTRIBUTION send every SDP
/// through this function, so that all streams have one form.
pub fn homogenize(sdp: &str) -> String {
    let lines: Vec<&str> = sdp.lines().map(|l| l.trim_end_matches('\r').trim()).filter(|l| l.len() >= 2 && l.as_bytes()[1] == b'=').collect();
    let first_m = lines.iter().position(|l| l.starts_with("m=")).unwrap_or(lines.len());
    let (session, media) = lines.split_at(first_m);
    const SESSION: &str = "vosiuepcbtrzka";
    let mut out: Vec<&str> = Vec::new();
    for k in SESSION.chars() {
        out.extend(session.iter().filter(|l| l.starts_with(k)));
    }
    // Put the media blocks in order, one block at a time.
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    for l in media {
        if l.starts_with("m=") || blocks.is_empty() {
            blocks.push(Vec::new());
        }
        blocks.last_mut().unwrap().push(l);
    }
    const ATTRS: [&str; 9] = ["a=recvonly", "a=sendonly", "a=sendrecv", "a=rtpmap:", "a=fmtp:", "a=ptime:", "a=maxptime:", "a=ts-refclk:", "a=mediaclk:"];
    for b in blocks {
        for k in ['m', 'i', 'c', 'b'] {
            out.extend(b.iter().filter(|l| l.starts_with(k)));
        }
        for a in ATTRS {
            out.extend(b.iter().filter(|l| l.starts_with(a)));
        }
        out.extend(b.iter().filter(|l| l.starts_with("a=") && !ATTRS.iter().any(|a| l.starts_with(a))));
    }
    let mut s = out.join("\r\n");
    s.push_str("\r\n");
    s
}

/// Gives the first value of `key=` (session or media), for example `field(sdp, "s")`.
///
/// Why: the callers read the session name and the media line of an SDP without a full parse.
pub fn field<'a>(sdp: &'a str, key: &str) -> Option<&'a str> {
    let k = format!("{key}=");
    sdp.lines().map(|l| l.trim_end_matches('\r')).find_map(|l| l.strip_prefix(k.as_str()))
}

/// Gives the first `a=<name>:` value.
///
/// Why: the callers read one attribute (rtpmap, ptime, ts-refclk …) without a full parse.
pub fn attr<'a>(sdp: &'a str, name: &str) -> Option<&'a str> {
    let k = format!("a={name}:");
    sdp.lines().map(|l| l.trim_end_matches('\r')).find_map(|l| l.strip_prefix(k.as_str()))
}

/// The facts of one stream that an SDP gives: group, port, encoding, rate, channels, packet time (ms), payload type.
///
/// Why: Discovery and the receivers show and use these facts. One parse gives them all in one place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub group: Option<String>,
    pub port: Option<u16>,
    pub encoding: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub ptime: Option<f64>,
    pub payload_type: Option<u8>,
}

/// Reads the `Facts` of the first stream in an SDP. The channel count is 1 when the rtpmap gives no count.
///
/// Why: a receiver must know the group, the port and the format before it can join a stream.
pub fn facts(sdp: &str) -> Facts {
    let mut f = Facts::default();
    // c=IN IP4 239.1.2.3/32. The last c= line wins, so a media c= wins over the session c=.
    for l in sdp.lines().map(|l| l.trim_end_matches('\r')) {
        if let Some(c) = l.strip_prefix("c=") {
            if let Some(a) = c.split_whitespace().nth(2) {
                f.group = Some(a.split('/').next().unwrap_or(a).to_string());
            }
        }
    }
    if let Some(m) = field(sdp, "m") {
        let w: Vec<&str> = m.split_whitespace().collect();
        f.port = w.get(1).and_then(|p| p.split('/').next()?.parse().ok());
        f.payload_type = w.get(3).and_then(|p| p.parse().ok());
    }
    if let Some(r) = attr(sdp, "rtpmap") {
        let mut it = r.split_whitespace();
        let _pt = it.next();
        if let Some(enc) = it.next() {
            let p: Vec<&str> = enc.split('/').collect();
            f.encoding = p.first().map(|s| s.to_string());
            f.sample_rate = p.get(1).and_then(|s| s.parse().ok());
            f.channels = Some(p.get(2).and_then(|s| s.parse().ok()).unwrap_or(1));
        }
    }
    f.ptime = attr(sdp, "ptime").and_then(|p| p.trim().parse().ok());
    f
}

/// Replaces the first s= line with `name`, or adds an s= line after o= when there is none. Gives the homogenized SDP.
///
/// Why: a wrapped or redistributed stream gets a new name, and the rest of the SDP stays the same.
pub fn rename(sdp: &str, name: &str) -> String {
    let mut seen = false;
    let mut out: Vec<String> = sdp
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .map(|l| {
            if l.starts_with("s=") && !seen {
                seen = true;
                format!("s={name}")
            } else {
                l.to_string()
            }
        })
        .collect();
    if !seen {
        let at = out.iter().position(|l| l.starts_with("o=")).map(|i| i + 1).unwrap_or(out.len());
        out.insert(at, format!("s={name}"));
    }
    homogenize(&out.join("\r\n"))
}

/// Splits a `.r2s` list (the RAV2SAP format) into its SDP records. A "### ### ###" line separates the records.
///
/// Why: Discovery imports the SDP lists that RAV2SAP keeps.
pub fn split_r2s(text: &str) -> Vec<String> {
    text.split("### ### ###").map(|s| s.trim().to_string()).filter(|s| s.starts_with("v=")).collect()
}

/// Joins SDPs into one `.r2s` list (the RAV2SAP format).
///
/// Why: Discovery exports its SDPs in the format that RAV2SAP reads.
pub fn join_r2s(sdps: &[String]) -> String {
    sdps.iter().map(|s| s.trim_end().to_string()).collect::<Vec<_>>().join("\r\n### ### ###\r\n") + "\r\n"
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A RAVENNA SDP with its lines out of the Dante order. Why: the tests of all files use it.
    pub(crate) const RAV: &str = "v=0\r\no=- 1 2 IN IP4 10.0.0.9\r\ns=Stage A\r\nc=IN IP4 239.1.2.3/15\r\nt=0 0\r\na=clock-domain:PTPv2 0\r\nm=audio 5004 RTP/AVP 98\r\nc=IN IP4 239.1.2.3/15\r\na=ts-refclk:ptp=IEEE1588-2008:00-11-22-FF-FE-33-44-55:0\r\na=mediaclk:direct=0\r\na=framecount:48\r\na=ptime:1\r\na=rtpmap:98 L24/48000/8\r\na=recvonly\r\n";

    #[test]
    fn dante_order() {
        let h = homogenize(RAV);
        let l: Vec<&str> = h.lines().collect();
        assert_eq!(l[..5], ["v=0", "o=- 1 2 IN IP4 10.0.0.9", "s=Stage A", "c=IN IP4 239.1.2.3/15", "t=0 0"]);
        assert_eq!(l[5], "a=clock-domain:PTPv2 0");
        assert_eq!(
            l[6..],
            ["m=audio 5004 RTP/AVP 98", "c=IN IP4 239.1.2.3/15", "a=recvonly", "a=rtpmap:98 L24/48000/8", "a=ptime:1",
                "a=ts-refclk:ptp=IEEE1588-2008:00-11-22-FF-FE-33-44-55:0", "a=mediaclk:direct=0", "a=framecount:48"]
        );
        assert!(h.ends_with("a=framecount:48\r\n") && !h.contains("\n\n"));
        assert_eq!(homogenize(&h), h, "stable");
    }

    #[test]
    fn stream_facts() {
        let f = facts(RAV);
        assert_eq!(f, Facts { group: Some("239.1.2.3".into()), port: Some(5004), encoding: Some("L24".into()), sample_rate: Some(48000), channels: Some(8), ptime: Some(1.0), payload_type: Some(98) });
        assert!(rename(RAV, "Wrapped").contains("\r\ns=Wrapped\r\n"));
        assert!(rename("v=0\r\no=- 1 1 IN IP4 1.2.3.4\r\nt=0 0\r\n", "X").contains("o=- 1 1 IN IP4 1.2.3.4\r\ns=X\r\n"));
    }

    #[test]
    fn r2s_lists() {
        let two = vec!["v=0\r\ns=A\r\n".to_string(), "v=0\r\ns=B\r\n".to_string()];
        let t = join_r2s(&two);
        assert!(t.contains("### ### ###"));
        assert_eq!(split_r2s(&t), vec!["v=0\r\ns=A".to_string(), "v=0\r\ns=B".to_string()]);
    }
}
