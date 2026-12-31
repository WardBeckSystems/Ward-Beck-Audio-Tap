// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The module against a real exchange (XTM.WBSps.ca#266), with no host and no page: its own threads, its own flows.
//! Line 1 calls line 2. Run with test-exchange.sh; without the exchange the test is ignored.

use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_mxl::MxlFlow;

const RATE: f64 = 48_000.0;

fn post(value: Value) {
    wbs_phone::post(value.as_object().unwrap()).unwrap_or_else(|error| panic!("{value}: {error}"));
}

fn line(number: usize) -> Value {
    wbs_phone::status()["lines"][number - 1].clone()
}

fn wait_for(what: &str, seconds: u64, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(seconds), "no {what}: {}", wbs_phone::status()["lines"]);
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Writes a tone into a new flow, in step with the clock, until the test ends.
fn tone(id: &str, hertz: f64, directory: &std::path::Path) {
    let flow = Arc::new(MxlFlow::new(&directory.to_string_lossy(), "test", id, id, RATE as u32, 2, 480_000, 256, "rack"));
    flow.set_clock_locked(false);
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    std::thread::spawn(move || {
        let (start, mut written) = (Instant::now(), 0u64);
        loop {
            let due = (start.elapsed().as_secs_f64() * RATE) as u64;
            let block: Vec<f64> = (written..due).map(|sample| 0.2 * (std::f64::consts::TAU * hertz * sample as f64 / RATE).sin()).collect();
            written = due;
            wbs_mxl::write_planar(&flow, &[block.clone(), block]);
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// The level of one frequency in the last second of the receive flow of line `number`.
fn level(number: usize, hertz: f64) -> f64 {
    let reader = wbs_rackio::Reader::open(&format!("wbs-telephone-{number}")).expect("the receive flow");
    let (head, length) = (reader.head().unwrap(), reader.ring_length());
    let samples = reader.read((head + length - RATE as usize) % length, RATE as usize);
    let (mut cosine, mut sine) = (0.0, 0.0);
    for (position, sample) in samples[0].iter().enumerate() {
        let angle = std::f64::consts::TAU * hertz * position as f64 / RATE;
        cosine += f64::from(*sample) * angle.cos();
        sine += f64::from(*sample) * angle.sin();
    }
    (cosine * cosine + sine * sine).sqrt() * 2.0 / RATE
}

/// Line 1 calls line 2, both go on air, and each hears the other's programme and never its own.
fn call_and_listen(exchange_container: &str) {
    post(json!({"line": 1, "dial": "102"}));
    wait_for("ringing on line 2", 10, || line(2)["call"] == "ringing");
    assert_eq!(line(2)["caller"], "101", "{exchange_container}");
    post(json!({"line": 2, "answer": true}));
    wait_for("a connected call", 10, || line(1)["call"] == "connected" && line(2)["call"] == "connected");
    assert_eq!((&line(1)["codec"], &line(2)["codec"]), (&json!("G.722"), &json!("G.722")), "both ends take the wideband");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(level(2, 700.0) < 0.001, "answered off air: nothing on the flow yet");
    post(json!({"line": 1, "on_air": true}));
    post(json!({"line": 2, "on_air": true}));
    std::thread::sleep(Duration::from_millis(2500));
    // line 1 sends the 700 hertz programme and (asked for, left out) its own caller: line 2 hears 700 only
    let (programme, other) = (level(2, 700.0), level(1, 1900.0));
    let (own_at_two, own_at_one) = (level(2, 1900.0), level(1, 700.0));
    println!("heard: {programme:.4} at line 2, {other:.4} at line 1; own voice back: {own_at_two:.5} and {own_at_one:.5}");
    assert!(programme > 0.02 && other > 0.02);
    assert!(own_at_two < programme / 100.0 && own_at_one < other / 100.0, "mix-minus");
    post(json!({"line": 1, "digits": "5"}));
    std::thread::sleep(Duration::from_millis(600));
    assert!(level(2, 770.0) > 0.01, "the keypad tone arrives");
    post(json!({"line": 1, "hold": true}));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(level(2, 700.0) < 0.001 && level(1, 1900.0) < 0.001, "held: silent both ways");
    post(json!({"line": 1, "drop": true}));
    wait_for("the end of the call", 10, || line(1)["call"] == "idle" && line(2)["call"] == "idle");
    assert!(line(1)["codec"].is_null() && line(2)["codec"].is_null(), "no call, no codec");
}

/// Lines 3 and 4 as the secure extensions 106 and 107: over the exchange's TLS (Transport Layer Security) port, which
/// is known here by its address, with its certificate authority in the file that the Tap trusts; the audio encrypted.
fn secure_lines_call_and_listen(exchange: &str, folder: &std::path::Path) {
    let authority = std::env::var("WBS_TEST_EXCHANGE_AUTHORITY").expect("run test-exchange.sh");
    let host = exchange.rsplit_once(':').map_or(exchange, |(host, _)| host);
    for (number, user) in [(3, "106"), (4, "107")] {
        post(json!({"chain": {"slot": format!("caller{number}"), "index": 2, "on": false}}));
        post(json!({"chain": {"slot": format!("send{number}"), "index": 0, "on": false}}));
        // no port: a secure line takes 5061 by itself
        post(json!({"line": number, "exchange": host, "user": user, "password": format!("test-{user}"), "secure": true}));
    }
    post(json!({"line": 3, "send": ["programme"]}));
    post(json!({"line": 4, "send": ["music"]}));
    // the authority of the exchange is not trusted yet: no registration, and the reason is shown
    wait_for("a refused certificate", 30, || line(3)["error"].as_str().is_some_and(|error| error.contains("certificate")));
    assert_eq!((&line(3)["registration"], &line(3)["trusted_certificates"]), (&json!("failed"), &json!(false)));
    std::fs::copy(authority, folder.join("telephone-trusted-certificates.pem")).unwrap();
    // the file is read when a line starts: secure off and on starts it again
    for number in [3, 4] {
        post(json!({"line": number, "secure": false}));
        post(json!({"line": number, "secure": true}));
    }
    wait_for("registration of the secure lines", 40, || line(3)["registration"] == "registered" && line(4)["registration"] == "registered");
    assert_eq!((&line(3)["secure"], &line(3)["trusted_certificates"], &line(1)["secure"]), (&json!(true), &json!(true), &json!(false)));
    post(json!({"line": 3, "dial": "107"}));
    wait_for("ringing on line 4", 10, || line(4)["call"] == "ringing");
    post(json!({"line": 4, "answer": true}));
    wait_for("a connected secure call", 10, || line(3)["call"] == "connected" && line(4)["call"] == "connected");
    post(json!({"line": 3, "on_air": true}));
    post(json!({"line": 4, "on_air": true}));
    // The level is looked at each second for up to 12 seconds: on a busy computer the audio of a new call has gaps.
    let (mut programme, mut other) = (0.0, 0.0);
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(1000));
        (programme, other) = (level(4, 700.0), level(3, 1900.0));
        if programme > 0.02 && other > 0.02 {
            break;
        }
    }
    println!("heard over the secure lines: {programme:.4} at line 4, {other:.4} at line 3");
    assert!(programme > 0.02 && other > 0.02);
    post(json!({"line": 3, "drop": true}));
    wait_for("the end of the secure call", 10, || line(3)["call"] == "idle" && line(4)["call"] == "idle");
}

#[test]
#[ignore = "needs the test exchange: test-exchange.sh"]
fn two_lines_call_each_other_and_recover_after_the_exchange_restarts() {
    let exchange = std::env::var("WBS_TEST_EXCHANGE").expect("run test-exchange.sh");
    let container = std::env::var("WBS_TEST_EXCHANGE_CONTAINER").expect("run test-exchange.sh");
    let folder = std::env::temp_dir().join(format!("wbs-phone-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    std::env::set_var("WBS_SHM_BASE", folder.join("shm"));
    wbs_phone::plug();
    wbs_phone::worker::start();
    wbs_phone::calls::start();
    tone("programme", 700.0, &folder);
    tone("music", 1900.0, &folder);
    for (number, user) in [(1, "101"), (2, "102")] {
        // the noise reducer learns a steady tone as noise: out, so that the tones can be measured
        post(json!({"chain": {"slot": format!("caller{number}"), "index": 2, "on": false}}));
        // the echo canceller, keyed by a steady tone that is nowhere in the send, adds a little of that tone
        // (measured 30 decibels under the programme): out, so that the null measurement is of the mix-minus alone
        post(json!({"chain": {"slot": format!("send{number}"), "index": 0, "on": false}}));
        post(json!({"line": number, "exchange": exchange, "user": user, "password": format!("test-{user}")}));
    }
    post(json!({"line": 1, "send": ["programme", "wbs-telephone-1"]}));
    post(json!({"line": 2, "send": ["music"]}));
    wait_for("registration", 20, || line(1)["registration"] == "registered" && line(2)["registration"] == "registered");
    wait_for("the own caller left out of the send", 5, || line(1)["left_out"] == json!(["wbs-telephone-1"]));
    call_and_listen(&container);
    secure_lines_call_and_listen(&exchange, &folder);

    // the exchange restarts: the lines register again with nobody looking
    assert!(std::process::Command::new("docker").args(["restart", &container]).status().unwrap().success());
    std::thread::sleep(Duration::from_secs(5));
    // the next renewal (half of 120 seconds) is not waited for: a call is what proves the exchange knows the lines
    wait_for("a ringing line after the restart", 90, || {
        if line(1)["call"] == "idle" {
            post(json!({"line": 1, "dial": "102"}));
        }
        std::thread::sleep(Duration::from_secs(2));
        line(2)["call"] == "ringing"
    });
    post(json!({"line": 1, "drop": true}));
    wait_for("the end of the call", 10, || line(1)["call"] == "idle" && line(2)["call"] == "idle");

    let settings = std::fs::read_to_string(folder.join("telephone.json")).unwrap();
    assert!(!settings.contains("test-101"), "no password in the settings file");
    assert!(!wbs_phone::status().to_string().contains("test-101"), "no password in a reply");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(folder.join("telephone-accounts.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    std::fs::remove_dir_all(&folder).ok();
}
