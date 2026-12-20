// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The request reader of the small HTTP (Hypertext Transfer Protocol) servers on the module ports: the head of a request with a size limit, and the
//! percent-decoder of a path.
//!
//! Why: OSC (Open Sound Control) (:9017), RPC (Remote Procedure Call) (:9016), ST 2138 (:9015) and the IS-07 node (:9013) each read HTTP by hand. Each had its own
//! copy of the same lines, and two of the copies were wrong: a decoder that sliced a `&str` panicked on `GET /%aé`, and
//! `read_line` with no limit let one endless header line grow a buffer without end (business case audit 2026-12-18,
//! F5 and F6; Ward-Beck-Audio-Tap#76). The Tap port has the same limit (host/src/server.rs, its own head limit).

use std::io::{BufRead, Read, Write};

/// The most bytes that a request head (the request line and the headers) may take: 64 KiB, as the Tap port.
pub const MAXIMUM_HEAD: usize = 64 << 10;

/// The answer to a head over `MAXIMUM_HEAD`. The server sends it and closes the connection.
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
        self.headers.iter().find(|(header_name, _)| header_name.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// Gives Content-Length (0 when it is missing or not a number).
    pub fn content_length(&self) -> usize {
        self.header("content-length").and_then(|value| value.parse().ok()).unwrap_or(0)
    }

    /// Tells if the connection stays open after the answer: HTTP/1.1 unless `Connection: close`, HTTP/1.0 only with
    /// `Connection: keep-alive`.
    pub fn keep_alive(&self) -> bool {
        match self.header("connection") {
            Some(value) if value.eq_ignore_ascii_case("close") => false,
            Some(value) if value.eq_ignore_ascii_case("keep-alive") => true,
            _ => !self.http10,
        }
    }

    /// Splits the target into (path decoded, query as sent). Why: each router matches on the decoded path.
    pub fn path_query(&self) -> (String, &str) {
        let (path, query) = self.target.split_once('?').unwrap_or((self.target.as_str(), ""));
        (pct_decode(path), query)
    }
}

/// Why `read_head` gave no head.
#[derive(Debug, PartialEq)]
pub enum HeadError {
    /// The peer closed (or the read timed out, or failed) before a whole head came.
    Closed,
    /// The head is over `MAXIMUM_HEAD`: answer `TOO_LARGE` and close.
    TooLarge,
}

/// Reads one request head from `reader`: the request line and the header lines up to the empty line. It reads at most
/// `MAXIMUM_HEAD` bytes; the body stays in `reader`. Empty lines before the request line are skipped (RFC (Request for Comments) 9112 2.2).
///
/// Why: the module servers read their requests with it, so that no peer can grow a buffer past 64 KiB.
pub fn read_head<Reader: BufRead>(reader: &mut Reader) -> Result<Head, HeadError> {
    read_head_with_limit(reader, MAXIMUM_HEAD)
}

/// `read_head` with another limit. Why: the tests use a small one.
pub fn read_head_with_limit<Reader: BufRead>(reader: &mut Reader, limit: usize) -> Result<Head, HeadError> {
    let mut left = limit;
    let mut line = Vec::new();
    // One line, at most `left` bytes. Ok(false): the limit came first.
    let mut next = |line: &mut Vec<u8>, left: &mut usize| -> Result<bool, HeadError> {
        line.clear();
        let byte_count = reader.by_ref().take(*left as u64).read_until(b'\n', line).map_err(|_| HeadError::Closed)?;
        *left -= byte_count;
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
        let request_line = String::from_utf8_lossy(&line).trim().to_string();
        if !request_line.is_empty() {
            break request_line;
        }
    };
    let mut words = first.split_whitespace();
    let mut head = Head {
        method: words.next().unwrap_or("").to_string(),
        target: words.next().unwrap_or("/").to_string(),
        http10: words.next().is_some_and(|version| version.eq_ignore_ascii_case("HTTP/1.0")),
        headers: Vec::new(),
    };
    loop {
        if !next(&mut line, &mut left)? {
            return Err(HeadError::TooLarge);
        }
        let header_line = String::from_utf8_lossy(&line);
        let header_line = header_line.trim_end_matches(['\r', '\n']);
        if header_line.is_empty() {
            return Ok(head);
        }
        if let Some((name, value)) = header_line.split_once(':') {
            head.headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
}

/// Answers a head that is too big with 431. Why: the servers send the same answer, then close.
pub fn refuse_too_large<Writer: Write>(writer: &mut Writer) {
    let _ = writer.write_all(TOO_LARGE.as_bytes()).and_then(|_| writer.flush());
}

/// Decodes the %XX escapes of a URL (Uniform Resource Locator) part, byte by byte; the bytes that are not UTF-8
/// become U+FFFD. A "%" without two hexadecimal digits after it stays as it is. ("+" stays "+": it is a space only in a form body.)
///
/// Why: a path can hold any byte encoded. A decoder that slices the text panics when the two characters after "%" are
/// not two bytes ("/%aé"). This is the one decoder of the Tap: the module servers, RTSP (Real Time Streaming Protocol) and
/// RAVENNA (RAVENNA audio-over-IP technology) use it.
pub fn pct_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let hexadecimal = |byte: u8| (byte as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        // position + 2 is the last hexadecimal digit: it must be a byte of `bytes`
        if bytes[position] == b'%' && position + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hexadecimal(bytes[position + 1]), hexadecimal(bytes[position + 2])) {
                out.push((high * 16 + low) as u8);
                position += 3;
                continue;
            }
        }
        out.push(bytes[position]);
        position += 1;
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
        let mut reader = Cursor::new(b"\r\nPOST /a%20b?x=1 HTTP/1.1\r\nHost: 127.0.0.1:9016\r\nContent-Length: 2\r\nX: a:b\r\n\r\nhi".to_vec());
        let head = read_head(&mut reader).unwrap();
        assert_eq!((head.method.as_str(), head.target.as_str(), head.http10), ("POST", "/a%20b?x=1", false));
        assert_eq!(head.header("HOST"), Some("127.0.0.1:9016"));
        assert_eq!(head.header("x"), Some("a:b"));
        assert_eq!(head.content_length(), 2);
        assert!(head.keep_alive());
        assert_eq!(head.path_query(), ("/a b".to_string(), "x=1"));
        let mut body = String::new();
        reader.read_to_string(&mut body).unwrap();
        assert_eq!(body, "hi");
        let http10_head = read_head(&mut Cursor::new(b"GET / HTTP/1.0\n\n".to_vec())).unwrap();
        assert!(http10_head.http10 && !http10_head.keep_alive());
        let http10_keep_alive = read_head(&mut Cursor::new(b"GET / HTTP/1.0\r\nConnection: Keep-Alive\r\n\r\n".to_vec())).unwrap();
        assert!(http10_keep_alive.keep_alive());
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
        let mut reader = BufReader::new(Cursor::new(big));
        assert_eq!(read_head(&mut reader), Err(HeadError::TooLarge));
        assert!(reader.get_ref().position() <= (MAXIMUM_HEAD + 8192) as u64, "read {} bytes", reader.get_ref().position());
        let mut endless_first = BufReader::new(Cursor::new(vec![b'G'; 1 << 20]));
        assert_eq!(read_head(&mut endless_first), Err(HeadError::TooLarge));
        // A head of exactly the limit is read; one byte more is not.
        let ok = b"GET / HTTP/1.1\r\n\r\n";
        assert!(read_head_with_limit(&mut Cursor::new(ok.to_vec()), ok.len()).is_ok());
        assert_eq!(read_head_with_limit(&mut Cursor::new(ok.to_vec()), ok.len() - 1), Err(HeadError::TooLarge));
    }
}
