// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread that writes the as-run log. The players never wait for it: they put notes into the queue of `wbs_as_run`.
//!
//! A note is written at once, also while the checksum of a file is read; the checksum follows as an entry of its own. What
//! found no room in the queue is counted there, and written here as an entry.

use crate::entry::{Entry, EventKind, Identity};
use crate::identity::{checksum, look, KnownFile, Look};
use serde_json::json;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use uuid::Uuid;
use wbs_as_run::{Event, Note};
use wbs_asset_ledger::Chain;

/// How long the players have to tell the end of what they play when the Tap stops: a few of their passes.
const LAST_PASSES: Duration = Duration::from_millis(150);
/// The most checksums that are kept, so that a file played again is not read again.
const MOST_KEPT: usize = 4096;

/// How fast the writer works.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// How long it sleeps when there is nothing to do.
    pub rest: Duration,
    /// The most that it reads from the files for checksums in one second. The owner has not confirmed the default.
    pub bytes_per_second: u64,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace { rest: Duration::from_millis(100), bytes_per_second: 20_000_000 }
    }
}

/// Gives the folder of the as-run log of this Tap.
pub fn folder() -> PathBuf {
    wbs_log::log_path().with_file_name("as-run-log")
}

/// Starts the writer of this program, once. A dry run (the tests of the host) has none.
pub fn start() {
    let Some(receiver) = Some(()).filter(|()| !wbs_common::dry_run()).and_then(|()| wbs_as_run::attach()) else { return };
    // The exit waits until the ends are written.
    let hold = wbs_common::exit_hold::hold_exit();
    wbs_common::spawn_named("as-run-log", move || {
        write_until(receiver, &Chain::new(&folder()), Pace::default(), wbs_common::is_shutting_down);
        drop(hold);
    });
}

/// Writes the notes of `receiver` into `chain` until `is_over`, and then the ends of what still plays.
pub fn write_until(receiver: Receiver<Note>, chain: &Chain, pace: Pace, is_over: impl Fn() -> bool) {
    let mut writer = Writer { receiver, chain, airings: HashMap::new(), waiting: VecDeque::new(), kept: Vec::new(), lost: 0 };
    while !is_over() {
        let is_busy = writer.take_notes() | writer.read_one_file(pace, &is_over);
        if !is_busy {
            std::thread::sleep(pace.rest);
        }
    }
    wbs_as_run::ask_to_stop();
    let end = Instant::now() + LAST_PASSES;
    while Instant::now() < end {
        writer.take_notes();
        std::thread::sleep(Duration::from_millis(5));
    }
    writer.take_notes();
}

struct Writer<'log> {
    receiver: Receiver<Note>,
    chain: &'log Chain,
    /// What is on air: the number of the player's note, and what was written of it.
    airings: HashMap<u64, (Uuid, Identity)>,
    /// The files whose checksum is not read yet, each with the airings that wait for it.
    waiting: VecDeque<(KnownFile, Vec<Uuid>)>,
    /// The checksums that were read, the oldest first.
    kept: Vec<(KnownFile, Identity)>,
    /// The lost notes that are written.
    lost: u64,
}

impl Writer<'_> {
    fn append(&self, entry: &Entry) {
        // The chain counts what it could not write, and its next line tells it.
        if let Err(error) = self.chain.append(&json!(entry)) {
            wbs_log::warn("as-run", &format!("an entry was not written: {error}"));
        }
    }

    /// Writes every note that is in the queue. Gives whether there was one.
    fn take_notes(&mut self) -> bool {
        let mut is_any = false;
        while let Ok(note) = self.receiver.try_recv() {
            is_any = true;
            self.write(&note);
        }
        let lost = wbs_as_run::lost();
        if lost > self.lost {
            wbs_log::warn("as-run", &format!("{} notes of the players were lost: the queue was full", lost - self.lost));
            self.append(&Entry { notes: Some(lost - self.lost), ..Entry::empty(EventKind::Lost) });
            self.lost = lost;
        }
        is_any
    }

    fn write(&mut self, note: &Note) {
        let is_over = note.event != Event::Started;
        let (airing, identity) = match self.airings.remove(&note.airing) {
            Some(known) => known,
            // A start, a failure, or an end whose start was lost.
            None => {
                let airing = Uuid::now_v7();
                (airing, self.identify(note, airing))
            }
        };
        self.append(&Entry::of(note, airing, identity.clone()));
        if !is_over {
            self.airings.insert(note.airing, (airing, identity));
        }
    }

    /// Gives what is known of the file now. When only its checksum can tell, the airing waits for it.
    fn identify(&mut self, note: &Note, airing: Uuid) -> Identity {
        let file = match look(note, wbs_as_run::folder_of(note.player)) {
            Look::Known(identity) => return identity,
            Look::NeedsChecksum(file) => file,
        };
        if let Some((_, identity)) = self.kept.iter().find(|(known, _)| *known == file) {
            return identity.clone();
        }
        match self.waiting.iter_mut().find(|(known, _)| *known == file) {
            Some((_, airings)) => airings.push(airing),
            None => self.waiting.push_back((file, vec![airing])),
        }
        Identity::default()
    }

    /// Reads the file that waits the longest, and writes its checksum for each airing of it. The notes are written meanwhile.
    fn read_one_file(&mut self, pace: Pace, is_over: &impl Fn() -> bool) -> bool {
        // It stays in the list: another airing of it can join while it is read.
        let Some((file, _)) = self.waiting.front().cloned() else { return false };
        let identity = checksum(&file, |bytes| {
            self.take_notes();
            std::thread::sleep(Duration::from_secs_f64(bytes as f64 / pace.bytes_per_second.max(1) as f64));
            !is_over()
        });
        let Some((_, airings)) = self.waiting.pop_front() else { return true };
        let Some(identity) = identity else { return true };
        for airing in airings {
            self.append(&Entry { airing: Some(airing), identity: identity.clone(), ..Entry::empty(EventKind::Identified) });
            // The entry of its end says it too.
            if let Some((_, known)) = self.airings.values_mut().find(|(known, _)| *known == airing) {
                *known = identity.clone();
            }
        }
        if self.kept.len() == MOST_KEPT {
            self.kept.remove(0);
        }
        self.kept.push((file, identity));
        true
    }
}
