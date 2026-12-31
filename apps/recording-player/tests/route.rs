// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The players through their route, with the route of SPROCKETS that finds the recordings and with real flows. This file
//! has one test, because it counts for the whole program and the players are one for each program.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use wbs_mxl::{media_now, MxlFlow};
use wbs_pass_proof::{watch, Counting, Found};
use wbs_plugin::reply::Reply;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROUTE: &str = "/api/recording-player";

fn read(reply: Option<wbs_plugin::RouteResult>) -> (u16, Value) {
    let Some(Ok(Reply::Json(status, body))) = reply else { panic!("no JSON (JavaScript Object Notation) answer") };
    (status, serde_json::from_slice(&body).unwrap())
}

fn post(body: Value) -> (u16, Value) {
    read(wbs_plugin::route_post(ROUTE, &body.to_string()))
}

#[track_caller]
fn done(body: Value) -> Value {
    let (status, answer) = post(body);
    assert_eq!(status, 200, "{answer}");
    answer
}

/// Each sample of the take is another number.
fn whole(position: u64) -> i32 {
    position as i32 * 4 - (1 << 22)
}

/// Makes a finished take of one track in the bin of SPROCKETS, through its writer. Gives its identifier.
fn record(bin: &std::path::Path, frame_count: u64) -> String {
    let audio: Vec<u8> = (0..frame_count).flat_map(|position| { let [first, second, third, _] = whole(position).to_le_bytes(); [first, second, third] }).collect();
    let identifier = uuid::Uuid::from_u128(1);
    let header = wbs_sprockets::broadcast_wave_header(&["ONE".into()], 0, "2026-12-31", "00:00:00:00", "100", &identifier);
    let mut file = header.bytes.clone();
    let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
    file[header.size_at as usize..][..4].copy_from_slice(&(audio.len() as u32).to_le_bytes());
    file[header.checksum_at as usize..][..64].copy_from_slice(checksum.as_bytes());
    file.extend(&audio);
    std::fs::write(bin.join("source.wav"), file).unwrap();
    let (status, made) = read(wbs_plugin::route_post("/api/sprockets/asset", &json!({"uuid": identifier.to_string(), "make": "export"}).to_string()));
    assert_eq!(status, 200, "{made}");
    made["uuid"].as_str().unwrap().to_string()
}

/// The last `count` samples of the first channel that were written.
fn tail(flow: &MxlFlow, count: usize) -> Vec<f32> {
    let start = (flow.write_head() + flow.buffer_length - count) % flow.buffer_length;
    flow.read_planar(start, count).swap_remove(0)
}

fn sounding(samples: &[f32]) -> &[f32] {
    let first = samples.iter().position(|sample| *sample != 0.0).expect("there is sound");
    &samples[first..=samples.iter().rposition(|sample| *sample != 0.0).unwrap()]
}

#[test]
fn a_recording_is_played_to_its_flow_by_its_identifier() {
    let home: PathBuf = std::env::temp_dir().join(format!("wbs-recording-route-{}", std::process::id()));
    for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "WBS_SHM_BASE", "WBS_AUDIO_PROFILE_DIR"] {
        std::env::set_var(name, home.join(name));
    }
    std::env::set_var("USER", "nobody-of-this-test");
    let bin = home.join("HOME").join("Recordings").join("WBS Sprockets");
    std::fs::create_dir_all(&bin).unwrap();
    wbs_recording_player_app::plug();
    let unknown = uuid::Uuid::from_u128(99).to_string();
    let (status, answer) = post(json!({"action": "load", "player": 1, "uuid": unknown}));
    assert_eq!((status, answer["error"].as_str().unwrap().contains("SPROCKETS, which finds the recordings, does not answer")), (409, true), "{answer}");
    // SPROCKETS is registered, not started: it has its routes and no audio thread.
    wbs_sprockets::plug();
    let take = record(&bin, 90_000);

    let mut worker = wbs_recording_player_app::worker().unwrap();
    assert!(wbs_recording_player_app::worker().is_none(), "there is one");
    wbs_recording_player_app::bank().start_reading().unwrap();
    assert!(wbs_mxl::engine().shared_memory_base_folder().starts_with(home.to_str().unwrap()), "never the rings of a running Tap");
    for flow in worker.flows() {
        flow.birth();
    }

    // What is refused, and how.
    for (body, status, reason) in [
        (json!({"action": "load", "player": 1, "uuid": unknown}), 404, "no file with this identifier"),
        (json!({"action": "load", "player": 9, "uuid": take}), 404, "no player 9"),
        (json!({"action": "load", "player": 1, "uuid": take, "tracks": [2]}), 409, "no track 2"),
        (json!({"action": "load", "player": 1}), 400, "name a recording"),
        (json!({"action": "load", "player": 1, "uuid": take, "speed": 2}), 400, "speed"),
        (json!({"action": "load", "player": 1, "clip": {"schema": "wbs-virtual-clip/9"}}), 400, "newer"),
        (json!({"action": "loop", "players": [1], "first_sample": 3}), 400, "first_sample and last_sample"),
        (json!({"action": "play", "players": [1]}), 409, "player 1 is empty"),
        (json!({"action": "fly"}), 400, "fly"),
    ] {
        let (found, answer) = post(body.clone());
        assert!(found == status && answer["error"].as_str().unwrap().contains(reason), "{body}: {found} {answer}");
    }

    done(json!({"action": "load", "player": 1, "uuid": take, "first_sample": 1_000, "check_audio": true}));
    let clip = json!({"schema": "wbs-virtual-clip/1", "uuid": uuid::Uuid::from_u128(7).to_string(), "sample_rate": 48_000, "pieces": [
        {"source": {"kind": "asset", "uuid": take, "sample_rate": 48_000}, "first_sample": 1_000, "last_sample": 80_999, "tracks": [1]}]});
    done(json!({"action": "load", "player": 2, "clip": clip}));
    done(json!({"action": "compare", "players": [1, 2]}));
    let answer = done(json!({"action": "match", "on": true}));
    assert_eq!((&answer["players"][0]["match"]["state"], &answer["players"][0]["match"]["reason"]), (&json!("not measured"), &json!("the recording was not measured yet")));
    assert_eq!((&answer["players"][0]["flow"], &answer["compare_flow"]), (&json!("wbs-recording-1"), &json!("wbs-recording-compare")));
    done(json!({"action": "play", "players": [1, 2]}));

    // One second in real time, each pass watched.
    let (started, mut chosen) = (Instant::now(), false);
    while started.elapsed() < Duration::from_millis(1_000) {
        if !chosen && started.elapsed() > Duration::from_millis(500) {
            chosen = true;
            done(json!({"action": "choose", "player": 2}));
        }
        let found = watch(|| {
            worker.pass_at(media_now(48_000));
        });
        assert_eq!(found, Found::NOTHING, "a pass with real flows");
        std::thread::sleep(Duration::from_millis(5));
    }
    let answer = read(wbs_plugin::route_get(ROUTE, "")).1;
    assert_eq!((&answer["players"][0]["state"], &answer["players"][0]["late_samples"], &answer["stalls"]), (&json!("playing"), &json!(0), &json!(0)), "{answer}");
    assert_eq!((&answer["compare"]["aligned"], &answer["compare"]["distance"], &answer["compare"]["chosen"]), (&json!(true), &json!(-1_000), &json!(2)));

    let flows = worker.flows();
    let heard: Vec<Vec<f32>> = [0, 1, 4].iter().map(|place| tail(&flows[*place], 60_000)).collect();
    let first = sounding(&heard[0]);
    assert!(first.len() > 20_000, "{}", first.len());
    for (position, sample) in (1_000..).zip(first) {
        assert_eq!(*sample, (f64::from(whole(position)) / 8_388_608.0) as f32, "position {position}");
    }
    assert_eq!(heard[0], heard[1], "the clip and the recording, at one sample of the clock");
    assert!(heard[0].iter().zip(&heard[2]).all(|(alone, compared)| (alone - compared).abs() < 1e-6), "the switch has no gap");
    // The first sample was at a place of the media clock that both flows share.
    assert_eq!(flows[0].write_head(), flows[1].write_head());
    done(json!({"action": "stop", "players": [1, 2]}));
    let answer = done(json!({"action": "unload", "players": [1, 2]}));
    assert_eq!(answer["players"][0]["state"], "empty");
    wbs_recording_player_app::bank().close();
}
