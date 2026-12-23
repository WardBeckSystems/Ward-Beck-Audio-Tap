// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GATEWAYS against running mxl-srt-gateway and mxl-st2110-gateway containers, not mocks. Skipped unless asked for:
//!
//! - SRT (Secure Reliable Transport): WBS_REAL_SRT_URL, and WBS_REAL_SOURCE_DOMAIN + WBS_REAL_SOURCE_FLOW (an MXL
//!   (Media eXchange Layer) video flow the gateway can read). Channel 2 calls channel 1 inside the one gateway.
//! - ST 2110: WBS_REAL_ST2110_URL + WBS_REAL_ST2110_NODE_URL, a gateway (mock NIC (Network Interface Card) will do)
//!   with one ingest group and one egress group, and the same source flow.
//!
//!   cargo test -p wbs-x-gateways real -- --ignored
//!
//! Why: the mocks say what the module was written to expect; only the programs say what they take and answer. No SDI
//! (Serial Digital Interface) here (mxl-decklink needs a card), no intercom (the bridge needs a TalkToMe server).

use crate::{Configuration, Environment, Gateways};
use serde_json::{json, Value};
use std::time::Duration;

/// Gives the environment value `name`. Why: the addresses and the source of the running functions.
fn environment_value(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

/// Gives the Tap's domain scan with the one source flow.
fn scan() -> Value {
    let (domain, flow) = (environment_value("WBS_REAL_SOURCE_DOMAIN"), environment_value("WBS_REAL_SOURCE_FLOW"));
    json!({domain.clone(): {"id": domain, "flows": [{"flow_id": flow, "domain_id": domain, "label": "SOURCE Video", "media_type": "video/v210"}]}})
}

/// An SDP (Session Description Protocol) of a 1080p50 ST 2110-20 stream on two legs, as DISCOVERY keeps one.
fn description(_tag: &str) -> Option<String> {
    let leg = |name: &str, group: &str, source: &str| {
        format!("m=video 20000 RTP/AVP 96\r\nc=IN IP4 {group}/64\r\na=source-filter: incl IN IP4 {group} {source}\r\na=rtpmap:96 raw/90000\r\na=fmtp:96 sampling=YCbCr-4:2:2; width=1920; height=1080; exactframerate=50; depth=10; TCS=SDR; colorimetry=BT709; PM=2110GPM; SSN=ST2110-20:2017; TP=2110TPN\r\na=mediaclk:direct=0\r\na=ts-refclk:ptp=IEEE1588-2008:00-00-00-00-00-00-00-00:127\r\na=mid:{name}\r\n")
    };
    Some(format!("v=0\r\no=- 1 1 IN IP4 10.1.1.50\r\ns=WBS TEST CAMERA\r\nt=0 0\r\na=group:DUP primary secondary\r\n{}{}", leg("primary", "239.1.1.10", "10.1.1.50"), leg("secondary", "239.2.1.10", "10.2.1.50")))
}

/// Posts one body.
fn post(gateways: &Gateways, body: Value) {
    let fields = body.as_object().cloned().unwrap();
    gateways.post(&fields, &Environment { scan: &scan, sdp: &description }).unwrap_or_else(|error| panic!("{body}: {error}"));
}

#[test]
#[ignore = "needs a running mxl-srt-gateway: WBS_REAL_SRT_URL, WBS_REAL_SOURCE_*"]
fn real_srt_gateway_connects_a_caller_to_a_listener() {
    let gateways = Gateways::new(Configuration { srt: environment_value("WBS_REAL_SRT_URL"), ..Configuration::default() }, None);
    gateways.refresh();
    assert!(gateways.status().links.srt.online, "{:?}", gateways.status().links.srt);
    // Channel 1 listens, channel 2 calls it, both with the passphrase.
    post(&gateways, json!({"srt": {"n": 1, "enable": false}}));
    post(&gateways, json!({"srt": {"n": 2, "enable": false}}));
    post(&gateways, json!({"srt": {"n": 1, "direction": "ingest", "mode": "listener"}}));
    post(&gateways, json!({"srt": {"n": 1, "port": 9010, "latency_ms": 120, "passphrase": "ward-beck-test"}}));
    post(&gateways, json!({"srt": {"n": 2, "direction": "egress", "host": "127.0.0.1"}}));
    post(&gateways, json!({"srt": {"n": 2, "mode": "caller"}}));
    post(&gateways, json!({"srt": {"n": 2, "port": 9010, "latency_ms": 120, "passphrase": "ward-beck-test"}}));
    post(&gateways, json!({"srt": {"n": 2, "source": format!("mxl:{}", environment_value("WBS_REAL_SOURCE_FLOW"))}}));
    let listener = gateways.status().srt[0].clone();
    assert_eq!((listener.mode.as_str(), listener.port, listener.latency_milliseconds, listener.passphrase_set), ("listener", 9010, 120, true), "{listener:?}");
    post(&gateways, json!({"srt": {"n": 1, "enable": true}}));
    post(&gateways, json!({"srt": {"n": 2, "enable": true}}));
    std::thread::sleep(Duration::from_secs(8));
    gateways.refresh();
    let both = gateways.status().srt.clone();
    println!("{both:#?}");
    assert!(both[0].connected && both[1].connected, "CONNECTED lamps");
    assert!(both[0].bitrate_megabits_per_second > 0.1 || both[1].bitrate_megabits_per_second > 0.1, "BITRATE readout");
    assert!(!both[0].flow_id.is_empty(), "the listener writes a flow");
    post(&gateways, json!({"srt": {"n": 1, "enable": false}}));
    post(&gateways, json!({"srt": {"n": 2, "enable": false}}));
}

#[test]
#[ignore = "needs a running mxl-st2110-gateway: WBS_REAL_ST2110_URL, WBS_REAL_ST2110_NODE_URL, WBS_REAL_SOURCE_*"]
fn real_st2110_gateway_takes_every_control() {
    let configuration = Configuration { st2110: environment_value("WBS_REAL_ST2110_URL"), st2110_node: environment_value("WBS_REAL_ST2110_NODE_URL"), ..Configuration::default() };
    let gateways = Gateways::new(configuration, None);
    gateways.refresh();
    let groups = gateways.status().st2110.clone();
    let module = |direction: &str| groups.iter().find(|group| group.direction == direction).unwrap_or_else(|| panic!("an {direction} group: {groups:?}")).clone();
    let (input, output) = (module("ingest"), module("egress"));
    assert!(input.red && output.red);
    let read = |number: usize| {
        std::thread::sleep(Duration::from_secs(3));
        gateways.refresh();
        gateways.status().st2110[number - 1].clone()
    };
    for on in [false, true] {
        post(&gateways, json!({"st2110": {"n": input.number, "enable": on}}));
        let now = read(input.number);
        assert_eq!((now.enable, now.unique_id.as_str()), (on, input.unique_id.as_str()), "ENABLE stays on its module");
    }
    for red in [false, true] {
        post(&gateways, json!({"st2110": {"n": input.number, "red": red}}));
        let now = read(input.number);
        assert_eq!((now.red, now.unique_id.as_str()), (red, input.unique_id.as_str()), "2022-7 RED");
    }
    // RED off and on keeps the second leg's addresses.
    let legs = crate::http::get(&crate::http::agent(), &gateways.configuration().st2110, "/api/config").unwrap();
    assert!(legs.to_string().contains("239.2.1.1"), "the second leg came back");
    // IN takes an SDP of DISCOVERY; OUT takes an MXL video flow.
    post(&gateways, json!({"st2110": {"n": input.number, "source": "rxs:camera"}}));
    assert_eq!(gateways.status().st2110[input.number - 1].source_label, "WBS TEST CAMERA");
    post(&gateways, json!({"st2110": {"n": output.number, "source": format!("mxl:{}", environment_value("WBS_REAL_SOURCE_FLOW"))}}));
    let state = gateways.status();
    println!("{:#?}", state.st2110);
    assert_eq!(state.st2110[output.number - 1].source_label, "SOURCE Video");
}
