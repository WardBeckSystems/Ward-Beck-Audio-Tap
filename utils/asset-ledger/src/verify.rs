// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Checks the whole chain: each line against its own hash, against the line before it, and against the places that were noted
//! elsewhere.
//!
//! What it cannot find alone: lines taken from the end, and a ledger that somebody wrote again from a line on with new
//! hashes. A noted place (`Head`) finds both, up to that place.

use crate::chain::{Chain, Head, Segment};
use crate::error::Result;
use crate::line::{Interruption, Line, NOTHING_BEFORE};
use serde::Serialize;

/// The most problems that are described. All are counted.
const MOST_PROBLEMS: usize = 200;

/// What is wrong at a place in the ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    /// The bytes of a line are not what was written, or were never an entry.
    Altered,
    /// Lines are missing before this one.
    Removed,
    /// A line stands where it was not written: added, moved or repeated.
    OutOfPlace,
    /// The line has the right number, and names another line before it.
    BrokenLink,
    /// The line that was noted elsewhere has another hash now: the ledger was written again.
    NotAsNoted,
    /// The line that was noted elsewhere is not there: the end was removed.
    NotedMissing,
}

/// One thing that is wrong.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub kind: ProblemKind,
    /// The name of the file and the line in it, from 1. None: it is about the whole ledger.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub message: String,
}

/// What the check of the whole ledger found.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Verification {
    /// True: no problem. An interruption is not one.
    pub intact: bool,
    pub entries: u64,
    pub files: u64,
    pub head: Option<Head>,
    pub problem_count: u64,
    /// The first ones.
    pub problems: Vec<Problem>,
    /// The writes that a crash or a full disk cut short, and that the next line tells.
    pub interruptions: u64,
    /// The bytes at the end that a crash left, which no line tells yet.
    pub unfinished_bytes: u64,
    /// The entries that a program could not write, as the later lines tell.
    pub missed: u64,
    /// The noted places that agree.
    pub notes_agreed: u64,
}

/// The bytes since the last good line that are not a good line.
#[derive(Default)]
struct Loose {
    bytes: Vec<u8>,
    /// The lines in them: the place of each, and whether it was a whole line once.
    lines: Vec<(u64, bool)>,
}

/// The walk along the chain.
struct Walk<'notes> {
    outcome: Verification,
    notes: &'notes [Head],
    agreed: Vec<bool>,
    /// The last good line. None: none yet.
    last: Option<Head>,
    /// A line with a number that `last` has too: one of the two was added, and the next line tells which.
    rival: Option<Head>,
    loose: Loose,
    file: String,
    line: u64,
}

impl Walk<'_> {
    fn problem(&mut self, kind: ProblemKind, message: String) {
        self.problem_at(kind, Some(self.line), message);
    }

    fn problem_at(&mut self, kind: ProblemKind, line: Option<u64>, message: String) {
        self.outcome.problem_count += 1;
        if self.outcome.problems.len() < MOST_PROBLEMS {
            self.outcome.problems.push(Problem { kind, file: line.map(|_| self.file.clone()), line, message });
        }
    }

    /// Walks along one file.
    fn segment(&mut self, segment: &Segment, is_newest: bool) -> Result<()> {
        self.file = segment.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.line = 0;
        for piece in segment.read_from(0)?.split_inclusive(|byte| *byte == b'\n') {
            self.line += 1;
            let content = piece.strip_suffix(b"\n").unwrap_or(piece);
            match Line::read(content) {
                Some(line) => self.good_line(&line),
                None => {
                    self.loose.bytes.extend_from_slice(piece);
                    self.loose.lines.push((self.line, Line::was_whole(content)));
                }
            }
        }
        let loose = std::mem::take(&mut self.loose);
        let torn = loose.lines.iter().all(|(_, whole)| !whole);
        if is_newest && torn {
            self.outcome.unfinished_bytes = loose.bytes.len() as u64;
        } else {
            self.altered(&loose, false);
        }
        Ok(())
    }

    /// Tells each line in `loose` as altered; with `torn_is_told` only those that were whole once.
    fn altered(&mut self, loose: &Loose, torn_is_told: bool) {
        for (line, whole) in &loose.lines {
            if *whole || !torn_is_told {
                self.problem_at(ProblemKind::Altered, Some(*line), "the line is not as it was written".into());
            }
        }
    }

    fn good_line(&mut self, line: &Line) {
        let loose = std::mem::take(&mut self.loose);
        let left = (!loose.bytes.is_empty()).then(|| Interruption::of(&loose.bytes));
        let told = line.interruption.is_some() && line.interruption == left;
        self.altered(&loose, told);
        if told {
            self.outcome.interruptions += 1;
        } else if line.interruption.is_some() {
            self.problem(ProblemKind::Altered, "what an interruption left before this line was changed or removed".into());
        }
        self.link(line, loose.lines.len() as u64);
        self.outcome.entries += 1;
        self.outcome.missed += line.missed.as_ref().map_or(0, |missed| missed.count);
        self.compare_notes(line);
    }

    /// Compares the number and the link of a line with the line before it. `damaged`: the bad lines between the two.
    fn link(&mut self, line: &Line, damaged: u64) {
        let before = self.last.as_ref().map_or(0, |last| last.sequence);
        let before_hash = self.last.as_ref().map_or(NOTHING_BEFORE, |last| &last.hash);
        let follows_rival = self.rival.as_ref().is_some_and(|rival| line.sequence == rival.sequence + 1 && line.previous == rival.hash);
        if line.sequence <= before {
            self.problem(ProblemKind::OutOfPlace, format!("entry {} stands after entry {before}: it, or one before it, was added, moved or repeated", line.sequence));
            if line.sequence == before {
                self.rival = Some(Head::of(line));
            }
            return;
        }
        if line.sequence == before + 1 {
            if line.previous != before_hash && !follows_rival {
                self.problem(ProblemKind::BrokenLink, format!("entry {} does not follow entry {before} that stands before it", line.sequence));
            }
        } else if line.sequence != before + 1 + damaged {
            // A damaged line is told as altered already, and its number is not known.
            self.problem(ProblemKind::Removed, format!("the entries {} to {} are not here", before + 1, line.sequence - 1));
        }
        self.last = Some(Head::of(line));
        self.rival = None;
    }

    fn compare_notes(&mut self, line: &Line) {
        for (position, note) in self.notes.iter().enumerate() {
            if note.sequence == line.sequence && note.hash == line.hash {
                self.agreed[position] = true;
            }
        }
    }

    /// Ends the walk: each noted place must have been met.
    fn finish(mut self) -> Verification {
        let end = self.last.as_ref().map_or(0, |last| last.sequence);
        for (note, agreed) in self.notes.iter().zip(std::mem::take(&mut self.agreed)) {
            if agreed {
                self.outcome.notes_agreed += 1;
            } else if note.sequence > end {
                self.problem_at(ProblemKind::NotedMissing, None, format!("entry {} was noted at {}, and the ledger ends at entry {end}", note.sequence, note.time));
            } else {
                self.problem_at(ProblemKind::NotAsNoted, None, format!("entry {} is not the one that was noted at {}", note.sequence, note.time));
            }
        }
        self.outcome.head = self.last;
        self.outcome.intact = self.outcome.problem_count == 0;
        self.outcome
    }
}

impl Chain {
    /// Checks every line of the ledger, and the places that were noted elsewhere. It reads all files; writers go on.
    pub fn verify(&self, notes: &[Head]) -> Result<Verification> {
        let segments = self.snapshot()?;
        let mut walk = Walk {
            outcome: Verification { files: segments.len() as u64, ..Verification::default() },
            notes,
            agreed: vec![false; notes.len()],
            last: None,
            rival: None,
            loose: Loose::default(),
            file: String::new(),
            line: 0,
        };
        for (position, segment) in segments.iter().enumerate() {
            walk.segment(segment, position + 1 == segments.len())?;
        }
        Ok(walk.finish())
    }
}
