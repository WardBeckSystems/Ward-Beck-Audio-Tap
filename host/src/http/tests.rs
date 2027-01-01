// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of http.rs.

use super::*;

#[test]
fn the_log_shows_no_password() {
    let line = for_the_log(r#"{"camera": 1, "password": "hunter2", "deep": [{"path": "x/stream_token", "value": "abc123"}], "url": "http://desk:letmein@radio.example/live"}"#);
    assert!(line.contains("\"camera\":1") && line.contains("radio.example/live"), "{line}");
    assert!(!["hunter2", "abc123", "letmein", "desk"].iter().any(|secret| line.contains(secret)), "{line}");
    assert_eq!(for_the_log("password=hunter2"), "(16 bytes, not JSON)");
    assert_eq!(for_the_log(&"x".repeat(70_000)), "(70000 bytes)");
}

#[test]
fn tap_page_at_tap() {
    assert!(matches!(do_get("/tap", ""), Ok(Reply::Html(html)) if html.contains("api/stream/")));
    assert!(matches!(do_get("/tap.html", ""), Ok(Reply::Html(_))));
}

#[test]
fn profile_posts_only_from_loopback() {
    assert!(is_loopback(Some("127.0.0.1".parse().unwrap())));
    assert!(is_loopback(Some("::1".parse().unwrap())));
    assert!(is_loopback(Some("::ffff:127.0.0.1".parse().unwrap())));
    assert!(!is_loopback(Some("192.168.1.20".parse().unwrap())));
    assert!(!is_loopback(None));
}

/// The question for the open ports wakes no idle Tap; every other call of the API (Application Programming Interface)
/// does
/// (WardBeckSystems/WBSps.ca-Site-building-tools#132).
#[test]
fn the_ports_question_is_no_want() {
    assert!(!counts_as_want("GET", "/api/ports"));
    for (method, path) in [("GET", "/api/processes"), ("GET", "/api/mxl"), ("POST", "/api/router"), ("POST", "/api/ports"), ("GET", "/api/ports/more")] {
        assert!(counts_as_want(method, path), "{method} {path}");
    }
    assert!(!counts_as_want("GET", "/tap") && !counts_as_want("GET", "/index.html"), "a page or a site file is no want");
}

#[test]
fn targets() {
    assert_eq!(split_target("/api/mxl/rings?bins=60"), ("/api/mxl/rings".into(), "bins=60".into()));
    assert_eq!(split_target("/"), ("/".into(), "".into()));
    assert_eq!(split_target("http://h:1/x?y=1"), ("/x".into(), "y=1".into()));
}

/// A big JSON (JavaScript Object Notation) answer is gzipped when asked, and only then; a small one, another type or `q=0` stays as it is
/// (Tap #80).
#[test]
fn gzips_big_json_when_asked() {
    use std::io::Read;
    let request_of = |accept_encoding: Option<&str>| Request {
        method: "GET".into(),
        url: "/api/status".into(),
        http11: true,
        headers: accept_encoding.map(|accepted| vec![("Accept-Encoding".to_string(), accepted.to_string())]).unwrap_or_default(),
        remote: None,
        body: Vec::new(),
        body_error: None,
    };
    let big = serde_json::to_vec(&serde_json::json!({"flows": vec!["a flow id"; 2000]})).unwrap();
    let run = |request: &Request, content_type: &str, original: &[u8]| {
        let (mut headers, mut body) = (vec![("Content-Type".to_string(), content_type.to_string()), ("Vary".to_string(), "Origin".to_string())], original.to_vec());
        gzip_json(request, &mut headers, &mut body);
        (headers, body)
    };
    let (headers, body) = run(&request_of(Some("gzip, deflate, br")), "application/json", &big);
    assert!(headers.iter().any(|(key, value)| key == "Content-Encoding" && value == "gzip") && body.len() < big.len() / 10, "{headers:?}");
    assert!(headers.iter().any(|(key, value)| key == "Vary" && value == "Origin, Accept-Encoding"), "{headers:?}");
    let mut back = Vec::new();
    flate2::read::GzDecoder::new(body.as_slice()).read_to_end(&mut back).unwrap();
    assert_eq!(back, big);
    for (accept_encoding, content_type, original) in [(None, "application/json", &big[..]), (Some("gzip;q=0, br"), "application/json", &big[..]), (Some("gzip"), "text/html", &big[..]), (Some("gzip"), "application/json", &b"{}"[..])] {
        let (headers, body) = run(&request_of(accept_encoding), content_type, original);
        assert!(!headers.iter().any(|(key, _)| key == "Content-Encoding") && body == original, "{accept_encoding:?} {content_type}");
    }
}

#[test]
fn html_checks() {
    assert!(TAP_HTML.len() > 500);
    assert!(TAP_HTML.contains("api/stream/"));
}
