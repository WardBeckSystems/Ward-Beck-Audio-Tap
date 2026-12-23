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
fn body(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// An engine with the simulator added as camera 1 (read-back on). Gives both.
fn rig(pedestal: bool) -> (Arc<Engine>, Sim) {
    let sim = Sim::start("127.0.0.1:0", pedestal).expect("sim");
    let e = Engine::new(None);
    let r = api::post(&e, "/api/ptz", &body(json!({"add": {"name": "wide", "address": sim.addr().to_string()}}))).unwrap().unwrap();
    assert_eq!(r["added"], 1);
    e.watch();
    (e, sim)
}

/// Waits up to `ms` for `f` to be true. Why: the worker and the simulator run on their own threads.
fn until(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

/// #188: /api/ptz/cameras lists the simulator, and a move turns it; the read-back reaches GET /api/ptz.
#[test]
fn listed_and_a_move_turns_it() {
    let (e, sim) = rig(false);
    let list = api::cameras(&e);
    assert_eq!(list["cameras"][0]["id"], "cam-1");
    assert_eq!(list["cameras"][0]["name"], "WIDE");
    assert_eq!(list["cameras"][0]["protocol"], "visca");
    assert_eq!(list["cameras"][0]["address"], sim.addr().to_string());
    assert!(list["cameras"][0].get("flow_id").is_some(), "the POOL MANAGER reads flow_id");
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().pan > 5.0), "the head turned right");
    // the read-back follows the head
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["pan"].as_f64().unwrap_or(0.0) > 5.0));
    assert_eq!(api::status(&e)["cameras"]["1"]["online"], true);
}

/// #190: release stops the head within 100 ms (the face sends a zero speed on release).
#[test]
fn release_stops_within_100_ms() {
    let (e, sim) = rig(false);
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0, "tilt_speed": 0.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_v > 0.0));
    let t = Instant::now();
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": 0.0, "tilt_speed": 0.0}))).unwrap().unwrap();
    assert!(until(500, || sim.state().pan_v == 0.0));
    assert!(t.elapsed() < Duration::from_millis(100), "stopped after {:?}", t.elapsed());
    // STOP halts every axis
    api::post(&e, "/api/ptz/1/move", &body(json!({"zoom_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().zoom_v > 0.0));
    api::post(&e, "/api/ptz/1/move", &body(json!({"stop": true}))).unwrap().unwrap();
    assert!(until(300, || sim.state().zoom_v == 0.0 && sim.state().pan_v == 0.0));
}

/// #188: a held stick never queues: 200 moves in a burst reach the head as a handful of messages, the last one wins.
#[test]
fn latest_wins() {
    let (e, sim) = rig(false);
    for i in 0..200 {
        api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": (i % 10) as f64 / 10.0 + 0.05}))).unwrap().unwrap();
    }
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": -1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_v < 0.0), "the last speed won");
    let drives = sim.count(&[0x81, 0x01, 0x06, 0x01]);
    assert!(drives < 40, "{drives} drive messages for 201 moves");
}

/// RATE scales the stick: half rate at full deflection is half speed on the wire.
#[test]
fn rate_scales_the_stick() {
    let (e, sim) = rig(false);
    api::post(&e, "/api/ptz/1/move", &body(json!({"rate": 0.5}))).unwrap().unwrap();
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().pan_v > 0.0));
    let full = 90.0;
    let v = sim.state().pan_v;
    assert!((v - full * 12.0 / 24.0).abs() < 1.0, "pan speed {v}");
    assert_eq!(api::status(&e)["cameras"]["1"]["rate"], 0.5);
}

/// #188: a velocity not refreshed stops the head (a page that died).
#[test]
fn deadman_stops_a_forgotten_move() {
    let (e, sim) = rig(false);
    api::post(&e, "/api/ptz/1/move", &body(json!({"tilt_speed": 0.5}))).unwrap().unwrap();
    assert!(until(1000, || sim.state().tilt_v > 0.0));
    assert!(until(2500, || sim.state().tilt_v == 0.0), "the deadman stopped it");
}

/// #191: the knobs follow the head; turning IRIS with AUTO IRIS lit unlights it; AF and zoom position.
#[test]
fn lens_follows_and_iris_leaves_auto() {
    let (e, sim) = rig(false);
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["autoiris"] == true));
    api::post(&e, "/api/ptz/1/move", &body(json!({"iris": 4.0}))).unwrap().unwrap();
    assert!(until(1000, || !sim.state().autoiris && sim.state().iris == visca::f_to_iris(4.0)));
    assert!(until(1000, || api::status(&e)["cameras"]["1"]["autoiris"] == false));
    api::post(&e, "/api/ptz/1/move", &body(json!({"zoom": 50.0, "autofocus": false}))).unwrap().unwrap();
    assert!(until(1000, || (sim.state().zoom - visca::ZOOM_MAX / 2.0).abs() < 1.0 && !sim.state().autofocus));
    // the head moves by itself (another controller): the read-back follows
    sim.state().zoom = visca::ZOOM_MAX * 0.25;
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["zoom"] == 25.0));
}

/// #192: a head with no ped / dolly says so (axes false); the simulator's pedestal moves with PED.
#[test]
fn ped_and_dolly_only_where_the_head_has_them() {
    let (e, _plain) = rig(false);
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["axes"] == false), "a plain head has no PED / DOLLY");
    let (e, sim) = rig(true);
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["axes"] == true));
    let h0 = sim.state().ped_mm;
    api::post(&e, "/api/ptz/1/move", &body(json!({"ped": 1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().ped_mm > h0 + 50.0), "PED moved the pedestal up");
    api::post(&e, "/api/ptz/1/move", &body(json!({"ped": 0.0, "dolly": -1.0}))).unwrap().unwrap();
    assert!(until(1500, || sim.state().ped_v == 0.0 && sim.state().dolly_mm < -50.0));
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["dolly_mm"].as_f64().unwrap_or(0.0) < -50.0));
}

/// #193: store 1, move, recall 1 with a FLY time → back within the FLY time; the head's memory is set too.
#[test]
fn store_move_recall_flies_back() {
    let (e, sim) = rig(false);
    {
        let mut s = sim.state();
        s.pan = 30.0;
        s.tilt = -10.0;
    }
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["pan"] == 30.0));
    api::post(&e, "/api/ptz/1/preset/1", &body(json!({"store": true}))).unwrap().unwrap();
    assert!(until(1000, || api::status(&e)["cameras"]["1"]["presets"][0] == true));
    assert!(sim.state().memories[0].is_some(), "the head's own memory 0 was set");
    {
        let mut s = sim.state();
        s.pan = -60.0;
        s.tilt = 20.0;
    }
    api::post(&e, "/api/ptz", &body(json!({"fly_s": 0.6}))).unwrap().unwrap();
    let t = Instant::now();
    api::post(&e, "/api/ptz/1/preset/1", &body(json!({}))).unwrap().unwrap();
    // half way it is between the two
    assert!(until(400, || { let p = sim.state().pan; p > -55.0 && p < 25.0 }), "it flew, not cut");
    assert!(until(1500, || (sim.state().pan - 30.0).abs() < 0.2 && (sim.state().tilt + 10.0).abs() < 0.2));
    assert!(t.elapsed() < Duration::from_millis(1200), "arrived after {:?}", t.elapsed());
    // FLY 0 is a cut through the head's memory
    sim.state().pan = 90.0;
    api::post(&e, "/api/ptz", &body(json!({"fly_s": 0}))).unwrap().unwrap();
    api::post(&e, "/api/ptz/1/preset", &body(json!({"recall": 1}))).unwrap().unwrap();
    assert!(until(500, || (sim.state().pan - 30.0).abs() < 0.2));
    // an empty preset is refused, a cleared one goes dark
    assert!(api::post(&e, "/api/ptz/1/preset/2", &body(json!({}))).unwrap().is_err());
    api::post(&e, "/api/ptz/1/preset/1", &body(json!({"clear": true}))).unwrap().unwrap();
    assert!(until(500, || api::status(&e)["cameras"]["1"]["presets"][0] == false));
}

/// #193: PATH runs all stored presets in order, then ends.
#[test]
fn path_runs_the_stored_presets() {
    let (e, sim) = rig(false);
    for (k, pan) in [(1, -40.0), (3, 10.0), (6, 50.0)] {
        sim.state().pan = pan;
        assert!(until(1500, || api::status(&e)["cameras"]["1"]["pan"] == pan));
        api::post(&e, &format!("/api/ptz/1/preset/{k}"), &body(json!({"store": true}))).unwrap().unwrap();
        assert!(until(1000, || api::status(&e)["cameras"]["1"]["presets"][k - 1] == true));
    }
    api::post(&e, "/api/ptz", &body(json!({"fly_s": 0}))).unwrap().unwrap();
    sim.state().pan = 0.0;
    let st = api::post(&e, "/api/ptz", &body(json!({"path": true}))).unwrap().unwrap();
    assert_eq!(st["path_on"], true);
    let mut seen = Vec::new();
    until(5000, || {
        let p = sim.state().pan.round();
        if seen.last() != Some(&p) {
            seen.push(p);
        }
        api::status(&e)["path_on"] == false
    });
    let order: Vec<f64> = seen.into_iter().filter(|p| [-40.0, 10.0, 50.0].contains(p)).collect();
    assert_eq!(order, [-40.0, 10.0, 50.0], "1 → 3 → 6 in order");
}

/// #193 LOOK-AT: the aim math, and the simulator pointed at a placed position.
#[test]
fn look_at_aims_the_head() {
    let p = Place { across: 0.0, along: 0.0, height: 0.0, heading: 0.0 };
    let (pan, tilt) = aim(&p, 1.0, 1.0, 0.0);
    assert!((pan - 45.0).abs() < 1e-9 && tilt.abs() < 1e-9);
    let (pan, _) = aim(&Place { heading: 90.0, ..p }, 1.0, 0.0, 0.0);
    assert!(pan.abs() < 1e-9, "facing +x, a point on +x is straight ahead");
    let (_, tilt) = aim(&p, 0.0, 1.0, 1.0);
    assert!((tilt - 45.0).abs() < 1e-9);
    let (e, sim) = rig(false);
    api::post(&e, "/api/ptz", &body(json!({"camera": 1, "place": {"x": 0, "y": -5, "z": 0, "heading": 0}, "fly_s": 0.2}))).unwrap().unwrap();
    let r = api::post(&e, "/api/ptz/1/look_at", &body(json!({"x": 5, "y": 0, "z": 0}))).unwrap().unwrap();
    assert_eq!(r["pan"], 45.0);
    assert!(until(1500, || (sim.state().pan - 45.0).abs() < 0.2));
}

/// #189: select, tally lamps, names, flow id; an unknown camera is refused.
#[test]
fn select_tally_and_names() {
    let (e, _sim) = rig(false);
    let st = api::post(&e, "/api/ptz", &body(json!({"add": {"name": "Jib", "address": "127.0.0.1:9", "flow_id": "5fbe…"}}))).unwrap().unwrap();
    assert_eq!(st["added"], 2);
    api::post(&e, "/api/ptz", &body(json!({"select": 2}))).unwrap().unwrap();
    api::post(&e, "/api/ptz", &body(json!({"tally": {"camera": 2, "pgm": true}}))).unwrap().unwrap();
    api::post(&e, "/api/ptz", &body(json!({"camera": 1, "name": "high wide"}))).unwrap().unwrap();
    let s = api::status(&e);
    assert_eq!(s["selected"], 2);
    assert_eq!(s["cameras"]["2"]["pgm"], true);
    assert_eq!(s["cameras"]["2"]["pvw"], false);
    assert_eq!(s["cameras"]["1"]["name"], "HIGH WIDE");
    assert_eq!(api::cameras(&e)["cameras"][1]["flow_id"], "5fbe…");
    assert!(api::post(&e, "/api/ptz", &body(json!({"select": 9}))).unwrap().is_err());
    assert!(api::post(&e, "/api/ptz/9/move", &body(json!({"pan_speed": 1}))).unwrap().is_err());
    assert!(api::post(&e, "/api/ptz/x/move", &body(json!({}))).unwrap().is_err());
    assert!(api::post(&e, "/api/other", &body(json!({}))).is_none());
    api::post(&e, "/api/ptz", &body(json!({"remove": 2}))).unwrap().unwrap();
    assert_eq!(api::cameras(&e)["cameras"].as_array().unwrap().len(), 1);
}

/// #188 discovery: a scan of 127.0.0.0/24 on the simulator's port finds it, once.
#[test]
fn scan_finds_the_simulator() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    let e = Engine::new(None);
    let r = api::post(&e, "/api/ptz", &body(json!({"scan": "127.0.0.0/24", "port": sim.addr().port()}))).unwrap().unwrap();
    assert_eq!(r["found"], json!([sim.addr().to_string()]));
    assert_eq!(r["added"], json!([1]));
    let r = api::post(&e, "/api/ptz", &body(json!({"scan": "127.0.0.0/24", "port": sim.addr().port()}))).unwrap().unwrap();
    assert_eq!(r["added"], json!([]), "a known camera is not added twice");
    assert!(api::scan("10.0.0.0/16", 52381, Duration::from_millis(1)).is_err(), "only a /24");
}

/// FreeD read-back: the simulator's D1 messages set pan and the pedestal height of the camera with that id.
#[test]
fn freed_read_back() {
    let (e, sim) = rig(false);
    let port = e.start_freed("127.0.0.1:0").unwrap();
    api::post(&e, "/api/ptz", &body(json!({"camera": 1, "freed_id": 7}))).unwrap().unwrap();
    {
        let mut s = sim.state();
        s.freed_to = Some((format!("127.0.0.1:{port}").parse().unwrap(), 7));
        s.ped_mm = 1500.0;
        s.pan = -12.5;
    }
    assert!(until(1500, || { let c = &api::status(&e)["cameras"]["1"]; c["ped_mm"] == 1500.0 && c["pan"] == -12.5 && c["axes"] == true }));
}

/// Pelco-D over TCP: a move sends a checksummed frame to the serial server.
#[test]
fn pelco_over_tcp() {
    use std::io::Read;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let e = Engine::new(None);
    api::post(&e, "/api/ptz", &body(json!({"add": {"protocol": "pelco-d", "address": addr.to_string(), "pelco_addr": 3}}))).unwrap().unwrap();
    let (mut s, _) = l.accept().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    api::post(&e, "/api/ptz/1/move", &body(json!({"pan_speed": 1.0}))).unwrap().unwrap();
    let mut f = [0u8; 7];
    s.read_exact(&mut f).unwrap();
    assert_eq!(f, crate::pelco::drive(3, 1.0, 0.0, 0.0, 0.0));
    assert!(until(1000, || api::status(&e)["cameras"]["1"]["axes"] == false), "Pelco-D has no PED / DOLLY");
}

/// Every IS-12 parameter of camera 1 reads a value at its pointer once the camera is known.
#[test]
fn every_parameter_reads_a_value() {
    let (e, _sim) = rig(false);
    assert!(until(1500, || api::status(&e)["cameras"]["1"]["iris"].is_number()));
    let st = api::status(&e);
    for p in crate::plugin::params() {
        if p.path.starts_with("ptz/") && !p.path.starts_with("ptz/1/") && p.path.matches('/').count() == 2 {
            continue; // cameras 2 … 8 are not there
        }
        let (_, ptr) = p.get.as_ref().unwrap();
        assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
        let (post, _) = p.set.as_ref().unwrap();
        assert!(post.starts_with("/api/ptz"), "{} sets through {post}", p.path);
    }
    assert_eq!(crate::plugin::params().len(), 3 + 8 * 11);
}

/// #188: a camera numbered past the eight slots gets its own eleven IS-12 parameters when it comes, once; they read
/// its state and set it through its own routes.
#[test]
fn cameras_past_eight_get_parameters() {
    let e = Engine::new(None);
    for _ in 0..10 {
        api::post(&e, "/api/ptz", &body(json!({"add": {"address": "127.0.0.1:9", "protocol": "pelco-d"}}))).unwrap().unwrap();
    }
    assert!(wbs_plugin::params::find("ptz/10/pan").is_none(), "not before declare_cameras");
    crate::plugin::declare_cameras(&e);
    let before = wbs_plugin::params::count();
    crate::plugin::declare_cameras(&e);
    assert_eq!(wbs_plugin::params::count(), before, "declared once");
    let st = api::status(&e);
    for n in [9, 10] {
        let ps: Vec<_> = wbs_plugin::params::all().into_iter().filter(|p| p.param.path.starts_with(&format!("ptz/{n}/"))).collect();
        assert_eq!(ps.len(), 11, "camera {n}");
        for p in ps {
            let (_, ptr) = p.param.get.as_ref().unwrap();
            assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.param.path);
            assert!(p.param.set.as_ref().unwrap().0.starts_with(&format!("/api/ptz/{n}/")), "{}", p.param.path);
        }
    }
    assert!(wbs_plugin::params::find("ptz/11/pan").is_none());
}

/// A Sony BRC-X1000 head: five pan nibbles, its own steps a degree, focus running backwards, an iris table.
#[test]
fn a_named_model_is_moved_with_its_own_numbers() {
    let sim = Sim::start("127.0.0.1:0", false).unwrap();
    sim.state().profile = &crate::profile::BRC_X1000;
    sim.state().focus = 0x8000 as f64;
    let engine = Engine::new(None);
    let add = json!({"add": {"address": sim.addr().to_string(), "model": "sony-brc-x1000"}});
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
    api::post(&engine, "/api/ptz", &body(json!({"add": {"address": sim.addr().to_string()}}))).unwrap().unwrap();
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
    api::post(&engine, "/api/ptz", &body(json!({"add": {"address": sim.addr().to_string()}}))).unwrap().unwrap();
    api::post(&engine, "/api/ptz/1/move", &body(json!({"zoom": 50.0}))).unwrap().unwrap();
    assert!(until(3000, || (sim.state().zoom - 8192.0).abs() < 1.0), "the zoom arrives");
    assert!(sim.count(&[0x81, 0x01, 0x04, 0x47]) >= 4);
}

/// #189: a TSL tally for camera 3 lights it red; preview lights it green; a camera with no TSL address stays dark.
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
