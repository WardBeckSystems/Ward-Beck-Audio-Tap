// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The engine against the simulator: each "Done when" of #188 … #193 that needs no picture, on 127.0.0.1.
//!
//! Why: the bucket must be proven without a robotic head. Each test runs its own engine and its own simulator on a
//! free port, so they run in parallel and touch nothing of the live Tap.

use crate::api;
use crate::engine::{aim, Engine, Place};
use crate::sim::Sim;
use crate::visca;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A body as the routes read it.
fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// An engine with the simulator added as camera 1 (read-back on). Gives both.
fn rig(pedestal: bool) -> (Arc<Engine>, Sim) {
    let sim = Sim::start("127.0.0.1:0", pedestal).expect("sim");
    let engine = Engine::new(None);
    let reply = api::post(&engine, "/api/ptz", &body(json!({"add": {"name": "wide", "address": sim.address().to_string()}}))).unwrap().unwrap();
    assert_eq!(reply["added"], 1);
    engine.watch();
    (engine, sim)
}

/// Waits up to `milliseconds` for `check` to be true. Why: the worker and the simulator run on their own threads.
fn until(milliseconds: u64, mut check: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(milliseconds);
    while Instant::now() < end {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check()
}

/// #188: /api/ptz/cameras lists the simulator, and a move turns it; the read-back reaches GET /api/ptz.
#[test]
fn listed_and_a_move_turns_it() {
    let (engine, sim) = rig(false);
    let list = api::cameras(&engine);
    assert_eq!(list["cameras"][0]["id"], "cam-1");
    assert_eq!(list["cameras"][0]["name"], "WIDE");
    assert_eq!(list["cameras"][0]["protocol"], "visca");
    assert_eq!(list["cameras"][0]["address"], sim.address().to_string());
    assert!(list["cameras"][0].get("flow_id").is_some(), "the POOL MANAGER reads flow_id");
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().pan > 5.0), "the head turned right");
    // the read-back follows the head
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["pan"].as_f64().unwrap_or(0.0) > 5.0));
    assert_eq!(api::status(&engine)["cameras"]["1"]["online"], true);
}

/// #190: release stops the head within 100 milliseconds (the face sends a zero speed on release).
#[test]
fn release_stops_within_100_milliseconds() {
    let (engine, sim) = rig(false);
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0, "tilt_speed": 0.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_speed_now > 0.0));
    let released_at = Instant::now();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": 0.0, "tilt_speed": 0.0}))).unwrap().unwrap();
    assert!(until(500, || sim.state().pan_speed_now == 0.0));
    assert!(released_at.elapsed() < Duration::from_millis(100), "stopped after {:?}", released_at.elapsed());
    // STOP halts every axis
    api::post(&engine, "/api/ptz/1/move", &body(json!({"zoom_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().zoom_speed_now > 0.0));
    api::post(&engine, "/api/ptz/1/move", &body(json!({"stop": true}))).unwrap().unwrap();
    assert!(until(300, || sim.state().zoom_speed_now == 0.0 && sim.state().pan_speed_now == 0.0));
}

/// #188: a held stick never queues: 200 moves in a burst reach the head as a handful of messages, the last one wins.
#[test]
fn latest_wins() {
    let (engine, sim) = rig(false);
    for step in 0..200 {
        api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": (step % 10) as f64 / 10.0 + 0.05}))).unwrap().unwrap();
    }
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": -1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_speed_now < 0.0), "the last speed won");
    let drives = sim.count(&[0x81, 0x01, 0x06, 0x01]);
    assert!(drives < 40, "{drives} drive messages for 201 moves");
}

/// RATE scales the stick: half rate at full deflection is half speed on the wire.
#[test]
fn rate_scales_the_stick() {
    let (engine, sim) = rig(false);
    api::post(&engine, "/api/ptz/1/move", &body(json!({"rate": 0.5}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_speed_now > 0.0));
    let full = 90.0;
    let speed = sim.state().pan_speed_now;
    assert!((speed - full * 12.0 / 24.0).abs() < 1.0, "pan speed {speed}");
    assert_eq!(api::status(&engine)["cameras"]["1"]["rate"], 0.5);
}

/// #188: a velocity not refreshed stops the head (a page that died).
#[test]
fn deadman_stops_a_forgotten_move() {
    let (engine, sim) = rig(false);
    api::post(&engine, "/api/ptz/1/move", &body(json!({"tilt_speed": 0.5}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().tilt_speed_now > 0.0));
    assert!(until(2500, || sim.state().tilt_speed_now == 0.0), "the deadman stopped it");
}

/// #191: the knobs follow the head; turning IRIS with AUTO IRIS lit unlights it; AF and zoom position.
#[test]
fn lens_follows_and_iris_leaves_auto() {
    let (engine, sim) = rig(false);
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["autoiris"] == true));
    api::post(&engine, "/api/ptz/1/move", &body(json!({"iris": 4.0}))).unwrap().unwrap();
    assert!(until(1000, || !sim.state().autoiris && sim.state().iris == visca::aperture_to_iris(4.0)));
    assert!(until(1000, || api::status(&engine)["cameras"]["1"]["autoiris"] == false));
    api::post(&engine, "/api/ptz/1/move", &body(json!({"zoom": 50.0, "autofocus": false}))).unwrap().unwrap();
    assert!(until(1000, || (sim.state().zoom - visca::ZOOM_MAXIMUM / 2.0).abs() < 1.0 && !sim.state().autofocus));
    // the head moves by itself (another controller): the read-back follows
    sim.state().zoom = visca::ZOOM_MAXIMUM * 0.25;
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["zoom"] == 25.0));
}

/// #192: a head with no pedestal / dolly says so (axes false); the simulator's pedestal moves with `PED`.
#[test]
fn pedestal_and_dolly_only_where_the_head_has_them() {
    let (engine, _plain) = rig(false);
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["axes"] == false), "a plain head has no PED / DOLLY");
    let (engine, sim) = rig(true);
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["axes"] == true));
    let start_height = sim.state().pedestal_millimetres;
    api::post(&engine, "/api/ptz/1/move", &body(json!({"ped": 1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().pedestal_millimetres > start_height + 50.0), "PED moved the pedestal up");
    api::post(&engine, "/api/ptz/1/move", &body(json!({"ped": 0.0, "dolly": -1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().pedestal_speed_now == 0.0 && sim.state().dolly_millimetres < -50.0));
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["dolly_mm"].as_f64().unwrap_or(0.0) < -50.0));
}

/// #193: store 1, move, recall 1 with a FLY time → back within the FLY time; the head's memory is set too.
#[test]
fn store_move_recall_flies_back() {
    let (engine, sim) = rig(false);
    {
        let mut state = sim.state();
        state.pan = 30.0;
        state.tilt = -10.0;
    }
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["pan"] == 30.0));
    api::post(&engine, "/api/ptz/1/preset/1", &body(json!({"store": true}))).unwrap().unwrap();
    assert!(until(1000, || api::status(&engine)["cameras"]["1"]["presets"][0] == true));
    assert!(sim.state().memories[0].is_some(), "the head's own memory 0 was set");
    {
        let mut state = sim.state();
        state.pan = -60.0;
        state.tilt = 20.0;
    }
    api::post(&engine, "/api/ptz", &body(json!({"fly_s": 0.6}))).unwrap().unwrap();
    let recalled_at = Instant::now();
    api::post(&engine, "/api/ptz/1/preset/1", &body(json!({}))).unwrap().unwrap();
    // half way it is between the two
    assert!(until(400, || { let pan = sim.state().pan; pan > -55.0 && pan < 25.0 }), "it flew, not cut");
    assert!(until(1500, || (sim.state().pan - 30.0).abs() < 0.2 && (sim.state().tilt + 10.0).abs() < 0.2));
    assert!(recalled_at.elapsed() < Duration::from_millis(1200), "arrived after {:?}", recalled_at.elapsed());
    // FLY 0 is a cut through the head's memory
    sim.state().pan = 90.0;
    api::post(&engine, "/api/ptz", &body(json!({"fly_s": 0}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz/1/preset", &body(json!({"recall": 1}))).unwrap().unwrap();
    assert!(until(500, || (sim.state().pan - 30.0).abs() < 0.2));
    // an empty preset is refused, a cleared one goes dark
    assert!(api::post(&engine, "/api/ptz/1/preset/2", &body(json!({}))).unwrap().is_err());
    api::post(&engine, "/api/ptz/1/preset/1", &body(json!({"clear": true}))).unwrap().unwrap();
    assert!(until(500, || api::status(&engine)["cameras"]["1"]["presets"][0] == false));
}

/// #193: PATH runs all stored presets in order, then ends.
#[test]
fn path_runs_the_stored_presets() {
    let (engine, sim) = rig(false);
    for (preset, pan) in [(1, -40.0), (3, 10.0), (6, 50.0)] {
        sim.state().pan = pan;
        assert!(until(1500, || api::status(&engine)["cameras"]["1"]["pan"] == pan));
        api::post(&engine, &format!("/api/ptz/1/preset/{preset}"), &body(json!({"store": true}))).unwrap().unwrap();
        assert!(until(1000, || api::status(&engine)["cameras"]["1"]["presets"][preset - 1] == true));
    }
    api::post(&engine, "/api/ptz", &body(json!({"fly_s": 0}))).unwrap().unwrap();
    sim.state().pan = 0.0;
    let status = api::post(&engine, "/api/ptz", &body(json!({"path": true}))).unwrap().unwrap();
    assert_eq!(status["path_on"], true);
    let mut seen = Vec::new();
    until(5000, || {
        let pan = sim.state().pan.round();
        if seen.last() != Some(&pan) {
            seen.push(pan);
        }
        api::status(&engine)["path_on"] == false
    });
    let order: Vec<f64> = seen.into_iter().filter(|pan| [-40.0, 10.0, 50.0].contains(pan)).collect();
    assert_eq!(order, [-40.0, 10.0, 50.0], "1 → 3 → 6 in order");
}

/// #193 LOOK-AT: the aim math, and the simulator pointed at a placed position.
#[test]
fn look_at_aims_the_head() {
    let place = Place { across: 0.0, along: 0.0, height: 0.0, heading: 0.0 };
    let (pan, tilt) = aim(&place, 1.0, 1.0, 0.0);
    assert!((pan - 45.0).abs() < 1e-9 && tilt.abs() < 1e-9);
    let (pan, _) = aim(&Place { heading: 90.0, ..place }, 1.0, 0.0, 0.0);
    assert!(pan.abs() < 1e-9, "facing +x, a point on +x is straight ahead");
    let (_, tilt) = aim(&place, 0.0, 1.0, 1.0);
    assert!((tilt - 45.0).abs() < 1e-9);
    let (engine, sim) = rig(false);
    api::post(&engine, "/api/ptz", &body(json!({"camera": 1, "place": {"x": 0, "y": -5, "z": 0, "heading": 0}, "fly_s": 0.2}))).unwrap().unwrap();
    let reply = api::post(&engine, "/api/ptz/1/look_at", &body(json!({"x": 5, "y": 0, "z": 0}))).unwrap().unwrap();
    assert_eq!(reply["pan"], 45.0);
    assert!(until(1500, || (sim.state().pan - 45.0).abs() < 0.2));
}

/// #189: select, tally lamps, names, flow id; an unknown camera is refused.
#[test]
fn select_tally_and_names() {
    let (engine, _sim) = rig(false);
    let status = api::post(&engine, "/api/ptz", &body(json!({"add": {"name": "Jib", "address": "127.0.0.1:9", "flow_id": "5fbe…"}}))).unwrap().unwrap();
    assert_eq!(status["added"], 2);
    api::post(&engine, "/api/ptz", &body(json!({"select": 2}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz", &body(json!({"tally": {"camera": 2, "pgm": true}}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz", &body(json!({"camera": 1, "name": "high wide"}))).unwrap().unwrap();
    let status = api::status(&engine);
    assert_eq!(status["selected"], 2);
    assert_eq!(status["cameras"]["2"]["pgm"], true);
    assert_eq!(status["cameras"]["2"]["pvw"], false);
    assert_eq!(status["cameras"]["1"]["name"], "HIGH WIDE");
    assert_eq!(api::cameras(&engine)["cameras"][1]["flow_id"], "5fbe…");
    assert!(api::post(&engine, "/api/ptz", &body(json!({"select": 9}))).unwrap().is_err());
    assert!(api::post(&engine, "/api/ptz/9/move", &body(json!({"pan_speed": 1}))).unwrap().is_err());
    assert!(api::post(&engine, "/api/ptz/x/move", &body(json!({}))).unwrap().is_err());
    assert!(api::post(&engine, "/api/other", &body(json!({}))).is_none());
    api::post(&engine, "/api/ptz", &body(json!({"remove": 2}))).unwrap().unwrap();
    assert_eq!(api::cameras(&engine)["cameras"].as_array().unwrap().len(), 1);
}

/// #188 discovery: a scan of 127.0.0.0/24 on the simulator's port finds it, once.
#[test]
fn scan_finds_the_simulator() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    let engine = Engine::new(None);
    let reply = api::post(&engine, "/api/ptz", &body(json!({"scan": "127.0.0.0/24", "port": sim.address().port()}))).unwrap().unwrap();
    assert_eq!(reply["found"], json!([sim.address().to_string()]));
    assert_eq!(reply["added"], json!([1]));
    let reply = api::post(&engine, "/api/ptz", &body(json!({"scan": "127.0.0.0/24", "port": sim.address().port()}))).unwrap().unwrap();
    assert_eq!(reply["added"], json!([]), "a known camera is not added twice");
    assert!(api::scan("10.0.0.0/16", 52381, Duration::from_millis(1)).is_err(), "only a /24");
}

/// A scan takes the answers of the addresses it asked, and no others.
#[test]
fn scan_takes_no_answer_it_did_not_ask_for() {
    // This one waits for the inquiry to 127.0.0.1, then two others answer the scan: a port it did not ask, and a network
    // it did not ask. The asked one answers with another sequence number, and then as it must.
    let asked = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = asked.local_addr().unwrap().port();
    let camera = std::thread::spawn(move || {
        let mut buffer = [0u8; 64];
        let (length, scanner) = asked.recv_from(&mut buffer).unwrap();
        let sequence = crate::visca::unwrap(&buffer[..length]).unwrap().1;
        let answer = |sequence: u32| crate::visca::wrap(crate::visca::PAYLOAD_REPLY, sequence, &[0x90, 0x50, 0x00, 0x20, 0x05, 0x11, 0x01, 0x00, 0x02, 0xFF]);
        std::net::UdpSocket::bind("127.0.0.1:0").unwrap().send_to(&answer(sequence), scanner).unwrap();
        std::net::UdpSocket::bind(("127.0.9.1", port)).unwrap().send_to(&answer(sequence), scanner).unwrap();
        asked.send_to(&answer(sequence + 1), scanner).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        asked.send_to(&answer(sequence), scanner).unwrap();
    });
    let found = api::scan("127.0.0.0/24", port, Duration::from_millis(600)).unwrap();
    camera.join().unwrap();
    assert_eq!(found, [format!("127.0.0.1:{port}")]);
}

/// FreeD read-back: the simulator's D1 messages set pan and the pedestal height of the camera with that id.
#[test]
fn freed_read_back() {
    let (engine, sim) = rig(false);
    let port = engine.start_freed("127.0.0.1:0").unwrap();
    api::post(&engine, "/api/ptz", &body(json!({"camera": 1, "freed_id": 7}))).unwrap().unwrap();
    {
        let mut state = sim.state();
        state.freed_to = Some((format!("127.0.0.1:{port}").parse().unwrap(), 7));
        state.pedestal_millimetres = 1500.0;
        state.pan = -12.5;
    }
    assert!(until(1500, || { let camera = &api::status(&engine)["cameras"]["1"]; camera["ped_mm"] == 1500.0 && camera["pan"] == -12.5 && camera["axes"] == true }));
}

/// Local only: a receiver is refused on any address but loopback.
#[test]
fn local_only_listens_on_loopback() {
    use crate::engine::refused_off_loopback;
    assert!(refused_off_loopback("0.0.0.0:40000", true).is_err());
    assert!(refused_off_loopback("192.0.2.10:40000", true).is_err());
    assert!(refused_off_loopback("127.0.0.1:40000", true).is_ok());
    assert!(refused_off_loopback("[::1]:40000", true).is_ok());
    assert!(refused_off_loopback("0.0.0.0:40000", false).is_ok());
}

/// Pelco-D over TCP (Transmission Control Protocol): a move sends a checksummed frame to the serial server.
#[test]
fn pelco_over_tcp() {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let engine = Engine::new(None);
    api::post(&engine, "/api/ptz", &body(json!({"add": {"protocol": "pelco-d", "address": address.to_string(), "pelco_addr": 3}}))).unwrap().unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    let mut frame = [0u8; 7];
    stream.read_exact(&mut frame).unwrap();
    assert_eq!(frame, crate::pelco::drive(3, 1.0, 0.0, 0.0, 0.0));
    assert!(until(1000, || api::status(&engine)["cameras"]["1"]["axes"] == false), "Pelco-D has no PED / DOLLY");
}

/// Every IS-12 parameter of camera 1 reads a value at its pointer once the camera is known.
#[test]
fn every_parameter_reads_a_value() {
    let (engine, _sim) = rig(false);
    assert!(until(1500, || api::status(&engine)["cameras"]["1"]["iris"].is_number()));
    let status = api::status(&engine);
    for parameter in crate::plugin::parameters() {
        if parameter.path.starts_with("ptz/") && !parameter.path.starts_with("ptz/1/") && parameter.path.matches('/').count() == 2 {
            continue; // cameras 2 … 8 are not there
        }
        let (_, pointer) = parameter.get.as_ref().unwrap();
        assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
        let (route, _) = parameter.set.as_ref().unwrap();
        assert!(route.starts_with("/api/ptz"), "{} sets through {route}", parameter.path);
    }
    assert_eq!(crate::plugin::parameters().len(), 4 + 8 * 11);
}

/// #188: a camera numbered past the eight slots gets its own eleven IS-12 parameters when it comes, once; they read
/// its state and set it through its own routes.
#[test]
fn cameras_past_eight_get_parameters() {
    let engine = Engine::new(None);
    for _ in 0..10 {
        api::post(&engine, "/api/ptz", &body(json!({"add": {"address": "127.0.0.1:9", "protocol": "pelco-d"}}))).unwrap().unwrap();
    }
    assert!(wbs_plugin::params::find("ptz/10/pan").is_none(), "not before declare_cameras");
    crate::plugin::declare_cameras(&engine);
    let before = wbs_plugin::params::count();
    crate::plugin::declare_cameras(&engine);
    assert_eq!(wbs_plugin::params::count(), before, "declared once");
    let status = api::status(&engine);
    for number in [9, 10] {
        let declared: Vec<_> = wbs_plugin::params::all().into_iter().filter(|parameter| parameter.param.path.starts_with(&format!("ptz/{number}/"))).collect();
        assert_eq!(declared.len(), 11, "camera {number}");
        for parameter in declared {
            let (_, pointer) = parameter.param.get.as_ref().unwrap();
            assert!(status.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.param.path);
            assert!(parameter.param.set.as_ref().unwrap().0.starts_with(&format!("/api/ptz/{number}/")), "{}", parameter.param.path);
        }
    }
    assert!(wbs_plugin::params::find("ptz/11/pan").is_none());
}

/// A Sony BRC-X1000 head: five pan nibbles, its own steps a degree, focus running backwards, an iris table.
#[test]
fn a_named_model_is_moved_with_its_own_numbers() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    sim.state().profile = &crate::profile::SONY_X1000;
    sim.state().focus = 0x8000 as f64;
    let engine = Engine::new(None);
    let add = json!({"add": {"address": sim.address().to_string(), "model": "sony-brc-x1000"}});
    api::post(&engine, "/api/ptz", &body(add)).unwrap().unwrap();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"pan": 120.0, "tilt": -20.0, "focus": 100.0, "iris": 2.0}))).unwrap().unwrap();
    assert!(until(3000, || (sim.state().pan - 120.0).abs() < 0.1 && (sim.state().tilt + 20.0).abs() < 0.1), "the head turns");
    assert!(until(3000, || sim.state().focus == 0.0), "focus at far is wire 0000");
    assert!(until(3000, || sim.state().iris == 0x15), "the widest iris it has");
    assert!(until(3000, || {
        engine.watch();
        let status = api::status(&engine);
        status["cameras"]["1"]["pan"] == 120.0 && status["cameras"]["1"]["focus"] == 100.0 && status["cameras"]["1"]["iris"] == 2.8
    }), "read back in degrees");
    assert!(api::post(&engine, "/api/ptz", &body(json!({"camera": 1, "model": "nonsense"}))).unwrap().is_err());
}

/// A head whose answers do not fit the camera's model is reported, not turned by wrong numbers.
#[test]
fn the_wrong_model_is_said() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    sim.state().profile = &crate::profile::ILME_FR7;
    let engine = Engine::new(None);
    api::post(&engine, "/api/ptz", &body(json!({"add": {"address": sim.address().to_string()}}))).unwrap().unwrap();
    assert!(until(3000, || {
        engine.watch();
        api::status(&engine)["cameras"]["1"]["error"].as_str().is_some_and(|error| error.contains("set the camera's model"))
    }), "the fault names the model");
}

/// Both command buffers busy (error 03): the command is sent again until the head takes it.
#[test]
fn a_busy_head_is_asked_again() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    sim.state().busy_answers = 3;
    let engine = Engine::new(None);
    api::post(&engine, "/api/ptz", &body(json!({"add": {"address": sim.address().to_string()}}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"zoom": 50.0}))).unwrap().unwrap();
    assert!(until(3000, || (sim.state().zoom - 8192.0).abs() < 1.0), "the zoom arrives");
    assert!(sim.count(&[0x81, 0x01, 0x04, 0x47]) >= 4);
}

/// #189: a TSL (Television Systems Limited tally protocol) tally for camera 3 lights it red; preview lights it green; a camera with no TSL address stays dark.
#[test]
fn a_tsl_tally_lights_camera_3() {
    let engine = Engine::new(None);
    for port in [1, 2, 3] {
        api::post(&engine, "/api/ptz", &body(json!({"add": {"address": format!("127.0.0.1:{port}"), "protocol": "pelco-d"}}))).unwrap().unwrap();
    }
    api::post(&engine, "/api/ptz", &body(json!({"camera": 3, "tsl_address": 7}))).unwrap().unwrap();
    let reply = api::post(&engine, "/api/ptz", &body(json!({"tsl": "127.0.0.1:0"}))).unwrap().unwrap();
    let port = reply["tsl_port"].as_u64().unwrap() as u16;
    let mixer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut message = [b' '; 18];
    message[0] = 0x87;
    message[1] = 0x31;
    mixer.send_to(&message, ("127.0.0.1", port)).unwrap();
    assert!(until(1000, || api::status(&engine)["cameras"]["3"]["pgm"] == true), "red");
    assert_eq!(api::status(&engine)["cameras"]["1"]["pgm"], false);
    message[1] = 0x32;
    mixer.send_to(&message, ("127.0.0.1", port)).unwrap();
    assert!(until(1000, || api::status(&engine)["cameras"]["3"]["pvw"] == true), "green");
    assert_eq!(api::status(&engine)["cameras"]["3"]["pgm"], false);
}

#[test]
fn dmx_carries_the_faders_the_tally_and_a_deadman() {
    let (engine, _simulator) = rig(true);
    let number = engine.cameras()[0].configuration().number;
    let output = crate::dmx::Output::default();
    engine.drive(number, [None, None, None, None, Some(1.0), Some(-1.0)]).unwrap();
    engine.tally(number, true, false).unwrap();
    let at = (number as usize - 1) * crate::dmx::SLOTS;
    let slots = crate::dmx::frame(&engine, &output, Instant::now());
    assert_eq!([slots[at], slots[at + 4], slots[at + 5], slots[at + 7]], [128, 255, 1, 255]);
    // no control refreshes the speed: the faders go back to still, the tally stays
    let later = crate::dmx::frame(&engine, &output, Instant::now() + crate::engine::DEADMAN * 2);
    assert_eq!([later[at + 4], later[at + 5], later[at + 7]], [128, 128, 255]);
}

#[test]
fn dmx_refuses_what_it_cannot_send() {
    let (engine, _simulator) = rig(false);
    assert!(engine.set_dmx(&serde_json::json!({"universe": 0})).is_err());
    assert!(engine.set_dmx(&serde_json::json!({"address": 506})).is_err());
    assert_eq!(engine.dmx(), crate::dmx::Output::default());
    engine.set_dmx(&serde_json::json!({"enabled": true, "universe": 7, "address": 17})).unwrap();
    assert_eq!((engine.dmx().enabled, engine.dmx().universe, engine.dmx().address), (true, 7, 17));
}

/// What a caller sends has limits: the number of a camera, its heading and its serial device.
#[test]
fn what_a_caller_sends_has_limits() {
    let place = Place { across: 0.0, along: 0.0, height: 0.0, heading: 0.0 };
    for (heading, pan) in [(90.0, -90.0), (270.0, 90.0), (-450.0, 90.0), (0.0, 0.0)] {
        assert!((aim(&Place { heading, ..place }, 0.0, 1.0, 0.0).0 - pan).abs() < 1e-9, "{heading}");
    }
    assert!(aim(&Place { heading: 1e300, ..place }, 1.0, 0.0, 0.0).0.is_finite());
    let engine = Engine::new(None);
    let add = |number: u64| api::post(&engine, "/api/ptz", &body(json!({"add": {"address": "127.0.0.1:9", "protocol": "pelco-d", "n": number}}))).unwrap();
    assert!(add(4_000_000_000).is_err() && engine.cameras().is_empty());
    assert_eq!(crate::engine::configuration_of(&json!({"address": "127.0.0.1:9", "n": 4_000_000_000u64})).unwrap().number, 0);
    let file = std::env::temp_dir().join(format!("wbs-ptz-not-a-device-{}", std::process::id()));
    std::fs::write(&file, "as it was").unwrap();
    for target in [file.to_str().unwrap().to_string(), format!("/dev/..{}", file.display())] {
        assert!(crate::driver::PelcoDriver::open(&target, 1).is_err_and(|error| error.contains("not a serial device")), "{target}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "as it was");
    let _ = std::fs::remove_file(&file);
    // one FreeD listener
    let port = engine.start_freed("127.0.0.1:0").unwrap();
    assert_eq!(engine.start_freed("127.0.0.1:0"), Ok(port));
    assert!(engine.start_freed("127.0.0.1:1").is_err());
}
