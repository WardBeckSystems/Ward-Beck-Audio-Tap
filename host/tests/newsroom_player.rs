// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A recording and a virtual clip in a rundown, played: a stand-in for a newsroom system, MOS (Media Object Server protocol),
//! the catalogue, SPROCKETS, which finds the recording, and the real players with real flows, all together
//! (WBSps.ca-Site-building-tools#167, #155). It starts no Tap.
//!
//! Why here: a plugin does not depend on another one, and the host has them all. One test, because the players are one for
//! each program.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, Instant};
use wbs_mxl::{media_now, MxlFlow};
use wbs_plugin::reply::Reply;

#[path = "../../modules/SUB MODULE - MOS.WBSps.ca/rust/tests/stand_in/mod.rs"]
#[allow(dead_code)]
mod stand_in;

const SAMPLE_RATE: u32 = 48_000;
/// How long the players run for one item, and then until the ring is silent again.
const PLAY: Duration = Duration::from_millis(1_100);
const SILENCE: Duration = Duration::from_millis(1_500);
/// The samples of each of the two items.
const LENGTH: usize = 24_000;

fn read(reply: Option<wbs_plugin::RouteResult>) -> (u16, Value) {
    let Some(Ok(Reply::Json(status, body))) = reply else { panic!("no JSON (JavaScript Object Notation) answer") };
    (status, serde_json::from_slice(&body).unwrap())
}

#[track_caller]
fn done(route: &str, body: Value) -> Value {
    let (status, answer) = read(wbs_plugin::route_post(route, &body.to_string()));
    assert_eq!(status, 200, "{answer}");
    answer
}

/// Each sample of the take is another number.
fn whole(position: u64) -> i32 {
    position as i32 * 4 - (1 << 22)
}

/// Makes a finished take of one track in the bin of SPROCKETS, through its writer. Gives its identifier.
fn record(bin: &Path, frame_count: u64) -> String {
    let audio: Vec<u8> = (0..frame_count).flat_map(|position| { let [first, second, third, _] = whole(position).to_le_bytes(); [first, second, third] }).collect();
    let identifier = uuid::Uuid::from_u128(1);
    let header = wbs_sprockets::broadcast_wave_header(&["ONE".into()], 0, "2026-12-31", "00:00:00:00", "100", &identifier);
    let mut file = header.bytes.clone();
    let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
    file[header.size_at as usize..][..4].copy_from_slice(&(audio.len() as u32).to_le_bytes());
    file[header.checksum_at as usize..][..64].copy_from_slice(checksum.as_bytes());
    file.extend(&audio);
    std::fs::write(bin.join("source.wav"), file).unwrap();
    done("/api/sprockets/asset", json!({"uuid": identifier.to_string(), "make": "export"}))["uuid"].as_str().unwrap().to_string()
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

/// Runs the players in real time.
///
/// `clock` is the sample until which they ran. It goes on in steps of 100 milliseconds at most, as in recording_player.rs: a
/// busy computer that holds this test up is then no stall of the audio thread, for which the players leave a gap.
fn run(worker: &mut wbs_recording_player_app::FlowWorker, clock: &mut u64, duration: Duration) {
    let step = u64::from(SAMPLE_RATE) / 10;
    let started = Instant::now();
    while started.elapsed() < duration || *clock + step < media_now(SAMPLE_RATE) {
        *clock = media_now(SAMPLE_RATE).min(*clock + step);
        worker.pass_at(*clock);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_line_of_a_rundown_plays_its_recording_to_the_sample() {
    // Nothing may look at the recordings, the settings or the rings of the user.
    let home = std::env::temp_dir().join(format!("wbs-newsroom-player-{}", std::process::id()));
    for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "WBS_SHM_BASE", "WBS_AUDIO_PROFILE_DIR"] {
        std::env::set_var(name, home.join(name));
    }
    std::env::set_var("USER", "nobody-of-this-test");
    let bin = home.join("HOME").join("Recordings").join("WBS Sprockets");
    std::fs::create_dir_all(&bin).unwrap();
    wbs_recording_player_app::plug();
    wbs_sprockets::plug();
    wbs_catalogue::plug();
    let take = record(&bin, 96_000);
    let mut worker = wbs_recording_player_app::worker().unwrap();
    wbs_recording_player_app::bank().start_reading().unwrap();
    assert!(wbs_mxl::engine().shared_memory_base_folder().starts_with(home.to_str().unwrap()), "never the rings of a running Tap");
    for flow in worker.flows() {
        flow.birth();
        flow.set_clock_locked(false);
    }

    let newsroom = stand_in::start(&home);
    let found = read(wbs_plugin::route_get("/api/sprockets/asset", &format!("uuid={take}"))).1;
    done("/api/catalogue", json!({"action": "register", "path": found["files"][0]["path"]}));
    done("/api/catalogue", json!({"action": "add", "uuid": take, "data_type": "titles", "value": {"kind": "main", "texts": [{"text": "Joined"}]}}));
    stand_in::done(json!({"action": "publish", "uuid": take}));
    let clip = json!({"schema": "wbs-virtual-clip/1", "uuid": uuid::Uuid::from_u128(7).to_string(), "name": "Clip", "sample_rate": SAMPLE_RATE, "pieces": [
        {"source": {"kind": "asset", "uuid": take, "sample_rate": SAMPLE_RATE}, "first_sample": 2_000, "last_sample": 25_999, "tracks": [1]}]});
    stand_in::done(json!({"action": "publish", "clip": clip}));
    stand_in::until("both objects", || newsroom.heard(&["<mosObj>"]).len() == 2);

    let item = |number: u32, object: &str, part: &str| format!("<item><itemID>{number}</itemID><objID>{object}</objID><mosID>{}</mosID>{part}</item>", stand_in::TAP);
    let part = format!("<itemEdStart>1000</itemEdStart><itemEdDur>{LENGTH}</itemEdDur>");
    newsroom.say(&format!("<roCreate><roID>SIX</roID><story><storyID>A</storyID>{}{}</story></roCreate>", item(1, &take, &part), item(2, clip["uuid"].as_str().unwrap(), "")));
    stand_in::done(json!({"action": "player", "player": 1}));
    let mut clock = media_now(SAMPLE_RATE);
    for (number, first) in [(1, 1_000), (2, 2_000)] {
        newsroom.say(&format!("<roCtrl><roID>SIX</roID><storyID>A</storyID><itemID>{number}</itemID><command>EXECUTE</command></roCtrl>"));
        let state = read(wbs_plugin::route_get("/api/recording-player", "")).1["players"][0]["state"].clone();
        assert!(state == "empty" || state == "ended", "the message of the newsroom starts nothing: {state}");
        stand_in::done(json!({"action": "confirm", "identifier": stand_in::page()["held"][0]["identifier"], "arm": true}));
        run(&mut worker, &mut clock, PLAY);
        let heard = tail(&worker.flows()[0], 70_000);
        let heard = sounding(&heard);
        assert_eq!(heard.len(), LENGTH);
        for (position, sample) in (first..).zip(heard) {
            assert_eq!(*sample, (f64::from(whole(position)) / 8_388_608.0) as f32, "item {number}, position {position}");
        }
        let item = number.to_string();
        stand_in::until("PLAY and STOP told", || newsroom.statuses(&item, "PLAY") == 1 && newsroom.statuses(&item, "STOP") == 1);
        run(&mut worker, &mut clock, SILENCE);
    }
    wbs_recording_player_app::bank().close();
    let _ = std::fs::remove_dir_all(&home);
}
