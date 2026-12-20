// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! RTSP (Real Time Streaming Protocol) pieces: the URL (Uniform Resource Locator) parts, the percent coding of a path, the DESCRIBE client, and the request and response
//! lines of a server.
//!
//! Why a separate file: RTSP is the transport that gives an SDP (Session Description Protocol). It is a different job
//! from the SDP text (lib.rs) and from SAP (Session Announcement Protocol) (sap.rs). lib.rs re-exports these
//! functions; Discovery (the RTSP server on :9011 and the RAVENNA (RAVENNA audio-over-IP) lookups) uses them.

/// Splits `rtsp://host:port/path` into (host, port, path). The port is 554 when the URL gives none.
///
/// Why: `describe` and the Discovery server must know where to connect and which path was asked for.
pub fn rtsp_parts(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("rtsp://")?;
    let (host_and_port, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_and_port.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (host_and_port, 554),
    };
    (!host.is_empty()).then(|| (host.to_string(), port, path.to_string()))
}

/// Percent-encodes one segment of an RTSP path (RAVENNA /by-name/<name>).
///
/// Why: a RAVENNA stream name can hold spaces and slashes, which a URL path cannot hold.
pub fn percent_encode(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") })
        .collect()
}

/// Decodes a percent-encoded path segment: the one decoder of the Tap (`wbs_common::pct_decode`, Tap #76).
///
/// Why: the Discovery server must find a stream by the name in a requested /by-name/ path.
pub use wbs_common::pct_decode;

/// Sends an RTSP DESCRIBE to `url` and gives the SDP of the reply, or the reason of the failure.
///
/// Side effects: a TCP (Transmission Control Protocol) connection; each step waits at most `timeout`. The reply is
/// limited to 64 kibibytes.
///
/// Why: a RAVENNA device gives its SDP only through RTSP. Discovery needs that SDP to list and receive the stream.
pub fn describe(url: &str, timeout: std::time::Duration) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::net::ToSocketAddrs;
    let (host, port, _) = rtsp_parts(url).ok_or_else(|| format!("not an rtsp:// URL: {url}"))?;
    let address = (host.as_str(), port).to_socket_addrs().map_err(|error| format!("{host}: {error}"))?.next().ok_or("no address")?;
    let mut connection = std::net::TcpStream::connect_timeout(&address, timeout).map_err(|error| format!("connect {address}: {error}"))?;
    let _ = connection.set_read_timeout(Some(timeout));
    connection
        .write_all(format!("DESCRIBE {url} RTSP/1.0\r\nCSeq: 1\r\nAccept: application/sdp\r\nUser-Agent: Ward-Beck Discovery\r\n\r\n").as_bytes())
        .map_err(|error| format!("send: {error}"))?;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let byte_count = connection.read(&mut chunk).map_err(|error| format!("read: {error}"))?;
        if byte_count == 0 {
            break;
        }
        reply.extend_from_slice(&chunk[..byte_count]);
        if let Some(head_end) = find(&reply, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&reply[..head_end]).to_string();
            let content_length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if reply.len() >= head_end + 4 + content_length {
                let status = head.lines().next().unwrap_or("");
                if !status.contains(" 200 ") {
                    return Err(format!("received data: {status}"));
                }
                let body = String::from_utf8_lossy(&reply[head_end + 4..head_end + 4 + content_length]).to_string();
                return if body.trim_start().starts_with("v=") { Ok(body) } else { Err("no SDP in the reply".into()) };
            }
        }
        if reply.len() > 65536 {
            return Err("reply too long".into());
        }
    }
    Err("connection closed".into())
}

/// Gives the position of the bytes `needle` in `haystack`. Why: `describe` finds the end of the reply header with it.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Reads one RTSP request: gives its method (in capitals), its URL and its CSeq.
///
/// Why: the Discovery RTSP server must know what a client asks for, and must echo the CSeq in its reply.
pub fn rtsp_request(text: &str) -> Option<(String, String, Option<String>)> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, url, version) = (first.next()?, first.next()?, first.next()?);
    if !version.starts_with("RTSP/") {
        return None;
    }
    let cseq = lines
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("cseq"))
        .map(|(_, value)| value.trim().to_string());
    Some((method.to_ascii_uppercase(), url.to_string(), cseq))
}

/// Makes an RTSP response: the status line, the CSeq, the `extra` header lines and, when given, an SDP body.
///
/// Why: the Discovery RTSP server answers DESCRIBE and the other methods with it.
pub fn rtsp_response(code: u16, reason: &str, cseq: Option<&str>, extra: &str, sdp: Option<&str>) -> String {
    let mut response = format!("RTSP/1.0 {code} {reason}\r\n");
    if let Some(sequence) = cseq {
        response += &format!("CSeq: {sequence}\r\n");
    }
    response += extra;
    match sdp {
        Some(body) => response += &format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}", body.len()),
        None => response += "Content-Length: 0\r\n\r\n",
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtsp_bits() {
        assert_eq!(rtsp_parts("rtsp://10.0.0.5:9010/by-name/A%20B"), Some(("10.0.0.5".into(), 9010, "/by-name/A%20B".into())));
        assert_eq!(rtsp_parts("rtsp://dev.local/x"), Some(("dev.local".into(), 554, "/x".into())));
        assert_eq!(rtsp_parts("http://x"), None);
        assert_eq!(percent_encode("Stage A/1"), "Stage%20A%2F1");
        assert_eq!(pct_decode("Stage%20A%2F1"), "Stage A/1");
        assert_eq!(pct_decode("50%"), "50%");
        let (method, url, cseq) = rtsp_request("DESCRIBE rtsp://h/by-name/X RTSP/1.0\r\nCSeq: 4\r\n\r\n").unwrap();
        assert_eq!((method.as_str(), url.as_str(), cseq.as_deref()), ("DESCRIBE", "rtsp://h/by-name/X", Some("4")));
    }
}
