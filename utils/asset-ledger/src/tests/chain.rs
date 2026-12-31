// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The chain as it should be: entries, rotation, several writers, reading back, and notes elsewhere.

use super::*;
use std::process::Command;

/// Names the folder for the test program that was started as a second writer.
const WRITER_FOLDER: &str = "ASSET_LEDGER_TEST_WRITER";

#[test]
fn entries_are_chained_and_read_back() {
    let folder = Folder::new("chained");
    let ledger = Ledger::new(&folder.path("ledger"));
    assert_eq!(ledger.chain.head(), Ok(None));
    assert!(ledger.chain.verify(&[]).unwrap().intact);
    assert!(!folder.path("ledger").exists(), "reading makes nothing");
    let text = filled(&ledger, 3);
    let lines: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines[0]["previous"], NOTHING_BEFORE);
    assert_eq!((&lines[1]["previous"], &lines[2]["previous"]), (&lines[0]["hash"], &lines[1]["hash"]));
    assert_eq!(lines[2]["entry"], json!({"event": "made", "asset": asset(3).to_string(), "actor": {"kind": "program", "program": "test"}}));
    // The hash can be made again with other programs: everything before the key.
    let line = text.lines().next().unwrap();
    assert_eq!(line::hash_of(line.split(",\"hash\":").next().unwrap().as_bytes()), lines[0]["hash"].as_str().unwrap());
    let verification = ledger.chain.verify(&[]).unwrap();
    assert_eq!((verification.intact, verification.entries, verification.head.map(|head| head.sequence)), (true, 3, Some(3)));
    let found = ledger.history(asset(2), None, 10).unwrap();
    assert_eq!((found.lines.len(), found.lines[0].sequence, found.unreadable), (1, 2, 0));
    let sequences = |before, limit| ledger.chain.read(before, limit, |_| true).unwrap().lines.iter().map(|line| line.sequence).collect::<Vec<_>>();
    assert_eq!((sequences(None, 2), sequences(Some(3), 2), sequences(Some(1), 2)), (vec![3, 2], vec![2, 1], vec![]));
}

#[test]
fn a_wrong_entry_is_refused_with_its_reason_and_writes_nothing() {
    let folder = Folder::new("refused");
    let ledger = Ledger::new(&folder.path("ledger"));
    let good = entry(1);
    let wrong = [
        (Entry { actor: Actor { kind: ActorKind::Person, program: "A. Person".into() }, ..good.clone() }, "actor.program"),
        (Entry { code: Some("said by A. Person".into()), ..good.clone() }, "code"),
        (Entry { place: Some("/home/person/take.wav".into()), ..good.clone() }, "place"),
        (Entry { audio_sha256: Some("abc".into()), ..good.clone() }, "audio_sha256"),
        (Entry { event: Event::Checked, ..good.clone() }, "outcome"),
        (Entry { event: Event::Override, ..good.clone() }, "override"),
    ];
    for (entry, reason) in wrong {
        let Err(Error::Refused(text)) = ledger.record(&entry) else { panic!("{entry:?} was taken") };
        assert!(text.contains(reason) && !text.contains("Person"), "{text}");
    }
    assert!(matches!(ledger.chain.append(&json!({"text": "x".repeat(LONGEST_LINE)})), Err(Error::Refused(_))));
    assert!(matches!(ledger.chain.append(&json!({"hash": "x"})), Err(Error::Refused(_))));
    // The key as a text is no trouble.
    assert!(ledger.chain.append(&json!({"text": "\"hash\":"})).is_ok());
    let line = &ledger.chain.read(None, 9, |_| true).unwrap().lines[0];
    assert_eq!((line.sequence, &line.missed), (1, &None), "a refused entry was not missed by the disk");
}

#[test]
fn every_event_has_its_entry() {
    let folder = Folder::new("events");
    let ledger = Ledger::new(&folder.path("ledger"));
    let events = [Event::Made, Event::Ingested, Event::Sealed, Event::Copied, Event::Exported, Event::Accessed, Event::Checked, Event::Changed, Event::Moved, Event::Deleted, Event::Override];
    for event in events {
        let mut entry = Entry::new(event, asset(1), ActorKind::Person, "gate");
        entry.outcome = (event == Event::Checked).then_some(Outcome::Unchanged);
        entry.code = (event == Event::Override).then(|| "sample-rate".into());
        ledger.record(&entry).unwrap();
        assert_eq!(ledger.is_deleted(asset(1)).unwrap(), event == Event::Deleted);
    }
    let names: Vec<String> = ledger.history(asset(1), None, 99).unwrap().lines.iter().rev().map(|line| line.entry["event"].as_str().unwrap().into()).collect();
    assert_eq!(names, ["made", "ingested", "sealed", "copied", "exported", "accessed", "checked", "changed", "moved", "deleted", "override"]);
    assert!(ledger.chain.verify(&[]).unwrap().intact);
}

/// A recording that was deleted stays deleted when somebody asks for it or checks it afterwards.
#[test]
fn a_read_after_a_delete_does_not_bring_the_asset_back() {
    let folder = Folder::new("read-after-delete");
    let ledger = Ledger::new(&folder.path("ledger"));
    ledger.record(&Entry::new(Event::Deleted, asset(1), ActorKind::Person, "test")).unwrap();
    ledger.record(&Entry { code: Some("audition".into()), ..Entry::new(Event::Accessed, asset(1), ActorKind::Person, "test") }).unwrap();
    assert!(ledger.is_deleted(asset(1)).unwrap());
    ledger.record(&Entry::new(Event::Made, asset(1), ActorKind::Program, "test")).unwrap();
    assert!(!ledger.is_deleted(asset(1)).unwrap());
}

/// The ledger of the Tap is beside the log, and every part gets the same one.
#[test]
fn the_shared_ledger_is_one_and_beside_the_log() {
    assert_eq!(folder_of_the_tap(), wbs_log::log_path().with_file_name("asset-ledger"));
    assert!(std::ptr::eq(shared(), shared()));
    assert_eq!(shared().chain.folder(), folder_of_the_tap());
}

#[test]
fn a_full_file_is_followed_by_a_new_one_and_the_chain_goes_on() {
    let folder = Folder::new("rotation");
    let ledger = Ledger { chain: Chain::with_segment_bytes(&folder.path("ledger"), 500) };
    filled(&ledger, 40);
    let last = (1..).take_while(|number| segment(&ledger, *number).exists()).last().unwrap();
    assert!(last > 5, "{last} files");
    let verification = ledger.chain.verify(&[]).unwrap();
    assert_eq!((verification.intact, verification.entries, verification.files), (true, 40, u64::from(last)));
    let read = |number| std::fs::read_to_string(segment(&ledger, number)).unwrap();
    let field = |line: &str, key: &str| serde_json::from_str::<Value>(line).unwrap()[key].clone();
    assert_eq!(field(read(2).lines().next().unwrap(), "previous"), field(read(1).lines().last().unwrap(), "hash"));
    assert_eq!(ledger.chain.read(None, 100, |_| true).unwrap().lines.len(), 40);
    // A file from the middle, from the start and from the end that is not there.
    std::fs::rename(segment(&ledger, 3), folder.path("kept")).unwrap();
    assert_eq!(kinds(&ledger.chain.verify(&[]).unwrap()), [ProblemKind::Removed]);
    std::fs::rename(folder.path("kept"), segment(&ledger, 3)).unwrap();
    std::fs::rename(segment(&ledger, 1), folder.path("kept")).unwrap();
    assert_eq!(kinds(&ledger.chain.verify(&[]).unwrap()), [ProblemKind::Removed]);
    std::fs::rename(folder.path("kept"), segment(&ledger, 1)).unwrap();
    let head = ledger.chain.head().unwrap().unwrap();
    std::fs::remove_file(segment(&ledger, last)).unwrap();
    assert!(ledger.chain.verify(&[]).unwrap().intact, "the chain alone cannot tell that its end was cut off");
    assert_eq!(kinds(&ledger.chain.verify(&[head]).unwrap()), [ProblemKind::NotedMissing]);
}

/// Not a test of its own: what the second program of the next test does.
#[test]
fn writer_in_another_program() {
    let Some(folder) = std::env::var_os(WRITER_FOLDER) else { return };
    let ledger = Ledger { chain: Chain::with_segment_bytes(Path::new(&folder), 2000) };
    filled(&ledger, 50);
}

#[test]
fn two_programs_and_two_threads_write_one_chain() {
    let folder = Folder::new("writers");
    let ledger_folder = folder.path("ledger");
    let programs: Vec<_> = (0..2)
        .map(|_| Command::new(std::env::current_exe().unwrap()).args(["writer_in_another_program", "--test-threads=1"]).env(WRITER_FOLDER, &ledger_folder).stdout(std::process::Stdio::null()).spawn().unwrap())
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            // Each has its own chain, as two plugins of one Tap have.
            scope.spawn(|| filled(&Ledger { chain: Chain::with_segment_bytes(&ledger_folder, 2000) }, 50));
        }
    });
    for mut program in programs {
        assert!(program.wait().unwrap().success());
    }
    let verification = Chain::new(&ledger_folder).verify(&[]).unwrap();
    assert_eq!((verification.intact, verification.entries, verification.interruptions), (true, 200, 0), "{verification:?}");
    assert!(verification.files > 10);
}

#[test]
fn a_ledger_that_is_held_is_told_as_busy_and_the_entry_is_counted() {
    let folder = Folder::new("held");
    let mut ledger = Ledger::new(&folder.path("ledger"));
    ledger.chain.longest_wait = std::time::Duration::from_millis(50);
    filled(&ledger, 1);
    let holder = std::fs::File::open(folder.path("ledger/ledger.lock")).unwrap();
    holder.lock().unwrap();
    assert!(matches!(ledger.record(&entry(2)), Err(Error::Busy(_))));
    drop(holder);
    ledger.record(&entry(3)).unwrap();
    let missed = ledger.chain.read(None, 1, |_| true).unwrap().lines[0].missed.clone().unwrap();
    assert_eq!((missed.count, missed.reason.as_str()), (1, "busy"));
}

#[test]
fn a_ledger_that_was_written_again_agrees_with_itself_and_not_with_the_notes() {
    let folder = Folder::new("notes");
    let (ledger, other_disk) = (Ledger::new(&folder.path("ledger")), folder.path("other disk"));
    filled(&ledger, 3);
    let head = ledger.chain.head().unwrap().unwrap();
    assert!(matches!(note(&other_disk, &head), Err(Error::Storage(_))), "a disk that is not there is told");
    std::fs::create_dir(&other_disk).unwrap();
    assert_eq!(read_notes(&other_disk), Ok(vec![]));
    assert_eq!((note(&other_disk, &head), note(&other_disk, &head)), (Ok(true), Ok(false)));
    filled(&ledger, 2);
    // A note that a crash cut short.
    let path = other_disk.join(NOTES_NAME);
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap() + "{\"sequence\":4,\"ha").unwrap();
    note(&other_disk, &ledger.chain.head().unwrap().unwrap()).unwrap();
    let notes = read_notes(&other_disk).unwrap();
    assert_eq!(notes.iter().map(|note| note.sequence).collect::<Vec<_>>(), [3, 5]);
    let verification = ledger.chain.verify(&notes).unwrap();
    assert_eq!((verification.intact, verification.notes_agreed), (true, 2));
    // Somebody who can write the file makes all of it again, without the second entry.
    std::fs::remove_dir_all(ledger.chain.folder()).unwrap();
    let forger = Ledger::new(ledger.chain.folder());
    for number in [1, 3, 4, 5, 6] {
        forger.record(&entry(number)).unwrap();
    }
    assert!(ledger.chain.verify(&[]).unwrap().intact, "the chain alone cannot tell");
    assert_eq!(kinds(&ledger.chain.verify(&notes).unwrap()), [ProblemKind::NotAsNoted, ProblemKind::NotAsNoted]);
}
