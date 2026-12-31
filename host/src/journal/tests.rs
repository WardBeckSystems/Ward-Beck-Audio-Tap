// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the command journal.

use super::*;

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("wbs-journal-{}-{name}.edl.jsonl", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

fn command(at: SystemTime, path: &str, body: &[u8], from: &str) -> Command {
    Command { at, path: path.into(), body: body.into(), from: from.into(), cause: None }
}

#[test]
fn the_keyframe_keeps_the_values_of_the_parameters_that_can_be_set() {
    let listed = json!({"path": "a/1", "module": "a", "label": "One", "kind": "bool", "unit": "", "value": true, "set": {"path": "/api/a"}, "get": {}});
    let action = json!({"path": "a/2", "kind": "action", "set": null});
    let routes = parameters_keyframe(|_| Some(json!({"params": [listed, action]}))).unwrap();
    assert_eq!(routes["/api/params"]["params"], json!([{"path": "a/1", "module": "a", "label": "One", "kind": "bool", "unit": "", "value": true, "set": {"path": "/api/a"}}]));
}

/// A press and its release are two lines however close they are, and the reading starts after the number asked.
#[test]
fn a_press_and_its_release_are_both_kept() {
    let path = scratch("press");
    let at = UNIX_EPOCH + Duration::new(20000 * 86400 + 50602, 500_000_000);
    let mut journal = Journal::open(path.clone(), at).unwrap();
    journal.event(&command(at, "/api/coms/talk", br#"{"station": 1, "talk": true}"#, "turret")).unwrap();
    journal.event(&command(at, "/api/coms/talk", br#"{"station": 1, "talk": false}"#, "turret")).unwrap();
    let events = read_after(&path, 0).events;
    assert_eq!(events.len(), 2);
    assert_eq!((events[0]["body"]["talk"].clone(), events[1]["body"]["talk"].clone()), (json!(true), json!(false)));
    assert_eq!(events[0]["utc"], "14:03:22.500");
    assert_eq!(events[0]["time_reference"], json!(50602u64 * 48000 + 24000));
    assert_eq!(events[0]["tai"], format!("{}.500000", 20000u64 * 86400 + 50602 + 37));
    assert_eq!(read_after(&path, 1).events.len(), 1);
    std::fs::remove_file(path).unwrap();
}

/// Why: the journal of a take leads to its audio by the identifier, whatever the files are called later.
#[test]
fn each_audio_file_of_the_take_has_one_line_with_its_identifier() {
    let path = scratch("audio");
    let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
    let row = |name: &str, open: bool| json!({"path": format!("/audio/{name}.wav"), "uuid": format!("uuid-{name}"), "open": open});
    for files in [json!([row("a", true)]), json!([row("b", true), row("a", true), row("before", false)]), json!([row("b", true)])] {
        journal.audio(SystemTime::now(), &open_audio(&json!({"files": files}))).unwrap();
    }
    // An older SPROCKETS gives no identifier.
    journal.audio(SystemTime::now(), &open_audio(&json!({"files": [{"path": "/audio/c.wav", "open": true}]}))).unwrap();
    let lines: Vec<Value> = std::fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let audio: Vec<(&str, &str)> = lines.iter().filter(|line| line["type"] == "audio").map(|line| (line["uuid"].as_str().unwrap(), line["file"].as_str().unwrap())).collect();
    assert_eq!(audio, [("uuid-a", "a.wav"), ("uuid-b", "b.wav")]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_held_commands_have_a_limit() {
    let mut state = State::new();
    let long = |length: usize| command(UNIX_EPOCH, "/api/a", &vec![b'1'; length], "");
    for _ in 0..MOST_HELD + 5 {
        state.hold(long(10));
    }
    assert_eq!(state.held.len(), MOST_HELD);
    for _ in 0..5 {
        state.hold(long(MOST_HELD_BYTES / 2));
    }
    assert_eq!(state.held.len(), 2, "the newest ones");
    state.hold(long(MOST_HELD_BYTES * 2));
    assert_eq!(state.held.len(), 1);
}

#[test]
fn secrets_are_not_written() {
    let path = scratch("secrets");
    let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
    journal.event(&command(SystemTime::now(), "/api/telephone", br#"{"line": 1, "password": "hunter2", "more": [{"api_token": "hunter3"}]}"#, "page")).unwrap();
    journal.event(&command(SystemTime::now(), "/api/params", br#"{"path": "obs/1/password", "value": "hunter4"}"#, "page")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("hunter"), "{text}");
    assert!(text.contains(r#""line":1"#));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_take_of_the_status() {
    let file = json!([{"path": "/audio/2026-12-27/2026-12-27 14-00-00.wav", "open": true}]);
    assert_eq!(take_of(&json!({"state": "off", "av": {"running": false}, "files": file})), Take::None);
    assert_eq!(take_of(&json!({"state": "wait", "files": []})), Take::Coming);
    assert_eq!(take_of(&json!({"state": "off", "av": {"running": true}})), Take::Coming);
    assert_eq!(take_of(&json!({"state": "roll", "files": file})), Take::Rolling(vec!["/audio/2026-12-27/2026-12-27 14-00-00.wav".into()]));
}

/// Gives the look that sees these audio files open.
fn rolling(files: &[&str]) -> Option<Take> {
    Some(Take::Rolling(files.iter().map(PathBuf::from).collect()))
}

/// A cut keeps the journal, a stop and start between two looks does not, and neither does a wait.
#[test]
fn a_new_take_gets_a_new_journal() {
    let start = Instant::now();
    let at = |milliseconds| start + Duration::from_millis(milliseconds);
    let mut watch = Watch::default();
    assert_eq!(watch.step(rolling(&["a.wav"]), false, at(0), at(5)), Step::Begin("a.edl.jsonl".into()));
    assert_eq!(watch.step(rolling(&["b.wav", "a.wav"]), true, at(250), at(255)), Step::Keep);
    assert_eq!(watch.step(rolling(&["b.wav"]), true, at(1500), at(1505)), Step::Keep);
    // Two cuts between two looks leave two new files open.
    assert_eq!(watch.step(rolling(&["d.wav", "c.wav"]), true, at(1750), at(1755)), Step::Keep);
    assert_eq!(watch.step(rolling(&["e.wav"]), true, at(2000), at(2005)), Step::Begin("e.edl.jsonl".into()));
    // After a slow answer a new file can be a cut.
    assert_eq!(watch.step(rolling(&["f.wav"]), true, at(4000), at(4005)), Step::Keep);
    assert_eq!(watch.step(Some(Take::Coming), true, at(4250), at(4255)), Step::Close);
    for _ in 0..MOST_EMPTY_LOOKS {
        assert_eq!(watch.step(rolling(&[]), false, at(4500), at(4505)), Step::Keep);
    }
    assert_eq!(watch.step(rolling(&[]), false, at(4750), at(4755)), Step::Close);
}

#[test]
fn a_missed_look_keeps_an_open_journal_for_a_while() {
    let now = Instant::now();
    let mut watch = Watch::default();
    for _ in 1..MOST_MISSED_LOOKS {
        assert_eq!(watch.step(None, true, now, now), Step::Keep);
    }
    assert_eq!(watch.step(None, true, now, now), Step::End);
    assert_eq!(Watch::default().step(None, false, now, now), Step::End);
}

/// The commands that came before the journal opened are in it, but not those from before the take.
#[test]
fn held_commands_start_the_journal() {
    let path = scratch("held");
    let mut state = State::new();
    let time = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    for (seconds, level) in [(10, 1), (30, 2)] {
        let body = json!({"level_db": level}).to_string();
        state.held.push_back(command(time(seconds), "/api/faders", body.as_bytes(), "page"));
    }
    state.forget_before(time(20));
    state.start(Journal::open(path.clone(), time(40)).unwrap());
    let events = read_after(&path, 0).events;
    assert_eq!(events.len(), 1);
    assert_eq!((events[0]["n"].clone(), events[0]["body"]["level_db"].clone()), (json!(1), json!(2)));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_keyframe_and_keypad_digits_hold_no_secrets() {
    let routes = state_routes(|_| Some(json!({"trunks": [{"password": "hunter5"}]})));
    assert_eq!(routes.len(), KEYFRAME_ROUTES.len());
    assert!(!Value::Object(routes).to_string().contains("hunter"));
    let path = scratch("digits");
    let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
    journal.event(&command(SystemTime::now(), "/api/telephone", br#"{"line": 1, "digits": "4711#"}"#, "page")).unwrap();
    assert_eq!(read_after(&path, 0).events[0]["body"], json!({"line": 1, "digits": "[redacted]"}));
    std::fs::remove_file(path).unwrap();
}

/// A reading gives when the journal opened and the state it opened with, from the last header only.
#[test]
fn a_reading_gives_the_header_and_the_keyframe() {
    let path = scratch("reading");
    let at = UNIX_EPOCH + Duration::from_secs(100);
    let mut journal = Journal::open(path.clone(), at).unwrap();
    journal.line("keyframe", at, json!({"state": {"/api/faders": {"channels": []}}})).unwrap();
    journal.line("keyframe", at, json!({"state": {"/api/params": {"params": []}}})).unwrap();
    let reading = read_after(&path, 0);
    assert_eq!(reading.opened["tai"], "137.000000");
    assert_eq!(reading.state, json!({"/api/faders": {"channels": []}, "/api/params": {"params": []}}));
    Journal::open(path.clone(), at).unwrap();
    assert_eq!(read_after(&path, 0).state, Value::Null);
    std::fs::remove_file(path).unwrap();
}

/// The numbers of a continued journal start again; a journal that cannot be written is still the last one.
#[test]
fn a_continued_journal_and_a_failed_write() {
    let path = scratch("continued");
    for level in [1, 2] {
        let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
        journal.event(&command(SystemTime::now(), "/api/faders", json!({"level_db": level}).to_string().as_bytes(), "page")).unwrap();
    }
    let events = read_after(&path, 0).events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["body"]["level_db"], json!(2));
    let mut state = State::new();
    // Opened for reading only: every write fails.
    let mut unwritable = Journal::open(path.clone(), SystemTime::now()).unwrap();
    (unwritable.file, unwritable.events) = (File::open(&path).unwrap(), 1);
    state.open = Some(unwritable);
    append(&mut state, &command(SystemTime::now(), "/api/faders", b"{}", "page"));
    assert!(state.open.is_none());
    assert_eq!(state.last, Some((path.clone(), 1)));
    std::fs::remove_file(path).unwrap();
}

/// A GET that sets a rack is written as its POST; a GET that only reads is not.
#[test]
fn a_get_that_sets_a_rack_is_a_command() {
    let body = rack_command("/api/racks/M462B.2", "on=true&lf_gain_db=3&source=flow+a").unwrap();
    assert_eq!(body, json!({"id": "M462B.2", "on": true, "source": "flow a", "settings": {"lf_gain_db": 3.0}}));
    assert_eq!(rack_command("/api/racks/M462B.2", ""), None);
    assert_eq!(rack_command("/api/racks/flows", "after=1"), None);
    assert_eq!(rack_command("/api/faders", "on=true"), None);
}

/// Neither a refused command nor a route that is no command (a page's heartbeat) starts a watch.
#[test]
fn only_accepted_commands_are_heard() {
    heard("/api/sprockets", b"{}", "page", SystemTime::now(), 409);
    heard("/api/heartbeat", b"{}", "page", SystemTime::now(), 200);
    settle();
    assert_eq!(state().asked, 0);
}

/// Why: a control thread must never wait for the journal, however slow the disk is.
#[test]
fn a_full_queue_drops_and_counts_and_does_not_wait() {
    let (sender, _receiver) = sync_channel(2);
    let lost = AtomicU64::new(0);
    for _ in 0..5 {
        offer(&sender, &lost, command(SystemTime::now(), "/api/faders", b"{}", "tap/midi"));
    }
    assert_eq!(lost.load(Ordering::Relaxed), 3);
}

/// A rack sends its commands to the supervisor, which writes the same.
#[test]
fn a_command_of_a_rack_arrives_whole() {
    let mut sent = command(UNIX_EPOCH + Duration::new(100, 7), "/api/faders", br#"{"ch": 1}"#, "logic");
    sent.cause = Some("/api/snapshot".into());
    assert_eq!(Command::from_json(&sent.json()), Some(sent.clone()));
    sent.cause = None;
    assert_eq!(Command::from_json(&sent.json()), Some(sent));
    assert_eq!(Command::from_json(&json!({"path": "/api/faders"})), None);
}

#[test]
fn the_event_of_a_recall_names_its_cause() {
    let path = scratch("cause");
    let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
    let mut set = command(SystemTime::now(), "/api/faders", b"{}", "page");
    journal.event(&set).unwrap();
    journal.line("lost", SystemTime::now(), json!({"count": 3})).unwrap();
    assert_eq!(read_after(&path, 0).lost, 3);
    set.cause = Some("/api/snapshot".into());
    journal.event(&set).unwrap();
    let events = read_after(&path, 0).events;
    assert_eq!((events[0].get("cause"), &events[1]["cause"]), (None, &json!("/api/snapshot")));
    std::fs::remove_file(path).unwrap();
}

/// Each new audio file of the take has a keyframe, and a long file has one each KEYFRAME_EVERY.
#[test]
fn a_keyframe_for_each_audio_file_and_each_ten_minutes() {
    let path = scratch("due");
    let start = Instant::now();
    let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
    let mut next = |files: &[&str], seconds: u64| {
        let files: Vec<PathBuf> = files.iter().map(|file| Path::new("/audio").join(file)).collect();
        journal.next_keyframe(&files, start + Duration::from_secs(seconds)).map(|keyframe| (keyframe.number, keyframe.audio.join(" ")))
    };
    assert_eq!(next(&[], 0), None);
    assert_eq!(next(&["a.wav"], 0), Some((1, "a.wav".into())));
    assert_eq!(next(&["a.wav"], 599), None);
    // A cut: both files are open for a moment, then the new one alone.
    assert_eq!(next(&["b.wav", "a.wav"], 599), Some((2, "b.wav".into())));
    assert_eq!(next(&["b.wav"], 600), None);
    assert_eq!(next(&["b.wav"], 1199), Some((3, String::new())));
    // Two quick cuts between two looks.
    assert_eq!(next(&["d.wav", "c.wav"], 1200), Some((4, "d.wav c.wav".into())));
    std::fs::remove_file(path).unwrap();
}

/// The state of a reading is that of the start; a later keyframe is listed, and read by its number.
#[test]
fn the_later_keyframes_are_listed_and_read_by_number() {
    let path = scratch("keyframes");
    let at = UNIX_EPOCH + Duration::from_secs(100);
    let mut journal = Journal::open(path.clone(), at).unwrap();
    let routes = |level: i64| Map::from_iter([("/api/faders".to_string(), json!({"level": level}))]);
    let parameters = Map::from_iter([("/api/params".to_string(), json!({"params": []}))]);
    for number in 1..=2 {
        // A file name that looks like the end of the head.
        let keyframe = Keyframe { number, audio: vec![r#"x","state":.wav"#.into()] };
        journal.keyframe(&keyframe, at, routes(number as i64)).unwrap();
        journal.keyframe(&keyframe, at, parameters.clone()).unwrap();
    }
    // A command that holds the words of a keyframe is still an event.
    journal.event(&command(at, "/api/coms", br#"{"type":"keyframe","state":1}"#, "page")).unwrap();
    let reading = read_after(&path, 0);
    assert_eq!(reading.state, json!({"/api/faders": {"level": 1}, "/api/params": {"params": []}}));
    assert_eq!(reading.events.len(), 1);
    assert_eq!(reading.keyframes.len(), 2, "two parts of keyframe 2");
    assert_eq!((&reading.keyframes[0]["number"], &reading.keyframes[0]["tai"], reading.keyframes[0].get("state")), (&json!(2), &json!("137.000000"), None));
    assert_eq!(reading.keyframes[0]["audio"], json!([r#"x","state":.wav"#]));
    let second = read_keyframe(&path, 2);
    assert_eq!((second.len(), &second[0]["state"]["/api/faders"]["level"]), (2, &json!(2)));
    assert!(read_keyframe(&path, 3).is_empty());
    std::fs::remove_file(path).unwrap();
}

/// Why: a declaration of SPROCKETS and an edit of the asset catalogue can have the names of people in them, and a take is
/// given away with its journal. The import, the proxies, the ledger, the as-run log and the measurements are not commands of the console either.
#[test]
fn the_names_of_people_stay_out_of_the_journal() {
    let routes = ["/api/sprockets/declaration", "/api/sprockets/asset", "/api/catalogue", "/api/import", "/api/proxies", "/api/ledger", "/api/as-run", "/api/audio-profiles"];
    let asked = state().asked;
    for route in routes {
        assert!(!COMMAND_ROUTES.contains(&route) && !INDIRECT_ROUTES.contains(&route), "{route} is written as a command");
        assert!(!KEYFRAME_ROUTES.iter().any(|keyframe| route.starts_with(&format!("{keyframe}/")) || *keyframe == route), "{route} is in the keyframe");
        heard(route, br#"{"operator": {"name": "A Person", "agreed": true}}"#, "page", SystemTime::now(), 200);
    }
    settle();
    assert_eq!(state().asked, asked);
}
