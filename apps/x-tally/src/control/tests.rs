// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of control.rs.

use super::*;

fn set(body: Value) -> Value {
    post(body.as_object().unwrap()).unwrap()
}

fn wait_for(what: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..200 {
        tick(&mut Sockets::default(), &no_sender);
        let state = status();
        if what(&state) {
            return state;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("not reached: {}", status());
}

/// The whole way with real sockets: a test sender over UDP (User Datagram Protocol) and TCP (Transmission Control Protocol) makes displays, which are IS-12 parameters and
/// IS-07 tallies; a set of a parameter reaches a TSL (Television Systems Limited tally protocol) receiver; a route follows the picture of a receiver.
#[test]
fn a_sender_makes_displays_and_a_set_reaches_a_receiver() {
    let state = set(json!({"input": 1, "address": "127.0.0.1", "port": 0, "on": true, "priority": 2}));
    let udp_port = state["inputs"][0]["port"].as_u64().unwrap() as u16;
    let state = set(json!({"input": 2, "address": "127.0.0.1", "port": 0, "protocol": "tcp", "screen": 3, "on": true}));
    let tcp_port = state["inputs"][1]["port"].as_u64().unwrap() as u16;
    let display = Display { version_5: true, screen: 1, index: 5, left: Colour::Red, middle: Colour::Off, right: Colour::Green, brightness: 3, text: "CAM 5".into() };
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    sender.send_to(&wbs_tsl::display_message(&display, 1, true).unwrap(), ("127.0.0.1", udp_port)).unwrap();
    let state = wait_for(|state| state["displays"]["1.5"]["text"] == "CAM 5");
    assert_eq!((state["displays"]["1.5"]["left"].as_str(), state["displays"]["1.5"]["right"].as_str(), state["displays"]["1.5"]["source"].as_str()), (Some("red"), Some("green"), Some("TSL IN 1")));
    let mut connection = TcpStream::connect(("127.0.0.1", tcp_port)).unwrap();
    connection.write_all(&wbs_tsl::version_5_tcp(&wbs_tsl::display_message(&display, 1, true).unwrap())).unwrap();
    wait_for(|state| state["displays"]["3.5"]["text"] == "CAM 5");
    tick(&mut Sockets::default(), &no_sender);
    assert_eq!(wbs_tally::value("tsl/1/5/left"), Some(json!("red")));
    assert_eq!(wbs_tally::value("tsl/1/5/text"), Some(json!("CAM 5")));
    let declared: Vec<String> = wbs_plugin::params::all().into_iter().map(|parameter| parameter.param.path.clone()).collect();
    assert!(["tsl/1/5/text", "tsl/1/5/left", "tsl/3/5/heard"].iter().all(|path| declared.iter().any(|found| found == path)));

    // out: a TSL receiver as destination 8, the route of address 9 showing the picture that "receiver-1" takes
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    crate::post(json!({"dest": 8, "host": "127.0.0.1", "port": receiver.local_addr().unwrap().port(), "proto": "udp", "version": "5"}).as_object().unwrap()).unwrap();
    set(json!({"display": "1.5", "picture": "sender-b"}));
    set(json!({"output": 1, "destination": 8, "address": 9, "screen": 2, "receiver": "receiver-1"}));
    // what an IS-12 set of the parameter sends
    set(json!({"display": "1.5", "text": "BY IS-12"}));
    let mut sockets = Sockets::default();
    let receive = |sockets: &mut Sockets, taken: &str| {
        let taken = taken.to_string();
        tick(sockets, &move |_| Some(taken.clone()));
        let mut buffer = [0u8; 2048];
        let mut last = None;
        receiver.set_nonblocking(false).unwrap();
        while let Ok(length) = receiver.recv(&mut buffer) {
            last = wbs_tsl::parse(&buffer[..length]).pop();
            receiver.set_nonblocking(true).unwrap();
        }
        last.expect("a display arrives")
    };
    let arrived = receive(&mut sockets, "sender-b");
    assert_eq!((arrived.screen, arrived.index, arrived.text.as_str(), arrived.left), (2, 9, "BY IS-12", Colour::Red));
    // the route changes to another picture: the lamps of that place go out
    sockets.senders_at = None;
    std::thread::sleep(Duration::from_millis(20));
    let arrived = receive(&mut sockets, "sender-c");
    assert_eq!((arrived.text.as_str(), arrived.left), ("", Colour::Off));
    // Ever new displays: the tallies of the first ones stay, and no more than the limit are written.
    for round in 0..3u16 {
        let mut control = lock();
        for index in 0..400u16 {
            control.table.report((40 + round, index), 1, 1, Content::default(), Instant::now(), Duration::from_secs(60));
        }
        // the table makes room as a new input would: it forgets the displays of the round before
        drop(control);
        tick(&mut Sockets::default(), &no_sender);
        for index in 0..400u16 {
            lock().table.release((40 + round, index), 1);
        }
    }
    assert!(lock().declared.len() <= crate::display::DISPLAYS && lock().written.len() <= crate::display::DISPLAYS * 6, "{}", lock().written.len());

    // released by hand: the input's content again
    set(json!({"display": "1.5", "release": true}));
    assert_eq!(status()["displays"]["1.5"]["text"], "CAM 5");

    // an IS-07 tally drives the lamps
    set(json!({"display": "1.5", "program_from": "vmix/src/12/program"}));
    wbs_tally::set("vmix/src/12/program", "t", "t", json!(false), "tap");
    wait_for(|state| state["displays"]["1.5"]["left"] == "off" && state["displays"]["1.5"]["source"] == "IS-07");
    wbs_tally::set("vmix/src/12/program", "t", "t", json!(true), "tap");
    wait_for(|state| state["displays"]["1.5"]["left"] == "red");
    set(json!({"input": 1, "on": false}));
    set(json!({"input": 2, "on": false}));
    assert!(post(json!({"input": 9}).as_object().unwrap()).is_err());
    assert!(post(json!({"display": "1.5", "left": "blue"}).as_object().unwrap()).is_err());
}

/// Eight silent connections do not keep the ninth out: one of them closes, and the sender that comes again is heard.
#[test]
fn a_silent_connection_gives_its_place() {
    let state = set(json!({"input": 7, "address": "127.0.0.1", "port": 0, "protocol": "tcp", "on": true}));
    let port = state["inputs"][6]["port"].as_u64().unwrap() as u16;
    let _silent: Vec<TcpStream> = (0..CONNECTIONS).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
    let display = Display { version_5: true, screen: 70, index: 1, left: Colour::Red, middle: Colour::Off, right: Colour::Off, brightness: 3, text: "NINTH".into() };
    let bytes = wbs_tsl::version_5_tcp(&wbs_tsl::display_message(&display, 70, true).unwrap());
    let started = Instant::now();
    while status()["displays"]["70.1"]["text"] != "NINTH" {
        assert!(started.elapsed() < Duration::from_secs(10), "the ninth is never heard");
        if let Ok(mut connection) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = connection.write_all(&bytes);
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    set(json!({"input": 7, "on": false}));
}

#[test]
fn the_last_word_for_every_display_counts_and_the_pictures_have_a_limit() {
    let mut control = Control::new();
    let (now, stale_after) = (Instant::now(), Duration::from_secs(60));
    for index in 0..3 {
        control.table.report((1, index), 1, 1, Content::default(), now, stale_after);
    }
    let display = |index: u16, left: Colour| Display { version_5: true, screen: 1, index, left, middle: Colour::Off, right: Colour::Off, brightness: 3, text: String::new() };
    // one packet with four displays: the head of the first, then each display after its own head of six bytes
    let messages = [display(u16::MAX, Colour::Red), display(1, Colour::Red), display(u16::MAX, Colour::Green), display(2, Colour::Red)].map(|display| wbs_tsl::display_message(&display, 1, true).unwrap());
    let mut packet = messages[0].clone();
    messages[1..].iter().for_each(|message| packet.extend_from_slice(&message[6..]));
    let length = (packet.len() - 2) as u16;
    packet[..2].copy_from_slice(&length.to_le_bytes());
    take(&mut control, 0, &packet, now);
    let left = |control: &Control, index: u16| control.table.shown((1, index), now, stale_after).unwrap().content.left;
    assert_eq!((left(&control, 0), left(&control, 1), left(&control, 2)), (Colour::Green, Colour::Green, Colour::Red));
    let mut bind = |index: usize| apply(&mut control, json!({"display": format!("2.{index}"), "picture": "a"}).as_object().unwrap(), now);
    assert!((0..DISPLAYS).all(|index| bind(index).is_ok()));
    assert!(bind(DISPLAYS).is_err() && bind(0).is_ok());
}

/// A TEST gives back a value set by hand, a second TEST lasts its whole time, and a held TEST ends when the page
/// stops repeating it (XTM (Ward-Beck XTM console) issue 449).
#[test]
fn a_test_returns_the_hand_and_ends_by_itself() {
    let (mut control, start) = (Control::new(), Instant::now());
    let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
    let send = |control: &mut Control, body: Value, now: Instant| apply(control, body.as_object().unwrap(), now).unwrap();
    let shown_at = |control: &Control, now: Instant| reply(control, now)["displays"]["0.5"].clone();
    send(&mut control, json!({"display": "0.5", "text": "BY HAND", "left": "green"}), at(0));
    send(&mut control, json!({"test": "0.5"}), at(100));
    let shown = shown_at(&control, at(200));
    assert_eq!((shown["text"].as_str(), shown["source"].as_str(), shown["test"].as_bool()), (Some("TEST"), Some("TEST"), Some(true)));
    // a second TEST 2 seconds later: the first end time (3.1 seconds) no longer ends it
    send(&mut control, json!({"test": "0.5"}), at(2_100));
    settle_tests(&mut control, at(3_200));
    assert_eq!(shown_at(&control, at(3_200))["text"], "TEST");
    settle_tests(&mut control, at(5_100));
    let shown = shown_at(&control, at(5_100));
    assert_eq!((shown["text"].as_str(), shown["left"].as_str(), shown["source"].as_str(), shown["test"].as_bool()), (Some("BY HAND"), Some("green"), Some("HAND"), Some(false)));
    // held by a page: repeated each second it stays, without a repeat it ends after 3 seconds
    send(&mut control, json!({"test": "0.5", "on": true, "holder": "window-1"}), at(6_000));
    send(&mut control, json!({"test": "0.5", "on": true, "holder": "window-1"}), at(7_000));
    settle_tests(&mut control, at(9_900));
    assert_eq!(shown_at(&control, at(9_900))["test"], true);
    settle_tests(&mut control, at(10_000));
    assert_eq!(shown_at(&control, at(10_000))["text"], "BY HAND");
    // released by the hand: at once (it had shown for more than half a second)
    send(&mut control, json!({"test": "0.5", "on": true, "holder": "window-1"}), at(11_000));
    send(&mut control, json!({"test": "0.5", "on": false, "holder": "window-1"}), at(12_000));
    settle_tests(&mut control, at(12_000));
    assert_eq!(shown_at(&control, at(12_000))["test"], false);
    assert!(apply(&mut control, json!({"test": "0.5", "on": 3}).as_object().unwrap(), at(0)).is_err());
}

#[test]
fn what_is_saved_is_restored() {
    let mut control = Control::new();
    for body in [json!({"input": 3, "on": true, "protocol": "tcp", "screen": 4, "priority": 9}), json!({"output": 2, "destination": 3, "address": 7, "show": "0.1"}), json!({"display": "0.1", "picture": "abc", "program_from": "a/b"})] {
        apply(&mut control, body.as_object().unwrap(), Instant::now()).unwrap();
    }
    let mut again = Control::new();
    restore(&mut again, &saved(&control));
    assert_eq!(saved(&again), saved(&control));
}
