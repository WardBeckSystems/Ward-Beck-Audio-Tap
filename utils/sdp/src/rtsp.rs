// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! RTSP pieces: the URL parts, the percent coding of a path, the DESCRIBE client, and the request and response
//! lines of a server.
//!
//! Why a separate file: RTSP is the transport that gives an SDP. It is a different job from the SDP text (lib.rs) and
//! from SAP (sap.rs). lib.rs re-exports these functions; Discovery (the RTSP server on :9011 and the RAVENNA
//! lookups) uses them.

/// Splits `rtsp://host:port/path` into (host, port, path). The port is 554 when the URL gives none.
///
/// Why: `describe` and the Discovery server must know where to connect and which path was asked for.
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

/// Percent-encodes one segment of an RTSP path (RAVENNA /by-name/<name>).
///
/// Why: a RAVENNA stream name can hold spaces and slashes, which a URL path cannot hold.
pub fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Decodes a percent-encoded path segment. A "%" without two hex digits stays as it is.
///
/// Why: the Discovery server must find a stream by the name in a requested /by-name/ path.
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

/// Sends an RTSP DESCRIBE to `url` and gives the SDP of the reply, or the reason of the failure.
///
/// Side effects: a TCP connection; each step waits at most `timeout`. The reply is limited to 64 KiB.
///
/// Why: a RAVENNA device gives its SDP only through RTSP. Discovery needs that SDP to list and receive the stream.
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

/// Gives the position of the bytes `n` in `h`. Why: `describe` finds the end of the reply header with it.
fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Reads one RTSP request: gives its method (in capitals), its URL and its CSeq.
///
/// Why: the Discovery RTSP server must know what a client asks for, and must echo the CSeq in its reply.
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

/// Makes an RTSP response: the status line, the CSeq, the `extra` header lines and, when given, an SDP body.
///
/// Why: the Discovery RTSP server answers DESCRIBE and the other methods with it.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
