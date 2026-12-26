// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The running receiver: POST a multicast address from an SDP (Session Description Protocol) text, FFmpeg sends to
//! it, the audio is in MXL (Media eXchange Layer) flows with its meters in GET, and the flows go when it is turned
//! off. The flows are written to a folder of the test, never to the computer's shared memory.
//!
//! Needs FFmpeg and multicast on the loopback: `cargo test -p wbs-transport-stream-receiver --test flows -- --ignored`.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use wbs_transport_stream_receiver::{post, status, worker};

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(8), "no {what}: {}", status());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs FFmpeg"]
fn a_multicast_stream_becomes_flows_with_meters() {
    let folder = std::env::temp_dir().join(format!("wbs-transport-stream-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Listen);
    std::env::set_var("WBS_SHM_BASE", &folder);
    // as a split Tap: an unborn flow is listed, so another process can want it
    std::env::set_var("WBS_RINGS_LISTED", "1");
    worker::start();
    let description = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=test\r\nc=IN IP4 239.77.68.1/1\r\nt=0 0\r\nm=video 41300 RTP/AVP 33\r\na=rtpmap:33 MP2T/90000\r\n";
    post(&json!({"sdp": description, "interface": "127.0.0.1", "enabled": true, "buffer_milliseconds": 100, "offset_milliseconds": 300})).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(status()["error"], "", "the group is joined");
    let mut sender = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "sine=frequency=997:sample_rate=48000:duration=7,aformat=channel_layouts=stereo"])
        .args(["-c:a", "mp2", "-f", "rtp_mpegts", "rtp://239.77.68.1:41300?localaddr=127.0.0.1&ttl=1"])
        .stdout(Stdio::null())
        .spawn()
        .expect("FFmpeg");
    // the sine of FFmpeg is at -18 decibels full scale in mono, -21 on each channel of the stereo made from it
    wait_for("meters", || status()["streams"][0]["short_term"].as_f64().is_some_and(|value| (value + 21.0).abs() < 1.0));
    let reply = status();
    assert!(reply["locked"] == true && reply["counters"]["continuity_errors"] == 0 && reply["counters"]["clock_errors"] == 0, "{reply}");
    assert!((reply["streams"][0]["true_peak_decibels"].as_f64().unwrap() + 21.0).abs() < 1.0, "{reply}");
    let identifier = reply["streams"][0]["flow"].as_str().unwrap().to_string();
    // before anybody wants it, the flow is listed, so that a picker in another process shows it
    assert!(folder.join(wbs_mxl::ENGINE_DOMAIN_ID).join(&identifier).join("flow_def.json").exists());
    // a reader wants the flow: it gets its ring, and the audio is in it
    assert!(wbs_mxl::birth_local(&identifier));
    let ring = folder.join(wbs_mxl::ENGINE_DOMAIN_ID).join(&identifier).join("ring.data");
    wait_for("audio in the ring", || std::fs::read(&ring).is_ok_and(|bytes| bytes.iter().any(|byte| *byte != 0)));
    let flow = wbs_mxl::registered_flows().into_iter().find(|flow| flow.flow_id == identifier).expect("registered");
    assert_eq!(flow.label, format!("TRANSPORT STREAM PID {}", reply["streams"][0]["packet_identifier"]));
    let _ = sender.kill();
    let _ = sender.wait();
    wait_for("off line", || status()["online"] == false);
    post(&json!({"enabled": false})).unwrap();
    wait_for("closed flows", || wbs_mxl::registered_flows().is_empty());
    let _ = std::fs::remove_dir_all(&folder);
}
