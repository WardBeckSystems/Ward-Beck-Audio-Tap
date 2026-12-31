// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The scrubber on small recordings.

use super::*;
use crate::wave::{Wave, READ_SIZE};
use std::cell::Cell;
use std::time::{Duration, Instant};

const NEVER: &dyn Fn() -> bool = &|| false;

/// A bin with recordings, a ledger, and the scrubber of both.
struct Bench {
    folder: Folder,
    ledger: Ledger,
}

impl Bench {
    fn new(name: &str) -> Bench {
        let folder = Folder::new(name);
        let ledger = Ledger::new(&folder.path("ledger"));
        Bench { folder, ledger }
    }

    fn take(&self, name: &str) -> PathBuf {
        self.folder.path("bin").join(name)
    }

    fn scrubber(&self) -> Scrubber<'_> {
        Scrubber { ledger: &self.ledger, state_file: self.folder.path("ledger/scrub.json"), settings: Settings { interval: Duration::from_secs(3600), bytes_per_second: 0 } }
    }

    fn list(&self) -> SidecarList {
        SidecarList { folders: vec![self.folder.path("bin")] }
    }

    fn pass(&self, all: bool) -> Report {
        let report = self.scrubber().run(&self.list(), all, NEVER).unwrap();
        assert_eq!(crate::report(&self.scrubber().state_file).unwrap(), report, "the report is kept");
        assert!(self.ledger.chain.verify(&[]).unwrap().intact);
        report
    }

    /// Gives the outcomes in the ledger, the newest first.
    fn recorded(&self) -> Vec<String> {
        let name = |line: &Line| line.entry["outcome"].as_str().or(line.entry["event"].as_str()).unwrap().to_string();
        self.ledger.chain.read(None, 1000, |_| true).unwrap().lines.iter().map(name).collect()
    }
}

fn outcomes(report: &Report) -> Vec<(Outcome, u64)> {
    report.outcomes.iter().map(|(outcome, count)| (*outcome, *count)).collect()
}

/// Changes one bit of a file, `from_end` bytes before its end.
fn flip_a_bit(path: &Path, from_end: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    let position = bytes.len() - from_end;
    bytes[position] ^= 0b100;
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_flipped_bit_is_found_and_told_with_the_good_copy() {
    let bench = Bench::new("flipped");
    let audio: Vec<u8> = (0..3 * READ_SIZE + 7).map(|position| (position * 31 % 251) as u8).collect();
    let checksum = record_take(&bench.take("take.wav"), asset(1), &audio);
    record_take(&bench.take("copies/take.wav"), asset(1), &audio);
    record_take(&bench.take("other.wav"), asset(2), b"abcdef");
    let report = bench.pass(false);
    assert_eq!((outcomes(&report), report.problems.len()), (vec![(Outcome::Unchanged, 3)], 0));
    assert_eq!(report.run.unwrap().bytes, 2 * audio.len() as u64 + 6);
    flip_a_bit(&bench.take("take.wav"), READ_SIZE);
    assert_eq!(outcomes(&bench.pass(false)), [(Outcome::Unchanged, 3)], "its interval is not over");
    let before = std::fs::read(bench.take("take.wav")).unwrap();
    let report = bench.pass(true);
    assert_eq!(outcomes(&report), [(Outcome::Unchanged, 2), (Outcome::Changed, 1)]);
    let problem = &report.problems[0];
    assert_eq!((&problem.path, &problem.good_copies), (&bench.take("take.wav"), &vec![bench.take("copies/take.wav")]));
    assert_eq!(std::fs::read(bench.take("take.wav")).unwrap(), before, "it repairs nothing");
    let found = bench.ledger.history(asset(1), None, 10).unwrap();
    let line = found.lines.iter().find(|line| line.entry["outcome"] == "changed").unwrap();
    assert_eq!(Some(line.sequence), problem.state.entry);
    assert_eq!((line.entry["audio_sha256"].as_str(), line.entry["place"].as_str()), (Some(checksum.as_str()), Some(problem.place.as_str())));
    assert_ne!(line.entry["found_sha256"], line.entry["audio_sha256"]);
    // The next pass still tells it, and does not write it again.
    let entries = bench.recorded().len();
    let report = bench.pass(false);
    assert_eq!((report.problems.len(), bench.recorded().len()), (1, entries));
}

#[test]
fn a_recording_is_only_read() {
    let bench = Bench::new("only-read");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    let mut permissions = std::fs::metadata(bench.take("take.wav")).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(bench.take("take.wav"), permissions).unwrap();
    let look = || {
        let mut files: Vec<_> = std::fs::read_dir(bench.folder.path("bin")).unwrap().map(|entry| entry.unwrap().path()).collect();
        files.sort();
        files.into_iter().map(|path| (std::fs::read(&path).unwrap(), std::fs::metadata(&path).map(|metadata| (metadata.modified().unwrap(), metadata.permissions())).unwrap(), path)).collect::<Vec<_>>()
    };
    let before = look();
    bench.pass(false);
    bench.pass(true);
    assert_eq!(look(), before);
}

#[test]
fn a_missing_file_is_told_once_in_the_ledger_and_in_each_report() {
    let bench = Bench::new("missing");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    bench.pass(false);
    std::fs::rename(bench.take("take.wav"), bench.folder.path("away.wav")).unwrap();
    for _ in 0..2 {
        let report = bench.pass(false);
        assert_eq!((report.problems[0].state.outcome, bench.recorded()), (Outcome::Missing, vec!["missing".into(), "unchanged".into()]));
    }
    // It comes back: its audio is read again at once.
    std::fs::rename(bench.folder.path("away.wav"), bench.take("take.wav")).unwrap();
    assert_eq!(outcomes(&bench.pass(false)), [(Outcome::Unchanged, 1)]);
    assert_eq!(bench.recorded(), ["unchanged", "missing", "unchanged"]);
}

#[test]
fn a_file_that_goes_with_its_sidecar_is_moved_deleted_or_missing() {
    let bench = Bench::new("gone");
    for (number, name) in ["moved.wav", "deleted.wav", "lost.wav"].into_iter().enumerate() {
        record_take(&bench.take(name), asset(number as u128), &[number as u8; 9]);
    }
    bench.pass(false);
    std::fs::create_dir(bench.take("sub")).unwrap();
    std::fs::rename(bench.take("moved.wav"), bench.take("sub/new name.wav")).unwrap();
    std::fs::rename(sidecar_of(&bench.take("moved.wav")), sidecar_of(&bench.take("sub/new name.wav"))).unwrap();
    for name in ["deleted.wav", "lost.wav"] {
        std::fs::remove_file(bench.take(name)).unwrap();
        std::fs::remove_file(sidecar_of(&bench.take(name))).unwrap();
    }
    bench.ledger.record(&Entry::new(Event::Deleted, asset(1), ActorKind::Person, "test")).unwrap();
    let report = bench.pass(false);
    assert_eq!(outcomes(&report), [(Outcome::Unchanged, 1), (Outcome::Missing, 1)]);
    assert_eq!((&report.problems[0].path, report.run.unwrap().deleted), (&bench.take("lost.wav"), 1));
    assert_eq!(bench.recorded()[..4], ["unchanged", "moved", "missing", "deleted"], "a moved file is read again");
    // It was told: the next pass does not know it any more.
    assert_eq!(outcomes(&bench.pass(false)), [(Outcome::Unchanged, 1)]);
}

/// The Tap took the copy away after a storage tier had another one. A file that goes from another place is still missed.
#[test]
fn a_copy_that_was_taken_away_on_purpose_is_not_missing() {
    let bench = Bench::new("tier");
    for name in ["first.wav", "second.wav"] {
        record_take(&bench.take(name), asset(1), &[1; 9]);
    }
    bench.pass(false);
    for name in ["first.wav", "second.wav"] {
        std::fs::remove_file(bench.take(name)).unwrap();
        std::fs::remove_file(sidecar_of(&bench.take(name))).unwrap();
    }
    let entry = Entry { place: Some(place_of(&bench.take("first.wav"))), code: Some(TAKEN_AWAY.into()), ..Entry::new(Event::Moved, asset(1), ActorKind::Person, "test") };
    bench.ledger.record(&entry).unwrap();
    let report = bench.pass(false);
    assert_eq!((outcomes(&report), &report.problems[0].path), (vec![(Outcome::Missing, 1)], &bench.take("second.wav")));
}

#[test]
fn a_disk_that_is_away_is_told_once_and_not_for_each_file() {
    let bench = Bench::new("away");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    let list = SidecarList { folders: vec![bench.folder.path("bin"), bench.folder.path("never recorded to")] };
    assert_eq!(bench.scrubber().run(&list, false, NEVER).unwrap().run.unwrap().unread, []);
    std::fs::rename(bench.folder.path("bin"), bench.folder.path("unplugged")).unwrap();
    let report = bench.scrubber().run(&list, false, NEVER).unwrap();
    let run = report.run.unwrap();
    assert_eq!((run.unread.len(), &run.unread[0].path, report.problems.len()), (1, &bench.folder.path("bin"), 0));
    assert_eq!(bench.recorded(), ["unchanged"]);
}

/// The ledger keeps an entry for ever: other folders in the settings do not make thousands of recordings missing.
#[test]
fn a_file_outside_the_folders_of_now_is_not_missing() {
    let bench = Bench::new("other-folders");
    for (number, name) in ["stays.wav", "moves.wav"].into_iter().enumerate() {
        record_take(&bench.take(name), asset(number as u128), &[number as u8; 9]);
    }
    bench.pass(false);
    let other = bench.folder.path("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::rename(bench.take("moves.wav"), other.join("moves.wav")).unwrap();
    std::fs::rename(sidecar_of(&bench.take("moves.wav")), sidecar_of(&other.join("moves.wav"))).unwrap();
    bench.scrubber().run(&SidecarList { folders: vec![other] }, false, NEVER).unwrap();
    assert_eq!(bench.recorded(), ["unchanged", "moved", "unchanged", "unchanged"]);
    // Back in the first folders, the file that stayed is still known.
    std::fs::remove_file(bench.take("stays.wav")).unwrap();
    std::fs::remove_file(sidecar_of(&bench.take("stays.wav"))).unwrap();
    bench.pass(false);
    assert_eq!(bench.recorded()[0], "missing");
}

#[test]
fn a_file_of_nothing_but_chunks_is_refused() {
    let folder = Folder::new("chunks");
    let with_chunks = |count: usize| {
        let mut bytes = wave_bytes(Some(asset(1)), None, b"abcdef");
        bytes.extend(b"JUNK\0\0\0\0".repeat(count));
        std::fs::write(folder.path("chunks.wav"), &bytes).unwrap();
        Wave::open(&folder.path("chunks.wav"))
    };
    assert!(with_chunks(1000).is_ok());
    assert!(with_chunks(1025).is_err_and(|error| error.to_string().contains("too many chunks")));
}

#[test]
fn what_cannot_be_read_is_told() {
    let bench = Bench::new("unreadable");
    record_take(&bench.take("no wave.wav"), asset(1), b"abcdef");
    std::fs::write(bench.take("no wave.wav"), "RIFF").unwrap();
    record_take(&bench.take("sidecar.wav"), asset(2), b"abcdef");
    std::fs::write(sidecar_of(&bench.take("sidecar.wav")), "{\"asset\"").unwrap();
    record_take(&bench.take("folder.wav"), asset(3), b"abcdef");
    std::fs::remove_file(bench.take("folder.wav")).unwrap();
    std::fs::create_dir(bench.take("folder.wav")).unwrap();
    let report = bench.pass(false);
    // The damaged sidecar is told, and the file still says who it is.
    assert_eq!(outcomes(&report), [(Outcome::Unchanged, 1), (Outcome::Unreadable, 2)]);
    let unread = report.run.unwrap().unread;
    assert_eq!((unread.len(), &unread[0].path), (1, &sidecar_of(&bench.take("sidecar.wav"))));
    assert!(report.problems.iter().all(|problem| problem.state.message.is_some()));
}

#[cfg(unix)]
#[test]
fn a_file_without_permission_is_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new("permission");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    std::fs::set_permissions(bench.take("take.wav"), PermissionsExt::from_mode(0o000)).unwrap();
    // The superuser reads anything.
    if std::fs::File::open(bench.take("take.wav")).is_err() {
        assert_eq!(outcomes(&bench.pass(false)), [(Outcome::Unreadable, 1)]);
    }
}

#[test]
fn a_recording_that_is_not_closed_is_left_in_peace() {
    let bench = Bench::new("growing");
    std::fs::create_dir(bench.folder.path("bin")).unwrap();
    std::fs::write(bench.take("take.wav"), wave_bytes(Some(asset(1)), None, b"abc")).unwrap();
    write_sidecar(&bench.take("take.wav"), json!({"uuid": asset(1).to_string(), "audio_sha256": null}));
    std::fs::write(bench.take("theirs.wav"), wave_bytes(None, None, b"abc")).unwrap();
    for _ in 0..2 {
        let report = bench.pass(false);
        assert_eq!((outcomes(&report), report.run.unwrap().bytes), (vec![(Outcome::NotSealed, 1), (Outcome::WithoutIdentity, 1)], 0));
        assert_eq!(bench.recorded(), ["not_sealed"], "told once, and nothing for a file with no UUID");
    }
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    assert_eq!(outcomes(&bench.pass(false)), [(Outcome::Unchanged, 1), (Outcome::WithoutIdentity, 1)]);
}

#[test]
fn records_that_were_changed_together_with_the_audio_do_not_agree_with_the_scrubber() {
    let bench = Bench::new("records");
    let first = record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    bench.pass(false);
    // The audio, the header and the sidecar are all of another take now. Only the scrubber knows better.
    record_take(&bench.take("take.wav"), asset(1), b"ABCDEF");
    let report = bench.pass(true);
    assert_eq!((report.problems[0].state.outcome, report.problems[0].state.audio_sha256.as_ref()), (Outcome::RecordsDiffer, Some(&first)));
    // The sidecar alone.
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    write_sidecar(&bench.take("take.wav"), json!({"uuid": asset(1).to_string(), "audio_sha256": line::hash_of(b"other")}));
    assert_eq!(bench.pass(true).problems[0].state.outcome, Outcome::RecordsDiffer);
    // Another recording at the place of this one.
    std::fs::write(bench.take("take.wav"), wave_bytes(Some(asset(5)), None, b"abcdef")).unwrap();
    assert_eq!(bench.pass(true).problems[0].state.outcome, Outcome::Replaced);
    assert_eq!(bench.ledger.history(asset(1), None, 1).unwrap().lines[0].entry["related"], asset(5).to_string());
}

#[test]
fn a_pass_that_was_stopped_goes_on_where_it_was() {
    let bench = Bench::new("resume");
    for number in 0..6 {
        record_take(&bench.take(&format!("take {number}.wav")), asset(number), &vec![number as u8; 2 * READ_SIZE]);
    }
    let asked = Cell::new(0);
    // In the middle of the third file: each file asks once before it and once for each of its two reads.
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() == 8
    };
    let run = bench.scrubber().run(&bench.list(), true, &stop).unwrap().run.unwrap();
    assert_eq!((run.number, run.looked_at, run.finished, bench.recorded().len()), (1, 2, None, 2));
    let run = bench.pass(false).run.unwrap();
    assert_eq!((run.number, run.looked_at, run.resumed, run.all), (1, 6, 1, true));
    assert!(run.finished.is_some());
    let mut read: Vec<Value> = bench.ledger.chain.read(None, 99, |_| true).unwrap().lines.into_iter().map(|line| line.entry["asset"].clone()).collect();
    read.sort_by_key(Value::to_string);
    read.dedup();
    assert_eq!((read.len(), bench.recorded().len()), (6, 6), "each file once");
    assert_eq!(bench.pass(false).run.unwrap().number, 2);
}

#[test]
fn the_file_that_was_read_longest_ago_comes_first() {
    let bench = Bench::new("order");
    for number in 0..3 {
        record_take(&bench.take(&format!("{number}.wav")), asset(number), b"abcdef");
    }
    bench.pass(false);
    let state_file = bench.scrubber().state_file;
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
    for (name, read_at) in [("0.wav", 300), ("1.wav", 100), ("2.wav", 200)] {
        state["files"][bench.take(name).to_str().unwrap()]["audio_read_at"] = json!(read_at);
    }
    std::fs::write(&state_file, state.to_string()).unwrap();
    bench.pass(false);
    let order: Vec<Value> = bench.ledger.chain.read(None, 3, |_| true).unwrap().lines.iter().rev().map(|line| line.entry["asset"].clone()).collect();
    assert_eq!(order, [json!(asset(1)), json!(asset(2)), json!(asset(0))]);
}

#[test]
fn a_ledger_that_cannot_be_written_stops_the_pass_and_tells_the_result() {
    let bench = Bench::new("no-ledger");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    flip_a_bit(&bench.take("take.wav"), 1);
    // A folder in the place of the file: no write can succeed, for the superuser neither.
    std::fs::create_dir_all(segment(&bench.ledger, 1)).unwrap();
    let error = bench.scrubber().run(&bench.list(), false, NEVER).unwrap_err().to_string();
    assert!(error.contains("take.wav is Changed"), "{error}");
    std::fs::remove_dir(segment(&bench.ledger, 1)).unwrap();
    let report = bench.pass(false);
    assert_eq!((report.problems.len(), report.run.unwrap().resumed), (1, 1));
}

#[test]
fn a_damaged_memory_is_told_and_kept() {
    let bench = Bench::new("memory");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    bench.pass(false);
    let state_file = bench.scrubber().state_file;
    std::fs::write(&state_file, "{").unwrap();
    assert!(bench.scrubber().run(&bench.list(), false, NEVER).unwrap_err().to_string().contains("damaged"));
    assert_eq!(std::fs::read_to_string(&state_file).unwrap(), "{");
}

#[test]
fn only_one_scrubber_runs() {
    let bench = Bench::new("one");
    record_take(&bench.take("take.wav"), asset(1), b"abcdef");
    let second = Cell::new(None);
    let stop = || {
        second.set(Some(bench.scrubber().run(&bench.list(), false, NEVER)));
        false
    };
    bench.scrubber().run(&bench.list(), false, &stop).unwrap();
    assert!(matches!(second.take(), Some(Err(Error::Busy(_)))));
}

#[test]
fn the_reading_is_held_back_and_stops_at_once() {
    let bench = Bench::new("pace");
    record_take(&bench.take("take.wav"), asset(1), &vec![1; 2 * READ_SIZE]);
    let scrubber = Scrubber { settings: Settings { bytes_per_second: 8 * READ_SIZE as u64, ..bench.scrubber().settings }, ..bench.scrubber() };
    let started = Instant::now();
    scrubber.run(&bench.list(), true, NEVER).unwrap();
    assert!(started.elapsed() >= Duration::from_millis(250));
    let slow = Scrubber { settings: Settings { bytes_per_second: 1, ..bench.scrubber().settings }, ..bench.scrubber() };
    let started = Instant::now();
    let stop = || started.elapsed() > Duration::from_millis(200);
    assert_eq!(slow.run(&bench.list(), true, &stop).unwrap().run.unwrap().finished, None);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn a_large_wave_file_keeps_its_size_in_its_own_chunk() {
    let folder = Folder::new("large");
    let mut bytes = wave_bytes(Some(asset(1)), None, b"abcdef!!!");
    bytes[..4].copy_from_slice(b"RF64");
    let size_at = bytes.len() - 13;
    bytes[size_at..size_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut sizes = b"ds64\x1c\0\0\0".to_vec();
    sizes.extend([0u8; 8]);
    sizes.extend(6u64.to_le_bytes());
    sizes.extend([0u8; 12]);
    bytes.splice(12..12, sizes);
    std::fs::write(folder.path("large.wav"), &bytes).unwrap();
    let mut wave = Wave::open(&folder.path("large.wav")).unwrap();
    assert_eq!((wave.asset, wave.checksum(|_| true).unwrap()), (Some(asset(1)), Some(line::hash_of(b"abcdef"))));
}

#[test]
fn the_lowest_priority_can_be_taken() {
    // On a thread of its own: it cannot be given back.
    std::thread::spawn(|| {
        take_lowest_priority().unwrap();
        #[cfg(target_os = "linux")]
        {
            assert_eq!(unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }, 19);
            assert_eq!(unsafe { libc::syscall(libc::SYS_ioprio_get, 1, 0) } >> 13, 3);
        }
    })
    .join()
    .unwrap();
    #[cfg(target_os = "linux")]
    assert_ne!(unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }, 19, "the other threads keep theirs");
}
