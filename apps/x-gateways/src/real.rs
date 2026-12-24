// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GATEWAYS against running mxl-srt-gateway, mxl-st2110-gateway, mxl-decklink and
//! mxl-talktome-bridge containers, not mocks.
//! Skipped unless asked for:
//!
//! - SRT (Secure Reliable Transport): WBS_REAL_SRT_URL, and WBS_REAL_SOURCE_DOMAIN + WBS_REAL_SOURCE_FLOW (an MXL
//!   (Media eXchange Layer) video flow the gateway can read). Channel 2 calls channel 1 inside the one gateway.
//! - ST 2110: WBS_REAL_ST2110_URL + WBS_REAL_ST2110_NODE_URL, a gateway (mock NIC (Network Interface Card) will do)
//!   with one ingest group and one egress group, and the same source flow.
//! - SDI (Serial Digital Interface): WBS_REAL_SDI_URL, an mxl-decklink with two sub-devices and no channel set up
//!   (its own mock card, MXL_DECKLINK_BACKEND=mock, will do).
//! - Intercom: WBS_REAL_INTERCOM_URL, a bridge (TSL (Television Systems Limited tally protocol) input on) joined to a
//!   real TalkToMe server with two user ports in one conference, both with the external talk trigger;
//!   WBS_REAL_INTERCOM_TSL (address and UDP (User Datagram Protocol) port of that input), WBS_REAL_TALKTOME_URL and
//!   WBS_REAL_TALKTOME_KEY (the server's companion API (Application Programming Interface) key).
//!
//!   cargo test -p wbs-x-gateways real -- --ignored
//!
//! Why: the mocks say what the module was written to expect; only the programs say what they take and answer.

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

/// Sends one TSL 5.0 packet that puts display `index` on programme (`red`) or takes it off.
fn send_tally(index: u16, red: bool) {
    let mut body = vec![0, 0, 0, 0];
    for word in [index, u16::from(red), 3] {
        body.extend_from_slice(&word.to_le_bytes());
    }
    body.extend_from_slice(b"cam");
    let mut packet = (body.len() as u16).to_le_bytes().to_vec();
    packet.extend(body);
    std::net::UdpSocket::bind("0.0.0.0:0").unwrap().send_to(&packet, environment_value("WBS_REAL_INTERCOM_TSL")).unwrap();
}

#[test]
#[ignore = "needs a running mxl-talktome-bridge and TalkToMe: WBS_REAL_INTERCOM_URL, WBS_REAL_INTERCOM_TSL, WBS_REAL_TALKTOME_*"]
fn real_intercom_bridge_takes_every_control() {
    let gateways = Gateways::new(Configuration { intercom: environment_value("WBS_REAL_INTERCOM_URL"), ..Configuration::default() }, None);
    let read = || {
        std::thread::sleep(Duration::from_secs(2));
        gateways.refresh();
        gateways.status().intercom
    };
    let first = read();
    assert!(gateways.status().links.intercom.online, "{:?}", gateways.status().links.intercom);
    assert_eq!(first.talkers.len(), 2, "two user ports: {:?}", first.talkers);
    let (mine, other) = (first.talkers[0].clone(), first.talkers[1].clone());
    let talk = |talker: &str, on: bool| {
        post(&gateways, json!({"intercom": {"talker": talker}}));
        post(&gateways, json!({"intercom": {"talk": on}}));
    };
    // TALK and its lamp.
    talk(&mine.id, true);
    assert!(read().talk, "TALK lamp on");
    talk(&mine.id, false);
    assert!(!read().talk, "TALK lamp off");
    // LISTEN: lit while the other port talks to this one.
    talk(&other.id, true);
    post(&gateways, json!({"intercom": {"talker": mine.id}}));
    assert!(read().listen, "LISTEN lamp on");
    talk(&other.id, false);
    post(&gateways, json!({"intercom": {"talker": mine.id}}));
    assert!(!read().listen, "LISTEN lamp off");
    // TALLY OUT: the bridge takes the port's label as the TalkToMe login name, and TalkToMe shows it on programme.
    let programme_user = || {
        std::thread::sleep(Duration::from_secs(2));
        let key = environment_value("WBS_REAL_TALKTOME_KEY");
        let reply = crate::http::call_with(&crate::http::agent(), "GET", &environment_value("WBS_REAL_TALKTOME_URL"), "/api/v1/companion/state", None, &[("x-api-key", key.as_str())]).unwrap();
        reply["cutCameraUser"].as_str().unwrap_or_default().to_string()
    };
    post(&gateways, json!({"intercom": {"tally": true}}));
    assert!(read().tally, "TALLY OUT lamp on");
    send_tally(0, true);
    assert_eq!(programme_user(), mine.label, "TalkToMe shows the talker on programme");
    assert!(read().tally_programme, "programme lamp");
    send_tally(0, false);
    assert_eq!(programme_user(), "", "off programme");
    assert!(!read().tally_programme);
    post(&gateways, json!({"intercom": {"tally": false}}));
    assert!(!read().tally, "TALLY OUT lamp off");
}

#[test]
#[ignore = "needs a running mxl-decklink with no channel set up: WBS_REAL_SDI_URL"]
fn real_sdi_function_takes_every_control() {
    let gateways = Gateways::new(Configuration { sdi: environment_value("WBS_REAL_SDI_URL"), ..Configuration::default() }, None);
    gateways.refresh();
    assert!(gateways.status().links.sdi.online, "{:?}", gateways.status().links.sdi);
    let read = |number: usize| {
        std::thread::sleep(Duration::from_secs(4));
        gateways.refresh();
        gateways.status().sdi[number - 1].clone()
    };
    // IN/OUT sets a fresh channel up, either way.
    post(&gateways, json!({"sdi": {"n": 1, "direction": "input"}}));
    let input = read(1);
    println!("{input:#?}");
    assert_eq!((input.direction.as_str(), input.format.as_str(), input.enable, input.signal), ("input", "auto", true, true), "{input:?}");
    assert!(!input.flow_id.is_empty(), "the input writes a flow");
    post(&gateways, json!({"sdi": {"n": 2, "direction": "output"}}));
    let output = read(2);
    println!("{output:#?}");
    assert_eq!(output.direction, "output", "{output:?}");
    // FORMAT and ENABLE.
    post(&gateways, json!({"sdi": {"n": 1, "format": "HD720p50"}}));
    let fixed = read(1);
    assert_eq!((fixed.format.as_str(), fixed.signal), ("HD720p50", true), "{fixed:?}");
    for on in [false, true] {
        post(&gateways, json!({"sdi": {"n": 1, "enable": on}}));
        assert_eq!(read(1).enable, on, "ENABLE {on}");
    }
    // SOURCE: the OUT plays the flow of the IN.
    post(&gateways, json!({"sdi": {"n": 2, "format": "HD720p50"}}));
    let flow = input.flow_id.clone();
    let scan = || json!({"own": {"id": "own", "flows": [{"flow_id": flow, "domain_id": "own", "label": "WBS SDI 1", "media_type": "video/v210"}]}});
    let fields = json!({"sdi": {"n": 2, "source": format!("mxl:{flow}")}});
    gateways.post(fields.as_object().unwrap(), &Environment { scan: &scan, sdp: &description }).unwrap();
    let playing = read(2);
    println!("{playing:#?}");
    assert_eq!((playing.flow_id.as_str(), playing.source_label.as_str()), (flow.as_str(), "WBS SDI 1"), "{playing:?}");
    // One channel turned round and back again.
    for direction in ["output", "input"] {
        post(&gateways, json!({"sdi": {"n": 1, "direction": direction}}));
        assert_eq!(read(1).direction, direction, "turned to {direction}");
    }
}
