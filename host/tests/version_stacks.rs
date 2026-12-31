// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The version stacks from end to end (WardBeckSystems/WBSps.ca-Site-building-tools#158): files that the SPROCKETS writer made, the
//! catalogue that aligns them, and the players of recordings that switch between them. It starts no Tap.
//!
//! Every sample of a file is a number that says its own place, so one sample of shift, gap or doubling is another number. The
//! second file of a pair is the first one upside down: together they are silence, and the sign says which one is heard.
//!
//! The long test has a clock of its own, so that many minutes pass in seconds. The other one has the real flows.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;
use wbs_mxl::{media_now, MxlFlow};
use wbs_plugin::reply::Reply;
use wbs_recording_player::{AudioSide, Bank, Output, Request, Settings, What};
use wbs_virtual_clips::Clip;

const STACKS: &str = "/api/catalogue/stacks";
const PLAYERS: &str = "/api/recording-player";
/// The value of one step of 24 bits.
const STEP: f64 = 1.0 / 8_388_608.0;
const SECOND: u64 = 48_000;

fn read(reply: Option<wbs_plugin::RouteResult>) -> Value {
    let Some(Ok(Reply::Json(status, body))) = reply else { panic!("no JSON (JavaScript Object Notation) answer") };
    let answer = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, 200, "{answer}");
    answer
}

fn post(path: &str, body: Value) -> Value {
    read(wbs_plugin::route_post(path, &body.to_string()))
}

/// The bin of SPROCKETS in a home that is a new folder, with the plugins that the tests need. Every test asks for it first:
/// nothing may look at the recordings, the settings or the rings of the user. SPROCKETS is registered, not started.
fn bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let home = std::env::temp_dir().join(format!("wbs-version-stacks-{}", std::process::id()));
        for name in ["HOME", "USERPROFILE", "XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "WBS_SHM_BASE", "WBS_AUDIO_PROFILE_DIR"] {
            std::env::set_var(name, home.join(name));
        }
        std::env::set_var("USER", "nobody-of-this-test");
        let bin = home.join("HOME").join("Recordings").join("WBS Sprockets");
        std::fs::create_dir_all(&bin).unwrap();
        wbs_sprockets::plug();
        wbs_catalogue::plug();
        wbs_recording_player_app::plug();
        bin
    })
}

/// Lets the SPROCKETS writer make a recording of one track with these samples of 24 bits, from sample `first` on, and puts it into
/// the catalogue. All of them start at one hour, so `first` moves the timecode too. Gives its UUID (Universally Unique Identifier).
fn record(samples: impl Iterator<Item = i32>, first: u64) -> String {
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    let identifier = Uuid::from_u128(0x2222_0000_0000_7000_8000_0000_0000_0000 + u128::from(NUMBER.fetch_add(1, Ordering::Relaxed)));
    let audio: Vec<u8> = samples.flat_map(|sample| { let [first, second, third, _] = sample.to_le_bytes(); [first, second, third] }).collect();
    let header = wbs_sprockets::broadcast_wave_header(&["ONE".into()], 48_000 * 3600, "2026-12-31", "01:00:00:00", "100", &identifier);
    let mut file = header.bytes;
    file[header.size_at as usize..][..4].copy_from_slice(&(audio.len() as u32).to_le_bytes());
    let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
    file[header.checksum_at as usize..][..64].copy_from_slice(checksum.as_bytes());
    file.extend(audio);
    let source = bin().join(format!("source {identifier}.wav"));
    std::fs::write(&source, file).unwrap();
    let made = post("/api/sprockets/asset", json!({"uuid": identifier.to_string(), "make": "export", "first_sample": first}));
    std::fs::remove_file(source).unwrap();
    post("/api/catalogue", json!({"action": "register", "path": made["path"]}));
    made["uuid"].as_str().unwrap().to_string()
}

/// Removes the files of these recordings: they are large.
fn remove(recordings: &[&str]) {
    for path in recordings.iter().flat_map(|uuid| wbs_sprockets::find(uuid.parse().unwrap(), &[bin().to_path_buf()])) {
        std::fs::remove_file(path).unwrap();
    }
}

/// Makes a stack of these recordings, the first one the current one. Gives its UUID.
fn stack(members: &[(&str, &str)]) -> String {
    let listed: Vec<Value> = members.iter().map(|(uuid, role)| json!({"uuid": uuid, "role": role})).collect();
    let made = post(STACKS, json!({"action": "save", "stack": {"members": listed, "current": members[0].0}}));
    made["uuid"].as_str().unwrap().to_string()
}

fn compared(stack: &str, first: &str, second: &str) -> Value {
    read(wbs_plugin::route_get(STACKS, &format!("compare={stack}&first={first}&second={second}")))
}

// ── with a clock that the test moves ─────────────────────────────────────────────────────────────────────────────────

/// One clock for each test: two that move one clock would hold up the players of each other.
static CLOCKS: [AtomicU64; 2] = [const { AtomicU64::new(1_000_000) }; 2];

fn clock<const NUMBER: usize>() -> u64 {
    CLOCKS[NUMBER].load(Ordering::Acquire)
}

/// The frames of one pass.
const BLOCK: u64 = 480;
/// The longest time in which a seek or a switch is done: the fade, the reading ahead and the lead of a start.
const SETTLE: u64 = SECOND / 2;

/// The last block of each player, and of the comparison after them.
struct Blocks(Vec<Vec<f64>>);

impl Output for Blocks {
    fn write(&mut self, place: usize, _at: u64, channels: &[Vec<f64>]) {
        self.0[place].extend(&channels[0]);
    }
}

struct Rig {
    clock: &'static AtomicU64,
    bank: Arc<Bank>,
    audio: AudioSide,
    blocks: Blocks,
    players: Vec<usize>,
    /// The sample that is due. None: the first one after a silence says it.
    due: Option<u64>,
    looped: Option<(u64, u64)>,
    /// The samples that were heard and checked.
    checked: u64,
}

impl Rig {
    /// Gives players with these clips loaded, at their first sample.
    fn new<const CLOCK: usize>(clips: &[&Value]) -> Rig {
        let locate = |identifier| Ok(wbs_sprockets::find(identifier, &[bin().to_path_buf()]));
        let settings = Settings { player_count: 3, channel_count: 2, clock: clock::<CLOCK>, locate: Box::new(locate), profiles: bin().join("no profiles") };
        let (bank, audio) = Bank::new(settings);
        bank.start_reading().unwrap();
        for (player, clip) in (1..).zip(clips) {
            let clip = Box::new(Clip::read(&clip.to_string()).unwrap());
            bank.load(player, &Request { what: What::Clip { clip, nested: Vec::new() }, first_sample: None, last_sample: None, tracks: None, check_audio: true }).unwrap();
        }
        Rig { clock: &CLOCKS[CLOCK], bank, audio, blocks: Blocks(vec![Vec::new(); 4]), players: (1..=clips.len()).collect(), due: Some(0), looped: None, checked: 0 }
    }

    /// Waits until the reading threads are ahead: the clock of this test is faster than any disk has to be.
    fn wait_for_the_disk(&self) {
        let started = Instant::now();
        while self.bank.status().players.iter().any(|player| player.state == "cueing" || (player.state == "playing" && player.samples_ahead < 4 * BLOCK)) {
            assert!(started.elapsed() < Duration::from_secs(60), "{:?}", self.bank.status());
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Plays `count` samples and gives each frame to `check`: the place that is due, and what each player and the comparison give.
    /// It checks itself that the first sample after a silence is the one that is due, and that no silence comes after it.
    fn run(&mut self, count: u64, check: &mut impl FnMut(u64, u64, [f64; 4])) {
        let mut sounds = false;
        for pass in 0..count / BLOCK {
            self.wait_for_the_disk();
            self.blocks.0.iter_mut().for_each(Vec::clear);
            let now = self.clock.fetch_add(BLOCK, Ordering::AcqRel) + BLOCK;
            self.audio.pass(now, &mut self.blocks);
            assert!(self.blocks.0.iter().all(|block| block.len() == self.blocks.0[0].len()), "every output has the same frames");
            for frame in 0..self.blocks.0[0].len() {
                let levels = [0, 1, 2, 3].map(|place| self.blocks.0[place][frame]);
                sounds |= levels[0] != 0.0;
                if !sounds {
                    assert!(levels.iter().all(|level| *level == 0.0), "all start at one sample");
                    assert!(pass * BLOCK < SETTLE, "it starts in time");
                    continue;
                }
                let due = self.due.unwrap();
                check(pass * BLOCK + frame as u64, due, levels);
                self.checked += 1;
                self.due = Some(match self.looped {
                    Some((first, last)) if due == last => first,
                    _ => due + 1,
                });
            }
        }
        assert!(sounds);
    }

    /// Moves every player to one number, and lets the old place fade.
    fn seek(&mut self, sample: u64) {
        self.bank.seek(&self.players.iter().map(|player| (*player, sample)).collect::<Vec<_>>()).unwrap();
        // The fade of 5 milliseconds is in one pass, and the new start is later than that.
        self.blocks.0.iter_mut().for_each(Vec::clear);
        self.audio.pass(self.clock.fetch_add(BLOCK, Ordering::AcqRel) + BLOCK, &mut self.blocks);
        self.due = Some(sample);
    }

    /// Loops every player between two numbers. It must play before the end of the loop.
    fn set_loop(&mut self, looped: Option<(u64, u64)>) {
        self.bank.set_loop(&self.players.iter().map(|player| (*player, looped)).collect::<Vec<_>>()).unwrap();
        self.looped = looped;
    }

    /// Ends the rig. Gives the minutes that were heard.
    fn finish(self) -> f64 {
        let status = self.bank.status();
        assert_eq!((status.stalls, status.players.iter().map(|player| player.late_samples).sum::<u64>()), (0, 0));
        self.bank.close();
        self.checked as f64 / (SECOND * 60) as f64
    }
}

/// The "done when" of the issue.
#[test]
fn both_versions_stay_aligned_to_the_sample_over_long_play_seeks_and_loops() {
    let length = 100 * SECOND;
    // Never 0, so that silence is never a sample of the recording.
    let value = |position: u64| position as i32 + 1;
    let take = record((0..length).map(value), 0);
    let start = 31_234;
    // Another file, that starts later and ends later.
    let mix = record((0..length + 5_000).map(|position| -value(position)), start);
    let stack = stack(&[(&take, "take"), (&mix, "mix")]);
    let answer = compared(&stack, &take, &mix);
    assert_eq!((&answer["offset"], &answer["samples"], &answer["second"]["left_out_after"]), (&json!(start), &json!(length - start), &json!(5_000)));
    let mut rig = Rig::new::<0>(&[&answer["clips"][0], &answer["clips"][1]]);
    rig.bank.compare(Some([1, 2])).unwrap();
    rig.bank.play(&[1, 2]).unwrap();

    let mut chosen = 1;
    let mut switches = 0;
    let mut play = |rig: &mut Rig, count: u64| {
        let mut left = count;
        while left > 0 {
            // Lengths that share nothing with the blocks of the reading.
            let part = left.min(17_760 + switches % 7 * 480);
            let is_new = std::mem::replace(&mut chosen, 1 + (switches % 2) as usize) != chosen;
            rig.bank.choose(chosen).unwrap();
            switches += 1;
            rig.run(part, &mut |since, due, [first, second, _, heard]| {
                let expected = f64::from(value(start + due)) * STEP;
                assert_eq!((first, second), (expected, -expected), "sample {due}");
                // In the fade of the switch both are heard, and they are each other's opposite.
                let settled = !is_new || since > SECOND / 10;
                let wanted = if chosen == 1 { first } else { second };
                assert!(if settled { heard == wanted } else { heard.abs() <= expected }, "sample {due}: {heard}, not {wanted}");
            });
            left -= part;
        }
    };
    play(&mut rig, 90 * SECOND);
    // Seeks to places that are on no boundary, forwards and backwards.
    for number in 0..40u64 {
        rig.seek(number * 7_919_317 % (80 * SECOND));
        play(&mut rig, 3 * SECOND);
    }
    // Loops, set while it plays: a long one, one of an odd length, and one that is shorter than a block of the reading.
    for (first, last, seconds) in [(10 * SECOND, 47 * SECOND + 12_344, 300), (20_001, 90_006, 120), (70_000, 70_990, 20)] {
        rig.set_loop(None);
        rig.seek(first - 5_000);
        rig.set_loop(Some((first, last)));
        play(&mut rig, seconds * SECOND);
    }
    let minutes = rig.finish();
    remove(&[&take, &mix]);
    assert!(minutes > 10.0 && switches > 1_000, "{minutes} minutes, {switches} switches");
}

#[test]
fn the_stems_sum_to_the_mix_sample_for_sample() {
    let length = 30 * SECOND;
    // Two sounds that have nothing in common, each of them under half of the full scale.
    let noise = |position: u64, factor: u64| ((position + 1).wrapping_mul(factor) >> 20 & 0x3f_ffff) as i32 - (1 << 21) + 1;
    let (voices, band) = (move |position| noise(position, 0x9e37_79b9_7f4a_7c15), move |position| noise(position, 0xc2b2_ae3d_27d4_eb4f));
    let mix = record((0..length).map(|position| voices(position) + band(position)), 0);
    let first_stem = record((0..length).map(voices), 0);
    let second_stem = record((0..length).map(band), 0);
    let stack = stack(&[(&mix, "mix"), (&first_stem, "stem"), (&second_stem, "stem")]);
    let (first, second) = (compared(&stack, &mix, &first_stem), compared(&stack, &mix, &second_stem));
    assert_eq!((&first["samples"], &first["clips"][0]), (&json!(length), &second["clips"][0]));
    let mut rig = Rig::new::<1>(&[&first["clips"][0], &first["clips"][1], &second["clips"][1]]);
    // The first sample must sound: the start is found by it.
    assert!((0..length).step_by(7_919).all(|position| voices(position) + band(position) != 0));
    let mut check = |_, due: u64, [mix, first, second, _]: [f64; 4]| {
        assert_eq!((first, second), (f64::from(voices(due)) * STEP, f64::from(band(due)) * STEP), "sample {due}");
        assert_eq!(first + second, mix, "sample {due}");
    };
    rig.bank.play(&[1, 2, 3]).unwrap();
    rig.run(25 * SECOND, &mut check);
    for number in 1..10u64 {
        rig.seek(number * 7_919);
        rig.run(2 * SECOND, &mut check);
    }
    rig.set_loop(Some((90_000, 190_000)));
    rig.seek(85_000);
    rig.run(30 * SECOND, &mut check);
    assert!(rig.finish() > 1.0);
    remove(&[&mix, &first_stem, &second_stem]);
}

// ── with the route and the real flows ────────────────────────────────────────────────────────────────────────────────

/// Runs the players in real time, in steps of 100 milliseconds at most: a busy computer is then no stall of the audio.
fn play_for(worker: &mut wbs_recording_player_app::FlowWorker, clock: &mut u64, milliseconds: u64) {
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(milliseconds) || *clock + 4_800 < media_now(48_000) {
        *clock = media_now(48_000).min(*clock + 4_800);
        worker.pass_at(*clock);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The last `count` samples of the first channel that were written, as steps of 24 bits.
fn tail(flow: &MxlFlow, count: usize) -> Vec<i64> {
    let start = (flow.write_head() + flow.buffer_length - count) % flow.buffer_length;
    flow.read_planar(start, count).swap_remove(0).into_iter().map(|sample| (f64::from(sample) / STEP).round() as i64).collect()
}

/// Measures a recording and keeps its loudness where the players look.
fn measure(uuid: &str) {
    let files = read(wbs_plugin::route_get("/api/sprockets/asset", &format!("uuid={uuid}")));
    let profile = wbs_audio_profile::profile_file(Path::new(files["files"][0]["path"].as_str().unwrap()), &Default::default()).unwrap();
    let folder = PathBuf::from(std::env::var_os("WBS_AUDIO_PROFILE_DIR").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    wbs_audio_profile::store_profile(&folder, &profile).unwrap();
}

#[test]
fn a_comparison_goes_through_the_routes_to_the_flows() {
    bin();
    let mut worker = wbs_recording_player_app::worker().unwrap();
    wbs_recording_player_app::bank().start_reading().unwrap();
    assert!(wbs_mxl::engine().shared_memory_base_folder().starts_with(std::env::temp_dir().to_str().unwrap()), "never the rings of a running Tap");
    for flow in worker.flows() {
        flow.birth();
        flow.set_clock_locked(false);
    }
    let compare = |stack: &str, first: &str, second: &str, matched: bool| post(STACKS, json!({"action": "compare", "stack": stack, "first": first, "second": second, "match": matched}));

    let value = |position: u64| position as i32 + 1;
    let take = record((0..300_000).map(value), 0);
    let mix = record((0..300_000).map(|position| -value(position)), 20_000);
    let pair = stack(&[(&take, "take"), (&mix, "mix")]);
    let answer = compare(&pair, &take, &mix, true);
    assert_eq!((&answer["offset"], &answer["level"]["difference"], &answer["level"]["match"]["on"]), (&json!(20_000), &json!(null), &json!(false)), "not measured: {answer}");
    assert_eq!((&answer["player_state"]["players"][0]["uuid"], &answer["player_state"]["players"][1]["uuid"]), (&json!(take), &json!(mix)));
    assert_eq!(answer["player_state"]["players"][0]["samples_of_day"], answer["player_state"]["players"][1]["samples_of_day"]);
    let mut clock = media_now(48_000);
    post(PLAYERS, json!({"action": "play", "players": [1, 2]}));
    play_for(&mut worker, &mut clock, 600);
    post(PLAYERS, json!({"action": "choose", "player": 2}));
    play_for(&mut worker, &mut clock, 600);
    // One number moves both, and one pair of numbers loops both.
    post(PLAYERS, json!({"action": "loop", "players": [1, 2], "first_sample": 100_000, "last_sample": 104_999}));
    let state = post(PLAYERS, json!({"action": "seek", "places": [{"player": 1, "sample": 99_000}, {"player": 2, "sample": 99_000}]}));
    assert_eq!(state["compare"]["chosen"], 2);
    play_for(&mut worker, &mut clock, 1_200);
    let flows = worker.flows();
    let heard = [0, 1, 4].map(|place| tail(&flows[place], 24_000));
    for ((first, second), chosen) in heard[0].iter().zip(&heard[1]).zip(&heard[2]) {
        assert_eq!((*first, *chosen), (-second, *second), "the two together are silence, and the second one is heard");
    }
    let turns = heard[0].windows(2).filter(|pair| pair[1] != pair[0] + 1).inspect(|pair| assert_eq!(*pair, [125_000, 120_001], "only the turn of the loop")).count();
    assert!((4..=5).contains(&turns), "{turns}");
    let state = read(wbs_plugin::route_get(PLAYERS, ""));
    assert_eq!((&state["compare"]["aligned"], &state["players"][0]["late_samples"], &state["stalls"]), (&json!(true), &json!(0), &json!(0)));
    let (status, refusal) = match wbs_plugin::route_post(STACKS, &json!({"action": "compare", "stack": pair, "first": take, "second": mix}).to_string()) {
        Some(Ok(Reply::Json(status, body))) => (status, String::from_utf8(body).unwrap()),
        _ => panic!("no answer"),
    };
    assert!(status == 409 && refusal.contains("plays now"), "{status} {refusal}");
    post(PLAYERS, json!({"action": "stop", "players": [1, 2]}));
    play_for(&mut worker, &mut clock, 50);

    // The same tone, and the same one with half of its level: the louder one is told, and MATCH makes them equal.
    let tone = |level: f64| (0..5 * SECOND).map(move |position| (level * (position as f64 * std::f64::consts::TAU / 48.0).sin() / STEP) as i32);
    let (loud, soft) = (record(tone(0.2), 0), record(tone(0.1), 0));
    [&loud, &soft].into_iter().for_each(|uuid| measure(uuid));
    let tones = stack(&[(&loud, "mix"), (&soft, "mix")]);
    let answer = compare(&tones, &loud, &soft, false);
    let difference = answer["level"]["difference"].as_f64().unwrap();
    assert!((difference + 6.02).abs() < 0.05 && answer["level"]["louder"] == "first" && answer["level"]["match"]["equally_loud"] == false, "{answer}");
    let state = post(PLAYERS, answer["level"]["match"]["request"].clone());
    assert_eq!(state["compare"]["equally_loud"], true);
    let answer = compare(&tones, &loud, &soft, true);
    assert!((answer["level"]["difference"].as_f64().unwrap() - difference).abs() < 1e-9, "the difference is that without MATCH");
    assert_eq!((&answer["level"]["match"]["on"], &answer["level"]["match"]["equally_loud"]), (&json!(true), &json!(true)));
    wbs_recording_player_app::bank().close();
    remove(&[&take, &mix, &loud, &soft]);
}
