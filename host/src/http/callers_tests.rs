// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Who may call a route of the Tap port: requests through `handle`, in the test process, with no Tap.
//!
//! Why a separate file: http.rs is as long as a file may be (host/tests/file-length.py).

use super::*;

/// The name of the Tap port in the Host header.
const HOST: (&str, &str) = ("Host", "127.0.0.1:8467");
/// A page that serves the XTM (Ward-Beck XTM console), and one that does not.
const LISTED: (&str, &str) = ("Origin", "https://xtm.wbsps.ca");
const UNLISTED: (&str, &str) = ("Origin", "https://evil.example");

/// Gives the whole answer of the Tap port to one request from `peer`.
fn answer(method: &str, url: &str, peer: &str, headers: &[(&str, &str)], body: &str) -> String {
    use std::io::Read;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut connection = Connection::new(listener.accept().unwrap().0);
    let request = Request {
        method: method.into(),
        url: url.into(),
        http11: true,
        headers: headers.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect(),
        remote: Some(std::net::SocketAddr::new(peer.parse().unwrap(), 50000)),
        body: body.as_bytes().to_vec(),
        body_error: None,
    };
    // The answer can be longer than the socket holds, so it is read while it is written.
    let reader = std::thread::spawn(move || {
        let mut answer = Vec::new();
        client.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    });
    handle(&mut connection, request, None);
    drop(connection);
    reader.join().unwrap()
}

/// Gives the status of an answer.
fn status(answer: &str) -> u16 {
    answer.split_whitespace().nth(1).and_then(|number| number.parse().ok()).unwrap_or(0)
}

/// Another machine that names itself local is refused; this machine is answered (security audit 2026-12-24, H7).
#[test]
fn a_loopback_host_from_another_machine_is_refused() {
    assert_eq!(status(&answer("GET", "/api/instance", "192.0.2.7", &[HOST], "")), 403);
    assert_eq!(status(&answer("GET", "/api/instance", "127.0.0.1", &[HOST], "")), 200);
    assert!(LOOPBACK_POSTS.contains(&"/api/abandon"));
}

/// GET /api/ports has the rule of each read: this computer and a listed page get it, an unlisted page and a computer with
/// no token do not. The list of one process is for the supervisor only.
#[test]
fn who_may_read_the_ports() {
    let program = answer("GET", "/api/ports", "127.0.0.1", &[HOST], "");
    assert!(status(&program) == 200 && program.contains("\"tap-http\""), "{program}");
    let page = answer("GET", "/api/ports", "127.0.0.1", &[HOST, LISTED], "");
    assert!(status(&page) == 200 && page.contains("Access-Control-Allow-Origin: https://xtm.wbsps.ca"), "{page}");
    assert_eq!(status(&answer("GET", "/api/ports", "127.0.0.1", &[HOST, UNLISTED], "")), 403);
    assert_eq!(status(&answer("GET", "/api/ports", "192.0.2.7", &[], "")), 401);
    assert_eq!(status(&answer("GET", "/__rack/sockets", "127.0.0.1", &[HOST], "")), 404);
}

/// GET /api/aoip/clock (with the identifiers and labels of the flows) has the same rule. No plugin is in this process, so
/// 404 means that the guard let the caller through.
#[test]
fn who_may_read_the_clock() {
    let read = |peer: &str, headers: &[(&str, &str)]| status(&answer("GET", "/api/aoip/clock", peer, headers, ""));
    assert_eq!(read("127.0.0.1", &[HOST]), 404);
    assert_eq!(read("127.0.0.1", &[HOST, LISTED]), 404);
    assert_eq!(read("127.0.0.1", &[HOST, UNLISTED]), 403);
    assert_eq!(read("192.0.2.7", &[]), 401, "no token");
    assert_eq!(read("192.0.2.7", &[HOST]), 403, "not the computer that it names");
}

/// The address of a device can be the address of the Tap: what an application of the Tap then sends does not run. The
/// library that the applications use must still name itself so.
#[test]
fn an_application_of_the_tap_does_not_reach_a_held_route() {
    for agent in ["ureq/2.12.1", "ward-beck-audio-tap/26.12.30"] {
        for path in ["/api/abandon?rest=/api/v1/mixer/cut", "/api/processes/upgrade", "/api/modules", "/api/settings", "/api/profile"] {
            let refused = answer("POST", path, "127.0.0.1", &[HOST, ("User-Agent", agent)], "{}");
            assert!(status(&refused) == 403 && refused.contains("an application of the Tap"), "{agent} {path}: {refused}");
        }
        assert_eq!(status(&answer("POST", "/api/router", "127.0.0.1", &[HOST, ("User-Agent", agent)], "{}")), 404, "a route that is not held");
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let sender = std::thread::spawn(move || ureq::post(&format!("http://{address}/api/abandon?rest=/cut")).timeout(Duration::from_secs(5)).send_string("{}").is_ok());
    let mut connection = listener.accept().unwrap().0;
    let mut start = [0u8; 1024];
    let length = std::io::Read::read(&mut connection, &mut start).unwrap();
    drop(connection);
    let _ = sender.join();
    let head = String::from_utf8_lossy(&start[..length]).to_ascii_lowercase();
    assert!(head.starts_with("post /api/abandon?rest=/cut") && head.contains("user-agent: ureq/"), "{head}");
}

/// Each destructive request of a listed page is held, whatever its query says.
#[test]
fn a_listed_page_is_held() {
    for (url, body) in [("/api/abandon?now=1", "{}"), ("/api/processes/upgrade", "{}"), ("/api/companions", r#"{"do":"remove","module":"a"}"#), ("/api/site/update", r#"{"do":"rollback"}"#)] {
        let held = answer("POST", url, "127.0.0.1", &[HOST, LISTED], body);
        assert!(status(&held) == 428 && held.contains("\"identifier\""), "{url}: {held}");
    }
}
