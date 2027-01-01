// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the TALLY LAMPS (lamps.rs): the lights, the channels, the health, the outputs and the ON AIR light of a venue.
//!
//! Why a separate file: lamps.rs was longer than a file may be (host/tests/file-length.py).

use super::*;
use std::net::{TcpListener, UdpSocket};

fn set(lamps: &mut Lamps, body: Value) {
    apply(lamps, body.as_object().unwrap(), Instant::now()).unwrap();
}

#[test]
fn states_channels_and_health() {
    assert_eq!(light_of(Colour::Red, Colour::Off, true).state, State::Programme, "programme wins over record");
    assert_eq!(light_of(Colour::Green, Colour::Green, true).state, State::Record);
    let light = light_of(Colour::Red, Colour::Green, false);
    assert_eq!(channels(light, 50, None), [127, 0, 0, 0, 127, 0, 128, 127]);
    assert_eq!(channels(light, 50, Some(true)), [255, 255, 255, 255, 255, 255, 128, 255]);
    let mut lamps = Lamps::new();
    set(&mut lamps, json!({"lamp": 2, "follow": "lamp 3"}));
    let now = Instant::now();
    assert!(!lamps.stale(2, now + Duration::from_secs(100)), "never heard is not stale");
    set(&mut lamps, json!({"health": 2, "battery_volts": 3.1, "signal_decibel_milliwatts": -70, "firmware": "1.2", "address": "aa:bb"}));
    assert!(lamps.low_battery(2) && !lamps.stale(2, now));
    assert!(lamps.stale(2, now + Duration::from_secs(31)), "a lamp that stops reporting is stale");
    assert!(apply(&mut lamps, json!({"health": 9}).as_object().unwrap(), now).is_err());
    assert!(apply(&mut lamps, json!({"lamp": 1, "follow": "lamp 17"}).as_object().unwrap(), now).is_err());
    set(&mut lamps, json!({"mqtt": {"host": "broker", "username": "u", "password": "p"}}));
    let mut again = Lamps::new();
    for body in saved(&lamps).as_array().unwrap() {
        set(&mut again, body.clone());
    }
    assert_eq!((again.broker.clone(), again.devices.clone()), (lamps.broker.clone(), lamps.devices.clone()));
    let shown = reply(&lamps, now).to_string();
    assert!(shown.contains("\"password_set\":true") && !shown.contains("\"password\":"), "the password is never given out");
    assert!(quiet(r#"{"mqtt": {"password": "p"}}"#));
}

/// Stand-in lamps: a socket that reads the sACN (Streaming Architecture for Control Networks), and a broker that reads the MQTT (Message Queuing Telemetry Transport) and sends a health report. The
/// lamp follows programme and preview from the tally map both ways.
#[test]
fn a_stand_in_lamp_follows_the_map() {
    let _alone = alone();
    let lamp = UdpSocket::bind("127.0.0.1:0").unwrap();
    lamp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let broker = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = broker.local_addr().unwrap().port();
    wbs_tally::set("vmix/src/1/program", "t", "t", json!(true), "tap");
    post(json!({"lamp": 1, "follow": "lamp 1"}).as_object().unwrap()).unwrap();
    post(json!({"mqtt": {"on": true, "host": "127.0.0.1", "port": port, "username": "tally", "password": "secret"}}).as_object().unwrap()).unwrap();
    let mut output = Output::default();
    tick(&mut output);
    // sACN to the stand-in lamp's port
    {
        let mut lamps = lock();
        lamps.sacn.on = true;
        lamps.sacn.destination = "127.0.0.1".into();
    }
    let wanted = lock().sacn.clone();
    let sender = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "test", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(lamp.local_addr().unwrap().port());
    output.sender = Some((sender, wanted));
    tick(&mut output);
    let mut buffer = [0u8; 1024];
    let length = lamp.recv(&mut buffer).unwrap();
    // 126 bytes of header, then the slots
    let slots = &buffer[126..length];
    assert_eq!(&slots[..8], &[255, 0, 0, 255, 0, 0, 128, 255]);
    assert_eq!(wbs_tally::value("tally/device/1/state"), Some(json!("programme")));

    let current = lock().broker.clone();
    let generation = lock().broker_generation;
    let client = std::thread::spawn(move || session(&current, generation));
    let (mut connection, _) = broker.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut received = Vec::new();
    let mut next = |connection: &mut TcpStream| loop {
        if let Some(found) = mqtt::take(&mut received).unwrap() {
            return found;
        }
        let mut chunk = [0u8; 1024];
        let length = connection.read(&mut chunk).unwrap();
        assert!(length > 0);
        received.extend_from_slice(&chunk[..length]);
    };
    let (first, body) = next(&mut connection);
    let text = String::from_utf8_lossy(&body).into_owned();
    assert!(first == 0x10 && body[7] == 0xE6 && text.contains("wbs/tally/tap") && text.contains("offline") && text.contains("secret"));
    connection.write_all(&[0x20, 2, 0, 0]).unwrap();
    let (_, body) = next(&mut connection);
    assert_eq!(mqtt::published(&body), Some(("wbs/tally/tap", &b"online"[..])));
    assert_eq!(next(&mut connection).0, 0x82);
    let (first, body) = next(&mut connection);
    let (topic, payload) = mqtt::published(&body).unwrap();
    assert_eq!((first, topic), (0x31, "wbs/tally/1/state"), "retained");
    let payload: Value = serde_json::from_slice(payload).unwrap();
    assert_eq!((payload["state"].as_str(), payload["left"].as_str(), payload["fail_safe"].as_str()), (Some("programme"), Some("#ff0000"), Some("off")));
    // preview now
    wbs_tally::set("vmix/src/1/program", "t", "t", json!(false), "tap");
    wbs_tally::set("vmix/src/1/preview", "t", "t", json!(true), "tap");
    std::thread::sleep(MINIMUM);
    tick(&mut output);
    let (_, body) = next(&mut connection);
    assert!(String::from_utf8_lossy(mqtt::published(&body).unwrap().1).contains("preview"));
    let mut report = mqtt::publish("wbs/tally/1/health", r#"{"battery_volts": 3.9, "firmware": "7"}"#);
    report[0] = 0x30; // as a live message, not a retained one
    connection.write_all(&report).unwrap();
    for _ in 0..100 {
        if status()["lamps"][0]["firmware"] == "7" {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(status()["lamps"][0]["battery_volts"], 3.9);
    post(json!({"mqtt": {"on": false}}).as_object().unwrap()).unwrap();
    client.join().unwrap().unwrap();
    post(json!({"lamp": 1, "follow": ""}).as_object().unwrap()).unwrap();
}

const MINIMUM: Duration = Duration::from_millis(30);

/// Holds the one lamp table of the crate for one test. Why: two tests that change the broker's settings at the
/// same time end each other's session.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn venue_state(name: &str, state: &str) {
    wbs_tally::set(&format!("venue/{name}/state"), "t", "SHOWS", json!(state), "tap");
}

/// Reads the next MQTT packet of a connection.
fn next_packet(connection: &mut TcpStream, received: &mut Vec<u8>) -> (u8, Vec<u8>) {
    loop {
        if let Some(found) = mqtt::take(received).unwrap() {
            return found;
        }
        let mut chunk = [0u8; 1024];
        let length = connection.read(&mut chunk).unwrap();
        assert!(length > 0);
        received.extend_from_slice(&chunk[..length]);
    }
}

/// The rules of a venue lamp with no socket: the light of each state, the follow text, the fail state.
#[test]
fn a_venue_lamp_and_its_fail_state() {
    assert_eq!(venue_light("on_air").unwrap(), Light { state: State::Programme, left: [255, 0, 0], right: [255, 0, 0] });
    let rehearse = venue_light("rehearse").unwrap();
    assert_eq!((rehearse.state.name(), rehearse.state.code(), rehearse.left), ("rehearse", 96, [255, 160, 0]));
    assert_eq!(venue_light("off_air").unwrap(), Light::default());
    assert!(venue_light("").is_none(), "no state: the lamp keeps its light");
    assert_eq!(channels(rehearse, 100, None), [255, 160, 0, 255, 160, 0, 96, 255]);
    assert!(follows("venue arena") && !follows("venue ") && !follows("venue Arena 2") && !follows("venue a/b"));
    let mut lamps = Lamps::new();
    assert_eq!(lamps.venue_fail_safe, "programme", "a Tap lost during a show leaves the light red");
    set(&mut lamps, json!({"lamp": 4, "follow": "venue arena"}));
    set(&mut lamps, json!({"lamp": 5, "follow": "lamp 1"}));
    set(&mut lamps, json!({"fail_safe": "programme"}));
    let now = Instant::now();
    let fail_of = |lamps: &Lamps, number: usize| serde_json::from_str::<Value>(&state_message(lamps, number, now).unwrap()).unwrap()["fail_safe"].as_str().unwrap().to_string();
    // nothing heard since the start: dark, not known, and no red when the Tap is lost
    assert_eq!(fail_of(&lamps, 4), "off");
    assert_eq!(reply(&lamps, now)["lamps"][0]["known"], false);
    assert_eq!(reply(&lamps, now)["venues"], json!([{"name": "arena", "state": "", "lamps": [4], "unproven": [4]}]));
    for (state, fail) in [("on_air", "programme"), ("rehearse", "off"), ("off_air", "off")] {
        lamps.lights.insert(4, venue_light(state).unwrap());
        lamps.venue_known.insert(4, true);
        assert_eq!(fail_of(&lamps, 4), fail, "{state}");
        let message = state_message(&lamps, 4, now).unwrap();
        assert!(state != "rehearse" || (!message.contains("#ff0000") && !message.contains("programme")), "nothing in rehearsal says red or programme: {message}");
        assert_eq!(reply(&lamps, now)["venues"][0]["state"], state);
    }
    assert_eq!(fail_of(&lamps, 5), "programme", "a camera lamp keeps the setting of the camera lamps");
    lamps.lights.insert(4, venue_light("on_air").unwrap());
    set(&mut lamps, json!({"venue_fail_safe": "off"}));
    assert_eq!(fail_of(&lamps, 4), "off");
    // a lamp that reports is proven; a lamp that follows something new starts dark
    set(&mut lamps, json!({"health": 4, "battery_volts": 3.9}));
    assert_eq!(reply(&lamps, now)["venues"][0]["unproven"], json!([]));
    set(&mut lamps, json!({"lamp": 4, "follow": "venue studio"}));
    assert!(!lamps.lights.contains_key(&4) && !lamps.venue_known.contains_key(&4));
    let mut again = Lamps::new();
    for body in saved(&lamps).as_array().unwrap() {
        set(&mut again, body.clone());
    }
    assert_eq!((again.venue_fail_safe.as_str(), again.devices[&4].follow.as_str()), ("off", "venue studio"));
}

/// A stand-in ON AIR light: a socket that reads the sACN and a broker that reads the MQTT. It goes red, amber and
/// dark with the state of its venue. A microphone or a camera changes nothing: only the venue state is read.
/// With no answer from the store the light keeps its last state.
#[test]
fn a_stand_in_on_air_light_follows_its_venue() {
    let _alone = alone();
    let light = UdpSocket::bind("127.0.0.1:0").unwrap();
    light.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut output = Output::default();
    let sender = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "test", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(light.local_addr().unwrap().port());
    // lamp 9, with a universe of its own: channels 1 to 8 of it
    let mut lamps = Lamps::new();
    set(&mut lamps, json!({"lamp": 9, "follow": "venue concerthall", "universe": 7, "record_from": "vmix/src/1/program"}));
    lamps.sacn.on = true;
    lamps.sacn.destination = "127.0.0.1".into();
    output.sender = Some((sender, lamps.sacn.clone()));
    let shown = |lamps: &mut Lamps, output: &mut Output, state: Option<&str>| {
        if let Some(light) = state.and_then(venue_light) {
            lamps.lights.insert(9, light);
        }
        // each send is a new moment, so that the sender does not hold unchanged data back
        std::thread::sleep(MINIMUM);
        send_sacn(lamps, output, Instant::now());
        let mut buffer = [0u8; 1024];
        let length = light.recv(&mut buffer).unwrap();
        buffer[126..length][..8].to_vec()
    };
    assert_eq!(shown(&mut lamps, &mut output, Some("on_air")), [255, 0, 0, 255, 0, 0, 128, 255]);
    assert_eq!(shown(&mut lamps, &mut output, Some("rehearse")), [255, 160, 0, 255, 160, 0, 96, 255], "amber, and the state code of rehearsal");
    assert_eq!(shown(&mut lamps, &mut output, Some("off_air")), [0, 0, 0, 0, 0, 0, 0, 255]);

    // the whole round, with the store: the shared lamp table of the crate
    venue_state("concerthall", "on_air");
    wbs_tally::set("vmix/src/1/program", "t", "t", json!(false), "tap");
    post(json!({"lamp": 9, "follow": "venue concerthall", "record_from": "vmix/src/1/preview"}).as_object().unwrap()).unwrap();
    post(json!({"lamp": 10, "follow": "venue openfield"}).as_object().unwrap()).unwrap();
    let mut round = Output::default();
    tick(&mut round);
    let lamp = |number: u64| status()["lamps"].as_array().unwrap().iter().find(|lamp| lamp["number"] == number).cloned().unwrap();
    assert_eq!((lamp(9)["state"].as_str(), lamp(9)["known"].as_bool()), (Some("programme"), Some(true)));
    assert_eq!((lamp(10)["state"].as_str(), lamp(10)["known"].as_bool()), (Some("off"), Some(false)), "nothing heard of this venue: dark and not known");
    assert_eq!(wbs_tally::value("tally/device/9/state"), Some(json!("programme")));
    venue_state("concerthall", "rehearse");
    tick(&mut round);
    assert_eq!(lamp(9)["state"], "rehearse");
    assert_eq!(lamp(9)["left"], "#ffa000");
    venue_state("concerthall", "off_air");
    wbs_tally::set("vmix/src/1/preview", "t", "t", json!(true), "tap");
    tick(&mut round);
    assert_eq!(lamp(9)["state"], "off", "the record tally is ignored for a venue lamp");
    venue_state("concerthall", "on_air");
    tick(&mut round);
    // a word that is no state (the store has not answered properly): the light keeps its last state
    venue_state("concerthall", "?");
    tick(&mut round);
    assert_eq!(lamp(9)["state"], "programme");
    let venues = status()["venues"].clone();
    assert_eq!(venues[0], json!({"name": "concerthall", "state": "on_air", "lamps": [9], "unproven": [9]}));

    // MQTT: the retained state says programme and the fail state programme only while ON AIR
    let broker = TcpListener::bind("127.0.0.1:0").unwrap();
    let settings = Broker { on: true, host: "127.0.0.1".into(), port: broker.local_addr().unwrap().port(), username: String::new(), password: String::new(), prefix: "wbs/venue-test".into() };
    let generation = lock().broker_generation;
    let session_settings = settings.clone();
    let client = std::thread::spawn(move || session(&session_settings, generation));
    let (mut connection, _) = broker.accept().unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut received = Vec::new();
    assert_eq!(next_packet(&mut connection, &mut received).0, 0x10);
    connection.write_all(&[0x20, 2, 0, 0]).unwrap();
    let mut state_of_nine = |connection: &mut TcpStream| loop {
        let (_, body) = next_packet(connection, &mut received);
        if let Some(("wbs/venue-test/9/state", payload)) = mqtt::published(&body) {
            return serde_json::from_slice::<Value>(payload).unwrap();
        }
    };
    let message = state_of_nine(&mut connection);
    assert_eq!((message["state"].as_str(), message["left"].as_str(), message["fail_safe"].as_str()), (Some("programme"), Some("#ff0000"), Some("programme")));
    venue_state("concerthall", "rehearse");
    tick(&mut round);
    let message = state_of_nine(&mut connection);
    assert_eq!((message["state"].as_str(), message["fail_safe"].as_str()), (Some("rehearse"), Some("off")));
    assert!(!message.to_string().contains("#ff0000") && !message.to_string().contains("programme"), "no message in rehearsal says red or programme");
    lock().broker_generation += 1;
    client.join().unwrap().unwrap();
    post(json!({"lamp": 9, "follow": ""}).as_object().unwrap()).unwrap();
    post(json!({"lamp": 10, "follow": ""}).as_object().unwrap()).unwrap();
}
