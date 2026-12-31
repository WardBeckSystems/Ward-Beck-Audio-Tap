// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The edits of the review notes (WardBeckSystems/WBSps.ca-Site-building-tools#157). A review note is a line of timed text
//! (types/text_lines.rs) with the type `review note`; follow.rs reads the notes along the lineage.
//!
//! - **Nothing comes twice.** The program of the writer gives each note and each answer an identifier. One that is there already is
//!   not added again, so a page can send it again when it did not hear the answer.
//! - **Nobody overwrites anybody.** An answer is only added, so two people can answer together. A change of the text or of the state
//!   names the revision of the note that its writer read, and is a conflict when the note has changed since. An answer changes the
//!   note too: nobody closes a note over an answer that they did not see.
//! - **A legal hold leaves room for notes** (WardBeckSystems/WBSps.ca-Site-building-tools#153). A new note and a new answer are only
//!   added, so they stay possible on a held recording. A change of the text or of the state of a note is refused while the hold is on.

use crate::entry::{Entry, EntryRow};
use crate::error::{refused, Error, Result};
use crate::follow::{declared_rate, own_notes, queue_descendants};
use crate::history::{self, Change};
use crate::store::{add, changed, check_edit, check_edit_of_held, check_tiers, data_type_of, uuid_of, Edit, Store, NOW};
use crate::types::text_lines::{Answer, State, TextLine, REVIEW_NOTE};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most notes of one asset. Why: every reader gets all of them.
const MOST_NOTES: usize = 10_000;

/// A change of a note. What is not given stays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteChange {
    pub text: Option<String>,
    pub state: Option<State>,
}

/// One note of an asset, with its number and its revision.
type Kept = (i64, i64, TextLine);

fn find(transaction: &Transaction, uuid: &str, identifier: &str) -> Result<Option<Kept>> {
    Ok(own_notes(transaction, uuid)?.into_iter().find(|(_, _, note)| note.identifier.as_deref() == Some(identifier)))
}

/// Gives a note as an edit answers it. `is_known`: the edit was there before, and nothing is changed.
fn answer(uuid: &str, (entry, revision, note): &Kept, is_known: bool) -> Value {
    json!({"asset": uuid, "entry_id": entry, "revision": revision, "note": note, "known": is_known})
}

fn moment_now(transaction: &Transaction) -> Result<String> {
    Ok(transaction.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", [], |row| row.get(0))?)
}

/// Writes the note again under its number, and records it as each other edit is recorded. The source of the entry stays: it is who wrote the note.
fn write_again(transaction: &Transaction, uuid: &str, (entry, _, before): &Kept, note: &TextLine, edit: &Edit) -> Result<()> {
    note.check().map_err(Error::Refused)?;
    let (entry, data_type, old, new) = (*entry, data_type_of(TextLine::NAME)?, json!(before), json!(note));
    let tiers = check_tiers(data_type, Some(&old), Some(&new), edit)?;
    for table in ["text_line_answer", "text_line", "party", "entry_text", "entry_term", "search_line"] {
        transaction.execute(&format!("DELETE FROM {table} WHERE entry_id = ?1"), [entry])?;
    }
    note.save(&EntryRow { connection: transaction, entry })?;
    for line in note.search_lines() {
        transaction.execute("INSERT INTO search_line (entry_id, language, content) VALUES (?1, ?2, ?3)", (entry, line.language, line.text))?;
    }
    transaction.execute(&format!("UPDATE entry SET changed_at = {NOW} WHERE entry_id = ?1"), [entry])?;
    history::record(transaction, &Change { uuid, entry, data_type, tiers: &tiers, old: Some(&old), new: Some(&new) }, edit)?;
    changed(transaction, uuid)
}

impl Store {
    /// Does `work` on the note `identifier` and gives the note after it. `work` gives the changed note, or None when nothing is new.
    /// `only_adds`: the work adds an answer and changes nothing else, so a legal hold does not stop it.
    fn edit_note(&self, uuid: &str, identifier: &str, edit: &Edit, only_adds: bool, work: impl FnOnce(&Transaction, i64, TextLine) -> Result<Option<TextLine>>) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        self.write(|transaction| {
            let check = if only_adds { check_edit_of_held } else { check_edit };
            check(transaction, &uuid, data_type_of(TextLine::NAME)?, edit)?;
            let kept = find(transaction, &uuid, identifier)?.ok_or_else(|| Error::NotFound(format!("{identifier}: {uuid} has no such note")))?;
            let Some(note) = work(transaction, kept.1, kept.2.clone())? else { return Ok(answer(&uuid, &kept, true)) };
            write_again(transaction, &uuid, &kept, &note, edit)?;
            queue_descendants(transaction, &uuid)?;
            let after = find(transaction, &uuid, identifier)?.ok_or_else(|| Error::Storage(format!("{identifier}: the note is gone")))?;
            let mut given = answer(&uuid, &after, false);
            // The writer sees that nothing came between, so an edit that they made after this one still holds.
            given["revision_before"] = json!(kept.1);
            Ok(given)
        })
    }

    /// Adds a review note to an asset: a line of timed text with an identifier. Its type is set here, its state is open and its time
    /// is now when it does not say them. A note with an identifier that is there already is not added again.
    ///
    /// Its position counts in the sample rate of the asset. Another rate is refused when that of the asset is known.
    pub fn add_note(&self, uuid: &str, note: &Value, edit: &Edit) -> Result<Value> {
        let uuid = uuid_of(uuid)?;
        let mut fields = note.clone();
        let Some(object) = fields.as_object_mut() else { return refused("note is an object") };
        object.entry("type").or_insert(json!({"label": REVIEW_NOTE}));
        object.entry("state").or_insert(json!(State::Open));
        let mut note: TextLine = serde_json::from_value(fields).map_err(|error| Error::Refused(format!("note: {error}")))?;
        let Some(identifier) = note.identifier.clone() else { return refused("a note needs an identifier, so that it is kept once") };
        if !note.is_review_note() {
            return refused(format!("the type of a note is {REVIEW_NOTE:?}"));
        }
        self.write(|transaction| {
            let data_type = data_type_of(TextLine::NAME)?;
            // A new note changes nothing that is there: a legal hold does not stop it.
            check_edit_of_held(transaction, &uuid, data_type, edit)?;
            if let Some(kept) = find(transaction, &uuid, &identifier)? {
                return Ok(answer(&uuid, &kept, true));
            }
            if own_notes(transaction, &uuid)?.len() >= MOST_NOTES {
                return refused(format!("{uuid} has {MOST_NOTES} notes already"));
            }
            note.position.check().map_err(Error::Refused)?;
            if let Some(rate) = declared_rate(transaction, &uuid)?.filter(|rate| *rate != note.position.sample_rate) {
                return refused(format!("the asset has {rate} samples in a second, and the note counts {}", note.position.sample_rate));
            }
            if note.written_at.is_none() {
                note.written_at = Some(moment_now(transaction)?);
            }
            add(transaction, &uuid, data_type, &json!(note), edit)?;
            changed(transaction, &uuid)?;
            queue_descendants(transaction, &uuid)?;
            let kept = find(transaction, &uuid, &identifier)?.ok_or_else(|| Error::Storage(format!("{identifier}: the note is gone")))?;
            Ok(answer(&uuid, &kept, false))
        })
    }

    /// Adds an answer to a note. An open note is then answered; one that is done stays done. An answer with an identifier that is there
    /// already is not added again.
    pub fn answer_note(&self, uuid: &str, identifier: &str, reply: &Value, edit: &Edit) -> Result<Value> {
        let mut reply: Answer = serde_json::from_value(reply.clone()).map_err(|error| Error::Refused(format!("answer: {error}")))?;
        self.edit_note(uuid, identifier, edit, true, |transaction, _, mut note| {
            if note.answers.iter().any(|known| known.identifier == reply.identifier) {
                return Ok(None);
            }
            if reply.written_at.is_none() {
                reply.written_at = Some(moment_now(transaction)?);
            }
            note.answers.push(reply);
            if note.state != Some(State::Done) {
                note.state = Some(State::Answered);
            }
            Ok(Some(note))
        })
    }

    /// Changes the text or the state of a note that its editor read at `revision`. A conflict: somebody else changed it since.
    /// A note that is so already is left alone, whatever the revision.
    pub fn change_note(&self, uuid: &str, identifier: &str, change: &NoteChange, revision: i64, edit: &Edit) -> Result<Value> {
        self.edit_note(uuid, identifier, edit, false, |_, newest, note| {
            let wanted = TextLine { text: change.text.clone().unwrap_or(note.text.clone()), state: change.state.or(note.state), ..note.clone() };
            if wanted == note {
                return Ok(None);
            }
            if revision != newest {
                return Err(Error::Conflict(format!("somebody changed the note: it is at revision {newest}, the edit was made on {revision}")));
            }
            Ok(Some(wanted))
        })
    }
}

#[cfg(test)]
#[path = "notes_tests.rs"]
mod tests;
