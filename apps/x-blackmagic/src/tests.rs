// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Stand-in devices on 127.0.0.1: an ATEM switcher on UDP (User Datagram Protocol), a Videohub router and a HyperDeck
//! recorder on TCP (Transmission Control Protocol). No real device is used.

use super::*;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream, UdpSocket};

fn set(body: Value) -> Result<Value, String> {
    post(body.as_object().unwrap())
}

fn wait_for(what: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..300 {
        tick();
        let state = status_with_numbers();
        if what(&state) {
            return state;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("not reached: {}", status());
}

fn tally_is(path: &str, value: Value) {
    for _ in 0..300 {
        tick();
        if wbs_tally::value(path) == Some(value.clone()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{path} is {:?}, not {value}", wbs_tally::value(path));
}

/// Reads packets until one that is not only an acknowledgement.
fn command_from(switcher: &UdpSocket) -> Vec<u8> {
    let mut buffer = [0u8; 2048];
    loop {
        let length = switcher.recv(&mut buffer).unwrap();
        let packet = atem::read(&buffer[..length]).unwrap();
        if packet.flags & atem::RELIABLE != 0 {
            return packet.payload.to_vec();
        }
    }
}

#[test]
fn a_stand_in_switcher_reaches_the_tally_and_takes_commands() {
    let switcher = UdpSocket::bind("127.0.0.1:0").unwrap();
    switcher.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    set(json!({"device": 1, "kind": "atem", "host": "127.0.0.1", "port": switcher.local_addr().unwrap().port(), "on": true, "tally": true})).unwrap();
    let mut buffer = [0u8; 2048];
    let (length, client) = switcher.recv_from(&mut buffer).unwrap();
    let hello = atem::read(&buffer[..length]).unwrap();
    assert_eq!((hello.flags, hello.payload), (atem::HELLO, &[1u8, 0, 0, 0, 0, 0, 0, 0][..]));
    switcher.connect(client).unwrap();
    switcher.send(&atem::write(atem::HELLO, hello.session, 0, 0, &[2, 0, 0, 0, 0, 0, 0, 0])).unwrap();
    assert_eq!(atem::read(&{ let length = switcher.recv(&mut buffer).unwrap(); buffer[..length].to_vec() }).unwrap().flags, atem::ACKNOWLEDGE);
    let mut state = atem::command(b"_pin", b"STAND-IN ATEM");
    let mut input = vec![0, 3];
    input.extend_from_slice(b"JIB\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0JIB\0");
    state.extend(atem::command(b"InPr", &input));
    state.extend(atem::command(b"PrgI", &[0, 0, 0, 3]));
    state.extend(atem::command(b"PrvI", &[0, 0, 0, 0]));
    state.extend(atem::command(b"TlSr", &[0, 1, 0, 3, 1]));
    state.extend(atem::command(b"InCm", &[1, 0, 0, 0]));
    switcher.send(&atem::write(atem::RELIABLE, 0x8001, 0, 1, &state)).unwrap();
    let length = switcher.recv(&mut buffer).unwrap();
    assert_eq!(&buffer[..6], &[0x80, 12, 0x80, 0x01, 0, 1], "the packet is acknowledged by its number: {length}");
    wait_for(|state| state["by_number"]["1"]["switcher"]["inputs"][0]["program"] == true);
    tally_is("blackmagic/1/input/3/program", json!(true));
    tally_is("tally/external/src/3/program", json!(true));
    tally_is("tally/external/src/3/name", json!("JIB"));
    let declared: Vec<String> = wbs_plugin::params::all().into_iter().map(|parameter| parameter.param.path.clone()).collect();
    assert!(["blackmagic/1/me/1/cut", "blackmagic/1/me/1/program"].iter().all(|path| declared.iter().any(|found| found == path)), "{declared:?}");
    set(json!({"device": 1, "cut": true})).unwrap();
    assert_eq!(command_from(&switcher), atem::cut(0));
    set(json!({"device": 1, "preview": 3})).unwrap();
    assert_eq!(command_from(&switcher), atem::select(0, 3, true));
    set(json!({"device": 1, "auto": true})).unwrap();
    assert_eq!(command_from(&switcher), atem::automatic(0));
    assert!(set(json!({"device": 1, "output": 1, "input": 1})).is_err(), "not a router");
    set(json!({"device": 1, "on": false})).unwrap();
    tally_is("tally/external/src/3/program", json!(false));
}

fn line_from(reader: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line.trim_end().to_string()
}

#[test]
fn a_stand_in_router_is_read_and_routed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    set(json!({"device": 2, "kind": "videohub", "host": "127.0.0.1", "port": listener.local_addr().unwrap().port(), "on": true})).unwrap();
    let (mut connection, _) = listener.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    connection.write_all(b"VIDEOHUB DEVICE:\nModel name: STAND-IN HUB\nVideo inputs: 4\nVideo outputs: 2\n\nINPUT LABELS:\n0 CAM\n1 VTR\n\nVIDEO OUTPUT ROUTING:\n0 0\n1 1\n\n").unwrap();
    wait_for(|state| state["by_number"]["2"]["router"]["outputs"][1]["input"] == 2);
    tally_is("blackmagic/2/output/2/input", json!(2));
    set(json!({"device": 2, "output": 2, "input": 4})).unwrap();
    let mut reader = BufReader::new(connection.try_clone().unwrap());
    let mut line = line_from(&mut reader);
    while line != "VIDEO OUTPUT ROUTING:" {
        line = line_from(&mut reader);
    }
    assert_eq!(line_from(&mut reader), "1 3");
    connection.write_all(b"ACK\n\nVIDEO OUTPUT ROUTING:\n1 3\n\n").unwrap();
    tally_is("blackmagic/2/output/2/input", json!(4));
    set(json!({"device": 2, "remove": true})).unwrap();
}

#[test]
fn a_stand_in_recorder_is_read_and_driven() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    set(json!({"device": 3, "kind": "hyperdeck", "host": "127.0.0.1", "port": listener.local_addr().unwrap().port(), "on": true})).unwrap();
    let (mut connection, _) = listener.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(connection.try_clone().unwrap());
    assert_eq!(line_from(&mut reader), "remote: enable: true");
    connection.write_all(b"500 connection info:\r\nmodel: STAND-IN DECK\r\n\r\n200 ok\r\n208 transport info:\r\nstatus: stopped\r\nslot id: 1\r\nclip id: 2\r\n\r\n").unwrap();
    wait_for(|state| state["by_number"]["3"]["deck"]["status"] == "stopped");
    set(json!({"device": 3, "transport": "record"})).unwrap();
    while line_from(&mut reader) != "record" {}
    connection.write_all(b"200 ok\r\n508 transport info:\r\nstatus: record\r\n\r\n").unwrap();
    tally_is("blackmagic/3/transport", json!("record"));
    set(json!({"device": 3, "clip": 5})).unwrap();
    while line_from(&mut reader) != "goto: clip id: 5" {}
    drop((connection, reader, listener));
    wait_for(|state| state["by_number"]["3"]["connected"] == false);
    assert!(set(json!({"device": 3, "transport": "play"})).is_err(), "no order is kept for later");
    tally_is("blackmagic/3/transport", json!(""));
    set(json!({"device": 3, "remove": true})).unwrap();
}

#[test]
fn a_device_with_ever_new_inputs_cannot_fill_the_store() {
    let mut written = HashMap::new();
    let say = |written: &mut HashMap<String, Value>, first: usize, count: usize| changes(written, (first..first + count).map(|number| (format!("input/{number}"), ("NAME".to_string(), json!(true)))).collect());
    assert_eq!(say(&mut written, 0, 1000).len(), 1000);
    assert_eq!(say(&mut written, 0, 1000).len(), 0, "nothing changed");
    assert_eq!(say(&mut written, 500, 1000).len(), 1000, "500 new ones, and 500 that go out");
    for round in 1..20 {
        say(&mut written, round * 1000, 1000);
    }
    assert_eq!(written.len(), MOST_PATHS);
    assert_eq!(say(&mut written, 0, 1).iter().filter(|(path, _, value)| path == "input/0" && *value == true).count(), 1, "a known one still changes");
}
