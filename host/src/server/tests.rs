// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of server.rs.

use super::*;

/// A connected client socket and its server connection.
fn pair() -> (TcpStream, Connection) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server_side, _) = listener.accept().unwrap();
    (client, Connection::new(server_side))
}

#[test]
fn an_idle_connection_is_given_up_for_a_waiting_one() {
    let (_client, mut connection) = pair();
    let started = Instant::now();
    assert!(!connection.wait_for_request(&AtomicUsize::new(1)));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_request_that_came_is_served_while_another_waits() {
    let (mut client, mut connection) = pair();
    client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    assert!(connection.wait_for_request(&AtomicUsize::new(1)));
    assert!(connection.next_request().unwrap().is_some());
}

#[test]
fn parses_length_chunked_and_keep_alive() {
    let (mut client, mut connection) = pair();
    client.write_all(b"POST /api/x?y=1 HTTP/1.1\r\nHost: h\r\nContent-Length: 3\r\n\r\nabcGET / HTTP/1.0\r\n\r\n").unwrap();
    let request = connection.next_request().unwrap().unwrap();
    assert_eq!((request.method.as_str(), request.url.as_str(), request.body.as_slice(), request.keep_alive()), ("POST", "/api/x?y=1", &b"abc"[..], true));
    let request = connection.next_request().unwrap().unwrap();
    assert_eq!((request.method.as_str(), request.keep_alive(), request.http11), ("GET", false, false));
    client.write_all(b"POST /c HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap();
    let request = connection.next_request().unwrap().unwrap();
    assert_eq!((request.body.as_slice(), request.keep_alive()), (&b"abcde"[..], false));
    client.write_all(b"POST /b HTTP/1.1\r\nContent-Length: x\r\n\r\n").unwrap();
    assert!(connection.next_request().unwrap().unwrap().body_error.is_some());
    drop(client);
    assert!(connection.next_request().unwrap().is_none());
}

/// A caller that sends a byte now and then holds the worker for the time of the head, or of the body, not longer.
#[test]
fn a_slow_request_ends_at_its_time() {
    for (start, status) in [("GET / HTTP/1.1\r\nHost: ", None), ("POST / HTTP/1.1\r\nContent-Length: 9000\r\n\r\n", Some(400)), ("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n", Some(400))] {
        let (mut client, mut connection) = pair();
        (connection.head_time, connection.body_time) = (Duration::from_millis(300), Duration::from_millis(300));
        client.write_all(start.as_bytes()).unwrap();
        let sender = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end && client.write_all(b"x: y\r\n").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = Instant::now();
        assert_eq!(connection.next_request().err(), status, "{start}");
        assert!(started.elapsed() < Duration::from_secs(2), "{start}: {:?}", started.elapsed());
        drop(connection);
        sender.join().unwrap();
    }
}

/// The lines after the last chunk have a limit.
#[test]
fn endless_trailers_are_refused() {
    let (mut client, mut connection) = pair();
    let sender = std::thread::spawn(move || {
        let _ = client.write_all(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n");
        let _ = client.write_all("a: b\r\n".repeat(20_000).as_bytes());
        let _ = client.write_all(b"\r\n");
    });
    assert_eq!(connection.next_request().err(), Some(431));
    drop(connection);
    sender.join().unwrap();
}

/// The body of a caller that will be refused is not read: the request comes at once, and the connection closes.
#[test]
fn the_body_of_an_unknown_caller_stays_unread() {
    let (mut client, mut connection) = pair();
    connection.known_caller = |_| false;
    client.write_all(b"POST / HTTP/1.1\r\nConnection: keep-alive\r\nContent-Length: 9000000\r\n\r\nabc").unwrap();
    let started = Instant::now();
    let request = connection.next_request().unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(request.body.is_empty() && request.body_error.is_some() && !request.keep_alive());
}

#[test]
fn responds_with_length() {
    let (mut client, mut connection) = pair();
    assert!(respond(&mut connection, true, true, 200, &[("Content-Type".into(), "text/plain".into())], b"hi"));
    assert!(!respond(&mut connection, true, true, 501, &[("Connection".into(), "close".into())], b""));
    drop(connection);
    let mut text = String::new();
    client.read_to_string(&mut text).unwrap();
    assert!(text.starts_with("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nhi"));
    assert!(text.contains("HTTP/1.1 501 Not Implemented\r\nConnection: close\r\nContent-Length: 0"));
}

#[test]
fn a_connection_stale_in_the_queue_is_answered_503_not_run() {
    fn never(_: &mut Connection, _: Request, _: Option<&'static str>) -> Next {
        panic!("a stale connection must not be served");
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server_side, _) = listener.accept().unwrap();
    client.write_all(b"GET /api/diagnostics HTTP/1.1\r\n\r\n").unwrap();
    let queued = Instant::now().checked_sub(IO_TIMEOUT + Duration::from_secs(1)).unwrap();
    work(Job { stream: server_side, queued, serve: never, panel: None });
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
}

/// The drain waits for a page's answer past its normal limit, but not for a long poll or a call between processes
/// (Tap #49: a page lost its answer when the supervisor ran its new binary).
#[test]
fn a_drain_waits_for_a_page_not_for_a_long_poll() {
    let request_of = |url: &str, headers: Vec<(String, String)>| Request { method: "GET".into(), url: url.into(), http11: true, headers, remote: None, body: Vec::new(), body_error: None };
    assert!(PageAnswer::of(&request_of("/api/statebase?since=4&wait=30000", vec![])).is_none());
    assert!(PageAnswer::of(&request_of("/__rack/svc", vec![(crate::racks::TOKEN.into(), "x".into())])).is_none());
    let page = PageAnswer::of(&request_of("/api/timer", vec![])).expect("a page's request counts");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (address, started) = (listener.local_addr().unwrap(), Instant::now());
    let page_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        drop(page);
    });
    drain(address, Duration::from_millis(50));
    undrain();
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(600) && took < Duration::from_secs(5), "{took:?}");
    page_thread.join().unwrap();
}

/// A route that panics 100 times (more than the workers of the pool) leaves the server answering: each panic gets
/// 500, and the next request 200 (Tap #75).
#[test]
fn a_panic_in_a_route_keeps_the_worker() {
    fn route(connection: &mut Connection, request: Request, _: Option<&'static str>) -> Next {
        if request.url == "/panic" {
            panic!("test route panics");
        }
        respond(connection, request.http11, false, 200, &[], b"ok");
        Next::Close
    }
    let ask = |address: SocketAddr, path: &str| {
        let mut client = TcpStream::connect(address).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(client, "GET {path} HTTP/1.1\r\nHost: h\r\n\r\n").unwrap();
        let mut answer = String::new();
        let _ = client.read_to_string(&mut answer);
        answer
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || accept(listener, route, Some("panic-test")));
    assert!(100 > workers(), "the test must panic more times than there are workers");
    for panic_index in 0..100 {
        let answer = ask(address, "/panic");
        assert!(answer.starts_with("HTTP/1.1 500"), "panic {panic_index}: {answer}");
    }
    let answer = ask(address, "/ok");
    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok"), "{answer}");
}

/// A chunk that would take the body past MAXIMUM_BODY gets 413, also when its size is the largest number. After
/// more such requests than the pool has workers, the server still answers.
#[test]
fn a_chunk_past_the_body_limit_is_refused() {
    fn route(connection: &mut Connection, request: Request, _: Option<&'static str>) -> Next {
        respond(connection, request.http11, false, 200, &[], b"ok");
        Next::Close
    }
    let ask = |address: SocketAddr, sent: &str| {
        let mut client = TcpStream::connect(address).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        client.write_all(sent.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = client.read_to_string(&mut answer);
        answer
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || accept(listener, route, Some("chunk-test")));
    let head = "POST /c HTTP/1.1\r\nHost: h\r\nTransfer-Encoding: chunked\r\n\r\n";
    for size in [usize::MAX, usize::MAX - 1, MAXIMUM_BODY] {
        let refused = format!("{head}1\r\na\r\n{size:x}\r\n");
        for request_index in 0..workers() + 1 {
            let answer = ask(address, &refused);
            assert!(answer.starts_with("HTTP/1.1 413"), "size {size:x}, request {request_index}: {answer}");
        }
    }
    let answer = ask(address, "GET /ok HTTP/1.1\r\nHost: h\r\n\r\n");
    assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok"), "{answer}");
}

#[test]
fn a_panic_outside_a_route_is_contained() {
    contain_panic(|| panic!("test connection panics"));
}

#[test]
fn stream_slots_are_bounded() {
    let held: Vec<StreamSlot> = std::iter::from_fn(StreamSlot::take).take(maximum_streams() + 5).collect();
    assert_eq!(held.len(), maximum_streams());
    assert!(StreamSlot::take().is_none());
    drop(held);
    assert!(StreamSlot::take().is_some());
}
