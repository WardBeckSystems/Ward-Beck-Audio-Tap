// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Full disks, disks that go away, wrong bytes, and two at once.

use super::*;
use crate::shelf::{FolderShelf, Original};
use std::io::{ErrorKind, Read};
use wbs_asset_catalogue::Result;

/// A folder that is full after some bytes, or that keeps a wrong byte.
struct Faulty {
    shelf: FolderShelf,
    most_bytes: Option<u64>,
    is_wrong: bool,
}

impl Shelf for Faulty {
    fn check_connected(&self) -> Result<()> {
        self.shelf.check_connected()
    }
    fn check_room(&self, bytes: u64) -> Result<()> {
        self.shelf.check_room(bytes)
    }
    fn begin(&self, work: &str) -> Result<()> {
        self.shelf.begin(work)
    }
    fn put(&self, work: &str, name: &str, content: &mut dyn Read, original: Original) -> Result<()> {
        let most = self.most_bytes.unwrap_or(u64::MAX);
        self.shelf.put(work, name, &mut content.take(most), original)?;
        if self.most_bytes.is_some() && content.read(&mut [0]).unwrap() > 0 {
            return Err(Error::Storage(std::io::Error::from(ErrorKind::StorageFull).to_string()));
        }
        Ok(())
    }
    fn read_back(&self, work: &str, name: &str) -> Result<Box<dyn Read>> {
        let mut bytes = Vec::new();
        self.shelf.read_back(work, name)?.read_to_end(&mut bytes).unwrap();
        if self.is_wrong {
            *bytes.last_mut().unwrap() ^= 1;
        }
        Ok(Box::new(std::io::Cursor::new(bytes)))
    }
    fn finish(&self, work: &str, set: &str) -> Result<bool> {
        self.shelf.finish(work, set)
    }
    fn discard(&self, work: &str) {
        self.shelf.discard(work);
    }
    fn names(&self, set: &str) -> Result<Option<Vec<String>>> {
        self.shelf.names(set)
    }
    fn read(&self, set: &str, name: &str) -> Result<Box<dyn Read>> {
        self.shelf.read(set, name)
    }
    fn path_of(&self, set: &str, name: &str) -> PathBuf {
        self.shelf.path_of(set, name)
    }
}

/// Checks that nothing came of the move and that the old copy is as it was; then does it again without the fault.
fn check_nothing_came_of_it(bench: &Bench, tier: &StorageTier, old: &Path, moved: &Moved) {
    check_whole(old, REAL);
    assert_eq!((bench.places(REAL_ASSET), names_in(old.parent().unwrap())), (vec![old.to_path_buf()], FILES.map(String::from).to_vec()));
    assert!(!tier.folder.join(REAL_ASSET).exists());
    bench.store().retry_storage_move(&moved.storage_move.identifier).unwrap();
    let again = bench.run().unwrap();
    assert_eq!((again.storage_move.state, again.removed.len()), (MoveState::Done, 4), "{again:?}");
    check_whole(&tier.folder.join(REAL_ASSET).join("take.wav"), REAL);
    bench.check_nothing_left(tier);
}

fn bench() -> (Bench, StorageTier, PathBuf) {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    bench.store().set_takes_old_away(true).unwrap();
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    (bench, cold, old)
}

#[test]
fn a_disk_that_gets_full_and_one_that_keeps_a_wrong_byte() {
    for (most_bytes, is_wrong, reason) in [(Some(10_000), false, "no storage space"), (None, true, "is not the same")] {
        let (bench, cold, old) = bench();
        bench.store().queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap();
        let faulty = |tier: &StorageTier| Box::new(Faulty { shelf: FolderShelf::of(tier), most_bytes, is_wrong }) as Box<dyn Shelf>;
        let moved = bench.run_with(&free, &faulty, &|_| {}).unwrap();
        assert!(failure(&moved, MoveState::Failed).contains(reason), "{moved:?}");
        check_nothing_came_of_it(&bench, &cold, &old, &moved);
    }
}

#[test]
fn a_tier_that_is_fuller_than_it_may_be_takes_nothing() {
    let (bench, mut cold, old) = bench();
    let set_limit = |cold: &mut StorageTier, percent| {
        cold.most_full_percent = percent;
        bench.store().set_storage_tier(cold).unwrap();
    };
    // Every disk that these tests run on has more than that on it, or is empty and takes the files.
    set_limit(&mut cold, Some(1));
    let room = FolderShelf::of(&cold).room().unwrap();
    if (room.bytes - room.free) * 100 > room.bytes {
        let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
        assert!(failure(&moved, MoveState::Failed).contains("more than 1 % full"));
        set_limit(&mut cold, None);
        check_nothing_came_of_it(&bench, &cold, &old, &moved);
    }
}

/// The disk goes away at each moment before the catalogue has the copy.
#[test]
fn a_tier_that_disappears_in_the_middle() {
    let mut stopped_at = Vec::new();
    for moment in 0..40 {
        let (bench, cold, old) = bench();
        let elsewhere = bench.folder.join("elsewhere");
        let count = std::cell::Cell::new(0);
        let disconnect = |step: Step| {
            if count.get() == moment && step != Step::Kept && !elsewhere.exists() && bench.places(REAL_ASSET).len() == 1 {
                std::fs::rename(&cold.folder, &elsewhere).unwrap();
                // The empty mount point.
                std::fs::create_dir(&cold.folder).unwrap();
                stopped_at.push(step);
            }
            count.set(count.get() + 1);
        };
        let disconnect = std::cell::RefCell::new(disconnect);
        bench.store().queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap();
        let moved = bench.run_with(&free, &shelf_of, &|step| (disconnect.borrow_mut())(step)).unwrap();
        if !elsewhere.exists() {
            assert_eq!(moved.removed.len(), 4);
            break;
        }
        failure(&moved, MoveState::Failed);
        assert_eq!(names_in(&cold.folder), [""; 0], "nothing is written into the empty mount point");
        std::fs::remove_dir(&cold.folder).unwrap();
        std::fs::rename(&elsewhere, &cold.folder).unwrap();
        // A set that had its name already is found, and not copied again.
        bench.store().retry_storage_move(&moved.storage_move.identifier).unwrap();
        let again = bench.run().unwrap();
        assert_eq!((again.storage_move.state, again.removed.len(), old.exists()), (MoveState::Done, 4, false), "{moment}: {again:?}");
        check_whole(&cold.folder.join(REAL_ASSET).join("take.wav"), REAL);
        assert_eq!(names_in(&cold.folder), [".wbs-storage-tier.json", REAL_ASSET]);
    }
    for step in [Step::Begun, Step::FileCopied, Step::FileChecked, Step::Placed] {
        assert!(stopped_at.contains(&step), "{step:?} of {stopped_at:?}");
    }
}

#[test]
fn two_programs_with_one_catalogue_do_each_move_once() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    bench.store().set_takes_old_away(true).unwrap();
    let assets: Vec<String> = (0..6).map(|number| format!("00000526-5fe8-7b40-b40a-7f6a0016d4{number:02}")).collect();
    for asset in &assets {
        bench.record(&format!("{asset}.wav"), asset, &recording(asset, &[3; 300]));
        bench.store().queue_storage_move(asset, "cold", Purpose::Request).unwrap();
    }
    assert!(reason(bench.store().queue_storage_move(&assets[0], "cold", Purpose::Request)).contains("waits or runs already"));
    let work = || {
        let mut done = 0;
        while bench.store().next_storage_move().unwrap().is_some() {
            match bench.run() {
                Some(moved) => { assert_eq!((moved.storage_move.state, moved.removed.len()), (MoveState::Done, 4), "{moved:?}"); done += 1 }
                None => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        done
    };
    let total: usize = std::thread::scope(|scope| [scope.spawn(work), scope.spawn(work)].map(|thread| thread.join().unwrap()).iter().sum());
    assert_eq!(total, 6);
    assets.iter().for_each(|asset| check_whole(&cold.folder.join(asset).join(format!("{asset}.wav")), &recording(asset, &[3; 300])));
}

/// Two computers with a catalogue each, one network folder, and the same asset, many times: each round is another race.
#[test]
fn two_catalogues_and_one_tier() {
    (0..30).for_each(|_| race_of_two_catalogues());
}

fn race_of_two_catalogues() {
    let (first, second) = (Bench::new(), Bench::new());
    let cold = first.tier("cold", Speed::Cold);
    second.store().set_storage_tier(&cold).unwrap();
    for bench in [&first, &second] {
        bench.record("take.wav", REAL_ASSET, REAL);
    }
    let start = std::sync::Barrier::new(2);
    let work = |bench: &Bench| {
        start.wait();
        bench.go(REAL_ASSET, "cold", Purpose::Request)
    };
    let moved = std::thread::scope(|scope| [scope.spawn(|| work(&first)), scope.spawn(|| work(&second))].map(|thread| thread.join().unwrap()));
    for moved in moved {
        assert_eq!(moved.storage_move.message, None);
        assert_eq!((moved.storage_move.state, moved.storage_move.to), (MoveState::Done, cold.folder.join(REAL_ASSET).join("take.wav").to_str().map(String::from)));
    }
    assert_eq!(names_in(&cold.folder.join(REAL_ASSET)), FILES);
}

#[test]
fn a_cancelled_move_leaves_nothing_and_a_kept_one_cannot_be_cancelled() {
    let (bench, cold, old) = bench();
    let identifier = bench.store().queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap().identifier;
    let cancel_at = |moment: Step| {
        let result = std::cell::RefCell::new(None);
        let watch = |step: Step| if step == moment { result.borrow_mut().get_or_insert_with(|| bench.store().cancel_storage_move(&identifier)); };
        let moved = bench.run_with(&free, &shelf_of, &watch).unwrap();
        (moved, result.into_inner().unwrap())
    };
    let (moved, cancelled) = cancel_at(Step::FileChecked);
    assert_eq!((moved.storage_move.state, cancelled.is_ok()), (MoveState::Cancelled, true));
    // The set can have its place in the tier already. It is whole, and the next move finds it.
    assert_eq!((bench.places(REAL_ASSET), old.exists()), (vec![old.clone()], true));
    bench.check_nothing_left(&cold);
    bench.store().retry_storage_move(&identifier).unwrap();
    let (moved, cancelled) = cancel_at(Step::Kept);
    assert_eq!((moved.storage_move.state, reason(cancelled).as_str()), (MoveState::Done, "the move is copied"));
}
