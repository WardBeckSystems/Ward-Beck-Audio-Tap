// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The WebSockets of the Tap: the ingest socket (a page sends audio) and the egress socket (the Tap sends audio to a
//! page).
//!
//! Why a separate file: the WebSocket handshake and loops are one job, apart from the routes (http.rs). http.rs moves
//! an upgrade request to these functions on their own stream thread.

use std::io::Write;
use std::net::TcpStream;
use std::time::Duration;

use crate::http::split_target;
use crate::server::Request;
use wbs_common::{demand, shutdown_flag};

/// Serves GET /api/ingest/<what> as a WebSocket. Each binary message is one chunk, the same as a POST.
///
/// Why: the audio of a page as one socket is less load than many POSTs each second (user, 2026-12-09).
pub(crate) fn ingest_socket(request: Request, mut stream: TcpStream, rest: Vec<u8>) {
    let (path, _) = split_target(&request.url);
    let Some(key) = request.header("Sec-WebSocket-Key").map(str::to_string) else {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if stream.write_all(head.as_bytes()).and_then(|_| stream.flush()).is_err() {
        return;
    }
    // The page can pause its audio. The socket waits, because the read timeout of the pool does not apply to it.
    let _ = stream.set_read_timeout(None);
    let mut socket = tungstenite::WebSocket::from_partially_read(stream, rest, tungstenite::protocol::Role::Server, None);
    wbs_log::information("http", &format!("{path}: the page sends over a WebSocket"));
    loop {
        demand::want();
        match socket.read() {
            Ok(tungstenite::Message::Binary(bytes)) => {
                if let Some(Err(post_error)) = wbs_plugin::route_post_bytes(&path, &bytes) {
                    wbs_log::error("http", &format!("{path} (WebSocket): {post_error}"));
                }
            }
            Ok(tungstenite::Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
        if shutdown_flag().load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
}

/// Serves GET /api/egress/<what> as a WebSocket on which the Tap sends: the text and binary messages of the plugin
/// that owns the path, until the page closes it. The Tap reads the messages of the page only to see the close.
///
/// Why: the headphone monitor of the BROWSER rack (XTM (Ward-Beck XTM console) #83; user, 2026-12-12: "web browser microphone and heahone
/// monitor").
pub(crate) fn egress_socket(request: Request, mut stream: TcpStream, rest: Vec<u8>) {
    let (path, query) = split_target(&request.url);
    let Some(key) = request.header("Sec-WebSocket-Key").map(str::to_string) else {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let mut source = match wbs_plugin::route_egress(&path, &query) {
        Some(Ok(source)) => source,
        Some(Err(egress_error)) => {
            wbs_log::warn("http", &format!("{path}: {egress_error}"));
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
            return;
        }
        None => {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
            return;
        }
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if stream.write_all(head.as_bytes()).and_then(|_| stream.flush()).is_err() {
        return;
    }
    // A read waits at most 1 millisecond. The Tap sees the close of the page between messages, and a read never holds a message.
    let _ = stream.set_read_timeout(Some(Duration::from_millis(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut socket = tungstenite::WebSocket::from_partially_read(stream, rest, tungstenite::protocol::Role::Server, None);
    wbs_log::information("http", &format!("{path}: the page listens over a WebSocket"));
    loop {
        demand::want();
        let sent = match source.next() {
            Some(wbs_plugin::EgressMessage::Binary(bytes)) => socket.send(tungstenite::Message::Binary(bytes.into())),
            Some(wbs_plugin::EgressMessage::Text(text)) => socket.send(tungstenite::Message::Text(text.into())),
            Some(wbs_plugin::EgressMessage::Idle) => socket.flush(),
            None => break,
        };
        if sent.is_err() {
            break;
        }
        match socket.read() {
            Ok(tungstenite::Message::Close(_)) => break,
            Err(tungstenite::Error::Io(read_error)) if matches!(read_error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
            Ok(_) => {}
        }
        if shutdown_flag().load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
    }
    let _ = socket.close(None);
    let _ = socket.flush();
}
