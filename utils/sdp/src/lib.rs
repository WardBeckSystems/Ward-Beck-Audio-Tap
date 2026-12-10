// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SDP homogenization, SAP packets and the RTSP client and server pieces Discovery
//! needs: one form for every stream, whatever announced it. A utility (crate wbs-sdp) since DISTRIBUTION, its own
//! plugin now (Distribution.WBSps.ca rust/), writes SDPs too.

/// Line order a Dante receiver accepts (RAV2SAP's "DoSDPSort"): session lines v o s i u
/// e p c b t r z k a, then each media block as m, i, c, b, then recvonly / sendonly,
/// rtpmap, fmtp, ptime, maxptime, ts-refclk, mediaclk, then any other attribute in the
/// order given. CRLF line ends, no blank lines.
pub fn homogenize(sdp: &str) -> String {
    let lines: Vec<&str> = sdp.lines().map(|l| l.trim_end_matches('\r').trim()).filter(|l| l.len() >= 2 && l.as_bytes()[1] == b'=').collect();
    let first_m = lines.iter().position(|l| l.starts_with("m=")).unwrap_or(lines.len());
    let (session, media) = lines.split_at(first_m);
    const SESSION: &str = "vosiuepcbtrzka";
    let mut out: Vec<&str> = Vec::new();
    for k in SESSION.chars() {
        out.extend(session.iter().filter(|l| l.starts_with(k)));
    }
    // Media blocks, each in order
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

/// The first value of `key=` (session or media), e.g. field(sdp, "s").
pub fn field<'a>(sdp: &'a str, key: &str) -> Option<&'a str> {
    let k = format!("{key}=");
    sdp.lines().map(|l| l.trim_end_matches('\r')).find_map(|l| l.strip_prefix(k.as_str()))
}

/// The first `a=<name>:` value.
pub fn attr<'a>(sdp: &'a str, name: &str) -> Option<&'a str> {
    let k = format!("a={name}:");
    sdp.lines().map(|l| l.trim_end_matches('\r')).find_map(|l| l.strip_prefix(k.as_str()))
}

/// Stream facts: (group, port, encoding, rate, channels, ptime ms).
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

pub fn facts(sdp: &str) -> Facts {
    let mut f = Facts::default();
    // c=IN IP4 239.1.2.3/32 (media c= wins over session c=)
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

/// Replaces (or adds) s= with `name`.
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

/// 32-bit FNV-1a.
pub fn fnv(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// SAP packet (RFC 2974): v1, IPv4 origin, application/sdp.
pub fn sap_packet(hash: u16, origin: std::net::Ipv4Addr, sdp: &str, delete: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(24 + sdp.len());
    p.push(if delete { 0x24 } else { 0x20 });
    p.push(0);
    p.extend_from_slice(&hash.to_be_bytes());
    p.extend_from_slice(&origin.octets());
    p.extend_from_slice(b"application/sdp\0");
    p.extend_from_slice(sdp.as_bytes());
    p
}

/// A heard SAP packet: (origin, hash, deletion, SDP text). None: not SAP v1, encrypted,
/// compressed or not SDP.
pub fn parse_sap(p: &[u8]) -> Option<(String, u16, bool, String)> {
    if p.len() < 8 || p[0] >> 5 != 1 {
        return None;
    }
    let (ipv6, delete, encrypted, compressed) = (p[0] & 0x10 != 0, p[0] & 0x04 != 0, p[0] & 0x02 != 0, p[0] & 0x01 != 0);
    if encrypted || compressed {
        return None;
    }
    let auth = p[1] as usize * 4;
    let hash = u16::from_be_bytes([p[2], p[3]]);
    let olen = if ipv6 { 16 } else { 4 };
    let o = p.get(4..4 + olen)?;
    let origin = if ipv6 {
        let mut a = [0u8; 16];
        a.copy_from_slice(o);
        std::net::Ipv6Addr::from(a).to_string()
    } else {
        std::net::Ipv4Addr::new(o[0], o[1], o[2], o[3]).to_string()
    };
    let mut rest = p.get(4 + olen + auth..)?;
    // Optional payload type ("application/sdp\0"); absent when the SDP starts at once
    if !rest.starts_with(b"v=0") {
        let nul = rest.iter().position(|&b| b == 0)?;
        if &rest[..nul] != b"application/sdp" {
            return None;
        }
        rest = &rest[nul + 1..];
    }
    Some((origin, hash, delete, String::from_utf8_lossy(rest).into_owned()))
}

/// rtsp://host:port/path -> (host, port, path); port 554 when none.
pub fn rtsp_parts(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("rtsp://")?;
    let (hp, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (hp, 554),
    };
    (!host.is_empty()).then(|| (host.to_string(), port, path.to_string()))
}

/// Percent-encode an RTSP path segment (RAVENNA /by-name/<name>).
pub fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// RTSP DESCRIBE: the SDP at `url`, or why not.
pub fn describe(url: &str, timeout: std::time::Duration) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;
    let (host, port, _) = rtsp_parts(url).ok_or_else(|| format!("not an rtsp:// URL: {url}"))?;
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.next().ok_or("no address")?;
    let mut c = std::net::TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect {addr}: {e}"))?;
    let _ = c.set_read_timeout(Some(timeout));
    c.write_all(format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\nUser-Agent: Ward-Beck Discovery\r\n\r\n").as_bytes())
        .map_err(|e| format!("send: {e}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = c.read(&mut chunk).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(h) = find(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..h]).to_string();
            let len = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
                .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buf.len() >= h + 4 + len {
                let status = head.lines().next().unwrap_or("");
                if !status.contains(" 200 ") {
                    return Err(format!("received data: {status}"));
                }
                let body = String::from_utf8_lossy(&buf[h + 4..h + 4 + len]).to_string();
                return if body.trim_start().starts_with("v=") { Ok(body) } else { Err("no SDP in the reply".into()) };
            }
        }
        if buf.len() > 65536 {
            return Err("reply too long".into());
        }
    }
    Err("connection closed".into())
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// One RTSP request's method, URL and CSeq.
pub fn rtsp_request(text: &str) -> Option<(String, String, Option<String>)> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split_whitespace();
    let (m, u, v) = (first.next()?, first.next()?, first.next()?);
    if !v.starts_with("RTSP/") {
        return None;
    }
    let cseq = lines
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("cseq"))
        .map(|(_, v)| v.trim().to_string());
    Some((m.to_ascii_uppercase(), u.to_string(), cseq))
}

pub fn rtsp_response(code: u16, reason: &str, cseq: Option<&str>, extra: &str, sdp: Option<&str>) -> String {
    let mut r = format!("RTSP/1.0 {code} {reason}\r\n");
    if let Some(c) = cseq {
        r += &format!("CSeq: {c}\r\n");
    }
    r += extra;
    match sdp {
        Some(b) => r += &format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{b}", b.len()),
        None => r += "Content-Length: 0\r\n\r\n",
    }
    r
}

/// The `.r2s` list format (RAV2SAP): SDP records split by a "### ### ###" line.
pub fn split_r2s(text: &str) -> Vec<String> {
    text.split("### ### ###").map(|s| s.trim().to_string()).filter(|s| s.starts_with("v=")).collect()
}

pub fn join_r2s(sdps: &[String]) -> String {
    sdps.iter().map(|s| s.trim_end().to_string()).collect::<Vec<_>>().join("\r\n### ### ###\r\n") + "\r\n"
}

/// This host's mDNS name ("studio-pc.local."): the hostname's first label, anything not a letter or digit a dash.
pub fn mdns_host() -> String {
    let raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let h: String = raw.trim().split('.').next().unwrap_or("").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let h = h.trim_matches('-');
    format!("{}.local.", if h.is_empty() { "ward-beck-tap" } else { h })
}

/// The host's name without ".local." (what the session ids of wrapped streams are hashed from).
pub fn host_name() -> String {
    mdns_host().trim_end_matches(".local.").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAV: &str = "v=0\r\no=- 1 2 IN IP4 10.0.0.9\r\ns=Stage A\r\nc=IN IP4 239.1.2.3/15\r\nt=0 0\r\na=clock-domain:PTPv2 0\r\nm=audio 5004 RTP/AVP 98\r\nc=IN IP4 239.1.2.3/15\r\na=ts-refclk:ptp=IEEE1588-2008:00-11-22-FF-FE-33-44-55:0\r\na=mediaclk:direct=0\r\na=framecount:48\r\na=ptime:1\r\na=rtpmap:98 L24/48000/8\r\na=recvonly\r\n";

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
    fn sap_round_trip() {
        let p = sap_packet(0xbeef, "10.1.2.3".parse().unwrap(), RAV, false);
        assert_eq!(parse_sap(&p), Some(("10.1.2.3".into(), 0xbeef, false, RAV.into())));
        let d = sap_packet(1, "10.1.2.3".parse().unwrap(), RAV, true);
        assert!(parse_sap(&d).unwrap().2);
        // no payload-type string
        let mut bare = vec![0x20, 0, 0, 1, 10, 1, 2, 3];
        bare.extend_from_slice(b"v=0\r\n");
        assert_eq!(parse_sap(&bare).unwrap().3, "v=0\r\n");
        assert_eq!(parse_sap(&[0x22, 0, 0, 1, 10, 1, 2, 3]), None, "encrypted");
    }

    #[test]
    fn rtsp_bits() {
        assert_eq!(rtsp_parts("rtsp://10.0.0.5:9010/by-name/A%20B"), Some(("10.0.0.5".into(), 9010, "/by-name/A%20B".into())));
        assert_eq!(rtsp_parts("rtsp://dev.local/x"), Some(("dev.local".into(), 554, "/x".into())));
        assert_eq!(rtsp_parts("http://x"), None);
        assert_eq!(pct("Stage A/1"), "Stage%20A%2F1");
        assert_eq!(pct_decode("Stage%20A%2F1"), "Stage A/1");
        assert_eq!(pct_decode("50%"), "50%");
        let (m, u, c) = rtsp_request("DESCRIBE rtsp://h/by-name/X RTSP/1.0\r\nCSeq: 4\r\n\r\n").unwrap();
        assert_eq!((m.as_str(), u.as_str(), c.as_deref()), ("DESCRIBE", "rtsp://h/by-name/X", Some("4")));
    }

    #[test]
    fn r2s_lists() {
        let two = vec!["v=0\r\ns=A\r\n".to_string(), "v=0\r\ns=B\r\n".to_string()];
        let t = join_r2s(&two);
        assert!(t.contains("### ### ###"));
        assert_eq!(split_r2s(&t), vec!["v=0\r\ns=A".to_string(), "v=0\r\ns=B".to_string()]);
    }
}
