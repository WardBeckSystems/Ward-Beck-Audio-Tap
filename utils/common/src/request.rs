// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The request reader of the small HTTP servers on the module ports: the head of a request with a size limit, and the
//! percent-decoder of a path.
//!
//! Why: OSC (:9017), RPC (:9016), ST 2138 (:9015) and the IS-07 node (:9013) each read HTTP by hand. Each had its own
//! copy of the same lines, and two of the copies were wrong: a decoder that sliced a `&str` panicked on `GET /%aé`, and
//! `read_line` with no limit let one endless header line grow a buffer without end (business case audit 2026-12-18,
//! F5 and F6; Ward-Beck-Audio-Tap#76). The Tap port has the same limit (host/src/server.rs `MAX_HEAD`).

use std::io::{BufRead, Read, Write};

/// The most bytes that a request head (the request line and the headers) may take: 64 KiB, as the Tap port.
pub const MAX_HEAD: usize = 64 << 10;

/// The answer to a head over `MAX_HEAD`. The server sends it and closes the connection.
pub const TOO_LARGE: &str = "HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Type: text/plain\r\nContent-Length: 24\r\nConnection: close\r\n\r\nthe request head is too big\n";

/// The head of one HTTP request: the request line and the headers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    /// GET, POST … as sent.
    pub method: String,
    /// The request target as sent (path and query, still percent-encoded); "/" when the line has none.
    pub target: String,
    /// True for an HTTP/1.0 request line.
    pub http10: bool,
    /// The headers in order, each name in lower case, each value trimmed.
    pub headers: Vec<(String, String)>,
}

impl Head {
    /// Gives the first header of this name (any case). Why: each server reads Origin, Host and Content-Length.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Gives Content-Length (0 when it is missing or not a number).
    pub fn content_length(&self) -> usize {
        self.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Tells if the connection stays open after the answer: HTTP/1.1 unless `Connection: close`, HTTP/1.0 only with
    /// `Connection: keep-alive`.
    pub fn keep_alive(&self) -> bool {
        match self.header("connection") {
            Some(v) if v.eq_ignore_ascii_case("close") => false,
            Some(v) if v.eq_ignore_ascii_case("keep-alive") => true,
            _ => !self.http10,
        }
    }

    /// Splits the target into (path decoded, query as sent). Why: each router matches on the decoded path.
    pub fn path_query(&self) -> (String, &str) {
        let (p, q) = self.target.split_once('?').unwrap_or((self.target.as_str(), ""));
        (pct_decode(p), q)
    }
}

/// Why `read_head` gave no head.
#[derive(Debug, PartialEq)]
pub enum HeadError {
    /// The peer closed (or the read timed out, or failed) before a whole head came.
    Closed,
    /// The head is over `MAX_HEAD`: answer `TOO_LARGE` and close.
    TooLarge,
}

/// Reads one request head from `r`: the request line and the header lines up to the empty line. It reads at most
/// `MAX_HEAD` bytes; the body stays in `r`. Empty lines before the request line are skipped (RFC 9112 2.2).
///
/// Why: the module servers read their requests with it, so that no peer can grow a buffer past 64 KiB.
pub fn read_head<R: BufRead>(r: &mut R) -> Result<Head, HeadError> {
    read_head_max(r, MAX_HEAD)
}

/// `read_head` with another limit. Why: the tests use a small one.
pub fn read_head_max<R: BufRead>(r: &mut R, max: usize) -> Result<Head, HeadError> {
    let mut left = max;
    let mut line = Vec::new();
    // One line, at most `left` bytes. Ok(false): the limit came first.
    let mut next = |line: &mut Vec<u8>, left: &mut usize| -> Result<bool, HeadError> {
        line.clear();
        let n = r.by_ref().take(*left as u64).read_until(b'\n', line).map_err(|_| HeadError::Closed)?;
        *left -= n;
        if line.last() == Some(&b'\n') {
            return Ok(true);
        }
        if *left == 0 {
            return Ok(false);
        }
        Err(HeadError::Closed)
    };
    let first = loop {
        if !next(&mut line, &mut left)? {
            return Err(HeadError::TooLarge);
        }
        let l = String::from_utf8_lossy(&line).trim().to_string();
        if !l.is_empty() {
            break l;
        }
    };
    let mut it = first.split_whitespace();
    let mut head = Head {
        method: it.next().unwrap_or("").to_string(),
        target: it.next().unwrap_or("/").to_string(),
        http10: it.next().is_some_and(|v| v.eq_ignore_ascii_case("HTTP/1.0")),
        headers: Vec::new(),
    };
    loop {
        if !next(&mut line, &mut left)? {
            return Err(HeadError::TooLarge);
        }
        let l = String::from_utf8_lossy(&line);
        let l = l.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            return Ok(head);
        }
        if let Some((k, v)) = l.split_once(':') {
            head.headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
}

/// Answers a head that is too big with 431. Why: the servers send the same answer, then close.
pub fn refuse_too_large<W: Write>(w: &mut W) {
    let _ = w.write_all(TOO_LARGE.as_bytes()).and_then(|_| w.flush());
}

/// Decodes the %XX escapes of a URL part, byte by byte; the bytes that are not UTF-8 become U+FFFD. A "%" without two
/// hex digits after it stays as it is. ("+" stays "+": it is a space only in a form body.)
///
/// Why: a path can hold any byte encoded. A decoder that slices the text panics when the two characters after "%" are
/// not two bytes ("/%aé"). This is the one decoder of the Tap: the module servers, RTSP and RAVENNA use it.
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // i + 2 is the last hex digit: it must be a byte of `b`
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    #[test]
    fn decodes_by_bytes() {
        assert_eq!(pct_decode("Stage%20A%2F1"), "Stage A/1");
        assert_eq!(pct_decode("50%"), "50%");
        assert_eq!(pct_decode("%4"), "%4");
        assert_eq!(pct_decode("a%41"), "aA", "an escape at the very end");
        assert_eq!(pct_decode("%41"), "A");
        assert_eq!(pct_decode("/%aé"), "/%aé", "a split UTF-8 escape: no panic, kept as it is");
        assert_eq!(pct_decode("%é"), "%é");
        assert_eq!(pct_decode("%C3%A9"), "é");
        assert_eq!(pct_decode("%ff"), "\u{fffd}");
        assert_eq!(pct_decode("a+b"), "a+b");
    }

    #[test]
    fn reads_a_head_and_leaves_the_body() {
        let mut r = Cursor::new(b"\r\nPOST /a%20b?x=1 HTTP/1.1\r\nHost: 127.0.0.1:9016\r\nContent-Length: 2\r\nX: a:b\r\n\r\nhi".to_vec());
        let h = read_head(&mut r).unwrap();
        assert_eq!((h.method.as_str(), h.target.as_str(), h.http10), ("POST", "/a%20b?x=1", false));
        assert_eq!(h.header("HOST"), Some("127.0.0.1:9016"));
        assert_eq!(h.header("x"), Some("a:b"));
        assert_eq!(h.content_length(), 2);
        assert!(h.keep_alive());
        assert_eq!(h.path_query(), ("/a b".to_string(), "x=1"));
        let mut body = String::new();
        r.read_to_string(&mut body).unwrap();
        assert_eq!(body, "hi");
        let h10 = read_head(&mut Cursor::new(b"GET / HTTP/1.0\n\n".to_vec())).unwrap();
        assert!(h10.http10 && !h10.keep_alive());
        let h10k = read_head(&mut Cursor::new(b"GET / HTTP/1.0\r\nConnection: Keep-Alive\r\n\r\n".to_vec())).unwrap();
        assert!(h10k.keep_alive());
        let close = read_head(&mut Cursor::new(b"GET / HTTP/1.1\r\nConnection: close\r\n\r\n".to_vec())).unwrap();
        assert!(!close.keep_alive());
    }

    #[test]
    fn a_short_head_is_closed() {
        assert_eq!(read_head(&mut Cursor::new(Vec::new())), Err(HeadError::Closed));
        assert_eq!(read_head(&mut Cursor::new(b"GET / HTTP/1.1\r\nHost: x".to_vec())), Err(HeadError::Closed));
    }

    /// A 1 MiB header line with no newline: refused after 64 KiB, and no more than that is read.
    #[test]
    fn a_huge_line_is_refused() {
        let mut big = b"GET / HTTP/1.1\r\nX-Big: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', 1 << 20));
        let mut r = BufReader::new(Cursor::new(big));
        assert_eq!(read_head(&mut r), Err(HeadError::TooLarge));
        assert!(r.get_ref().position() <= (MAX_HEAD + 8192) as u64, "read {} bytes", r.get_ref().position());
        let mut endless_first = BufReader::new(Cursor::new(vec![b'G'; 1 << 20]));
        assert_eq!(read_head(&mut endless_first), Err(HeadError::TooLarge));
        // A head of exactly the limit is read; one byte more is not.
        let ok = b"GET / HTTP/1.1\r\n\r\n";
        assert!(read_head_max(&mut Cursor::new(ok.to_vec()), ok.len()).is_ok());
        assert_eq!(read_head_max(&mut Cursor::new(ok.to_vec()), ok.len() - 1), Err(HeadError::TooLarge));
    }
}
