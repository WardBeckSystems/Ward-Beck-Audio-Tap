// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The writer with real files and a real chain, in one test because a program has one queue: the UUID (Universally Unique
//! Identifier) in the file, the checksum, only the name; a full queue; the end of the program; and a changed line is found.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wbs_as_run::{time_now, Airing, Event, Failure, CAPACITY};
use wbs_as_run_log::{day_of, write_until, BroadcastDay, LocalTime, Pace};
use wbs_asset_ledger::Chain;

const ASSET: &str = "019b7212-0000-7000-8000-00000000000a";
const MOVED: &str = "019b7212-0000-7000-8000-00000000000b";

/// Writes a small WAVE file with `audio`, and with a UUID when there is one.
fn write_wave(path: &Path, audio: &[u8], asset: Option<&str>) {
    let mut chunks = b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0".to_vec();
    if let Some(asset) = asset {
        let xml = format!("<BWFXML><FILE_UID>{asset}</FILE_UID></BWFXML>");
        let xml = format!("{xml}{}", " ".repeat(xml.len() % 2));
        chunks.extend([b"iXML", &(xml.len() as u32).to_le_bytes()[..], xml.as_bytes()].concat());
    }
    chunks.extend([b"data", &(audio.len() as u32).to_le_bytes()[..], audio].concat());
    std::fs::write(path, [b"RIFF", &(chunks.len() as u32).to_le_bytes()[..], &chunks].concat()).unwrap();
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn entries(chain: &Chain) -> Vec<Value> {
    let mut entries: Vec<Value> = chain.read(None, usize::MAX, |_| true).unwrap().lines.into_iter().map(|line| line.entry).collect();
    entries.reverse();
    entries
}

fn wait_for(chain: &Chain, what: &str, is_there: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let start = Instant::now();
    loop {
        let found = entries(chain);
        if is_there(&found) {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(120), "{what}: {found:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// It ends the writer, also when a check before it fails: else the test would wait for ever.
struct Ending<'flag>(&'flag AtomicBool);

impl Drop for Ending<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn what_the_players_tell_is_in_the_chain() {
    let own = wbs_log::test_folder().unwrap();
    let (library, folder) = (own.join("library"), own.join("as-run-log"));
    std::fs::create_dir_all(library.join("spots")).unwrap();
    write_wave(&library.join("spots/known.wav"), &[1; 960], Some(ASSET));
    write_wave(&library.join("plain.wav"), &[2; 960], None);
    std::fs::write(library.join("film.mp4"), b"no wave").unwrap();
    write_wave(&library.join("changed.wav"), &[3; 960], Some(ASSET));
    // Outside the library: a recording that moved, and a file that no player can have found by its address.
    let elsewhere = own.join("other drive");
    std::fs::create_dir_all(&elsewhere).unwrap();
    write_wave(&elsewhere.join("moved.wav"), &[4; 960], Some(MOVED));
    write_wave(&elsewhere.join("nameless.wav"), &[5; 960], None);
    let outside = |name: &str| elsewhere.join(name).to_str().unwrap().to_string();
    let (moved, nameless, address) = (outside("moved.wav"), outside("nameless.wav"), format!("urn:uuid:{MOVED}"));
    let too_long = outside(&"a folder/".repeat(200));

    wbs_as_run::open("carts", library);
    let receiver = wbs_as_run::attach().unwrap();
    let mut airing = Airing::new("carts", "wbs-carts-pl400-1", 48_000);
    // The queue is full before the writer looks: the last note, an end, is lost.
    for _ in 0..CAPACITY / 2 {
        airing.start("before.wav", None, None, time_now());
        airing.finish(Event::Ended);
    }
    airing.start("lost.wav", None, None, time_now());
    airing.finish(Event::Ended);
    assert_eq!(wbs_as_run::lost(), 2);

    let is_over = AtomicBool::new(false);
    let chain = Chain::new(&folder);
    let pace = Pace { rest: Duration::from_millis(2), bytes_per_second: 1_000_000_000 };
    std::thread::scope(|scope| {
        let (is_over, folder) = (&is_over, &folder);
        let end = Ending(is_over);
        let ending = scope.spawn(move || write_until(receiver, &Chain::new(folder), pace, || is_over.load(Ordering::Relaxed)));
        let found = wait_for(&chain, "the first notes", |found| found.len() > CAPACITY);
        assert_eq!(found[CAPACITY], json!({"event": "lost", "notes": 2}));
        assert_eq!(found[0]["not_identified"], "no such file in the library");

        let start = time_now();
        for (item, stamp) in [("spots/known.wav", None), ("plain.wav", None), ("film.mp4", None), ("changed.wav", Some((1, None))), ("../plain.wav", None), (&moved, None), (&address, None), (&nameless, None), (&too_long, None)] {
            airing.start(item, stamp, Some(480), start);
            airing.play(480, start);
            airing.finish(Event::Ended);
        }
        airing.fail("film.mp4", Failure::NotReadable, start);
        let found = wait_for(&chain, "the checksums", |found| found.iter().filter(|entry| entry["event"] == "identified").count() >= 2 && found.iter().any(|entry| entry["event"] == "failed"));
        let ends: Vec<&Value> = found.iter().filter(|entry| entry["event"] == "ended" && entry["item"] != "before.wav").collect();
        assert_eq!((&ends[0]["item"], &ends[0]["asset"], &ends[0]["played_samples"], &ends[0]["played_through"]), (&json!("spots/known.wav"), &json!(ASSET), &json!(480), &json!(true)));
        assert_eq!(ends[3]["not_identified"], "the file changed after the player loaded it");
        assert_eq!(ends[4]["not_identified"], "the name is not that of a file in the library");
        assert_eq!((&ends[5]["item"], &ends[5]["asset"]), (&json!("moved.wav"), &json!(MOVED)), "found again outside the library");
        assert_eq!((&ends[6]["item"], &ends[6]["asset"]), (&json!(address), &json!(MOVED)), "not found, and still known");
        assert_eq!((&ends[7]["item"], &ends[7]["not_identified"]), (&json!("nameless.wav"), &json!("the name is not that of a file in the library")));
        assert_eq!((&ends[8]["item"], &ends[8]["item_is_cut"]), (&json!("a file outside the library"), &json!(true)));
        assert!(!json!(found).to_string().contains(own.to_str().unwrap()), "no whole path");

        // Still on air when the program stops: the player tells its end when it is asked.
        airing.start("plain.wav", None, None, time_now());
        wait_for(&chain, "the last start", |found| found.last().is_some_and(|entry| entry["event"] == "started" && entry["audio_sha256"] == hash(&[2; 960])));
        drop(end);
        while !ending.is_finished() {
            airing.play(48, time_now());
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let last = entries(&chain).pop().unwrap();
    assert_eq!((&last["event"], &last["audio_sha256"]), (&json!("program_stopped"), &json!(hash(&[2; 960]))));
    let today = LocalTime::of(time_now()).unwrap().text()[..10].to_string();
    // The test can run over midnight: then a part is in the day before.
    let day = day_of(&chain, &BroadcastDay::new(&today, None).unwrap()).unwrap();
    if day.airings.len() == CAPACITY / 2 + 11 {
        let of = |item: &str| day.airings.iter().find(|airing| airing.item == item).unwrap();
        assert_eq!(of("plain.wav").identity.audio_sha256.as_deref(), Some(hash(&[2; 960]).as_str()), "the checksum came after the end");
        assert_eq!(of("film.mp4").identity.file_sha256.as_deref(), Some(hash(b"no wave").as_str()));
        assert_eq!(day.lost_notes, 2);
    }

    assert!(chain.verify(&[]).unwrap().intact);
    let file = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|ending| ending == "jsonl")).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replacen("spots/known.wav", "spots/other.wav", 1)).unwrap();
    let verification = chain.verify(&[]).unwrap();
    assert!(!verification.intact && verification.problem_count > 0, "a changed name is found");
}
