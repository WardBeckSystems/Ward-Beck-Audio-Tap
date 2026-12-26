// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The response writer of the small HTTP (Hypertext Transfer Protocol) servers on the module ports: the status line,
//! the headers in the order given, then the body.
//!
//! Why: RPC (Remote Procedure Call), OSC (Open Sound Control), ST 2138 and the IS-07 and IS-12 nodes each wrote their
//! responses by hand, each with its own table of reason phrases (WardBeckSystems/WBSps.ca-Site-building-tools#49).
//! This is the other half of `request`. The guard's headers come from `guard`; a server adds them with `headers` or
//! `lines`.

use std::fmt::Write as _;
use std::io::Write;

/// The reason phrase of a status code that a module server sends ("Error" for another).
pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        423 => "Locked",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// One response being built. Nothing is written until `send`.
#[must_use]
pub struct Response {
    head: String,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self { head: format!("HTTP/1.1 {status} {}\r\n", reason(status)) }
    }

    /// Adds one header.
    pub fn header(mut self, name: &str, value: impl std::fmt::Display) -> Self {
        let _ = write!(self.head, "{name}: {value}\r\n");
        self
    }

    /// Adds headers given as (name, value) pairs, as the guard gives its CORS (Cross-Origin Resource Sharing) ones.
    pub fn headers(mut self, pairs: &[(String, String)]) -> Self {
        for (name, value) in pairs {
            self = self.header(name, value);
        }
        self
    }

    /// Adds header lines that are written already, each with its line end ("" adds none).
    pub fn lines(mut self, lines: &str) -> Self {
        self.head.push_str(lines);
        self
    }

    /// Ends the head and writes it with `body`, in one write. False when the peer is gone.
    ///
    /// The body is what goes on the wire: `Content-Length` is the caller's header, so that the answer to a HEAD can
    /// name the length of a body that it does not send, and a stream can name none.
    pub fn send<Writer: Write>(self, writer: &mut Writer, body: &[u8]) -> bool {
        let mut bytes = self.head.into_bytes();
        bytes.extend_from_slice(b"\r\n");
        bytes.extend_from_slice(body);
        writer.write_all(&bytes).and_then(|_| writer.flush()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_are_the_status_line_the_headers_in_order_and_the_body() {
        let mut written = Vec::new();
        let pairs = [("Vary".to_string(), "Origin".to_string())];
        assert!(Response::new(403).headers(&pairs).header("Content-Length", 3).lines("Connection: close\r\n").send(&mut written, b"no\n"));
        assert_eq!(written, b"HTTP/1.1 403 Forbidden\r\nVary: Origin\r\nContent-Length: 3\r\nConnection: close\r\n\r\nno\n");
        let mut head_only = Vec::new();
        assert!(Response::new(299).lines("").send(&mut head_only, b""));
        assert_eq!(head_only, b"HTTP/1.1 299 Error\r\n\r\n");
    }
}
