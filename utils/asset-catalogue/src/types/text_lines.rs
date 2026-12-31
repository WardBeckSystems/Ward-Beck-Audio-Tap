// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Timed text: the EBUCore element `textLine` (EBU (European Broadcasting Union) Tech 3293 §3.4.8, §3.18 and §3.27,
//! WardBeckSystems/WBSps.ca-Site-building-tools#192).
//!
//! It is text at a position of the timeline: a caption, a note that was made while recording, a review note (#157), a line
//! from speech to text. The type says which. A note with no position is a description of the asset (#175).
//!
//! A review note has more: when it was written, how far it is, and its answers. EBUCore has no place for these three, so they stay
//! in the catalogue and are in no document. notes.rs has the edits of a note.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY, POSITION, TERM};
use crate::shared::{check_language, check_link, check_optional, check_text, is_date, is_time, LanguageText, Term};
use crate::timeline::{self, Position};
use crate::types::people::Party;
use crate::xml::{attribute_of, children_named, language_of, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// The label of the type of a review note.
pub const REVIEW_NOTE: &str = "review note";
/// The most answers of one note.
const MOST_ANSWERS: usize = 1000;

/// How far a review note is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Answered,
    Done,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Answered => "answered",
            State::Done => "done",
        }
    }

    fn of(name: &str) -> Option<State> {
        [State::Open, State::Answered, State::Done].into_iter().find(|state| state.name() == name)
    }
}

/// One answer to a review note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// Made by the program of the writer: the same answer sent twice is kept once.
    pub identifier: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_at: Option<String>,
    /// Who wrote it. The name of a person is personal data, as in people.rs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Party>,
}

impl Answer {
    pub fn check(&self) -> Result<(), String> {
        check_text("the identifier of the answer", &self.identifier)?;
        check_text("the answer", &self.text)?;
        check_language(&self.language)?;
        check_moment(&self.written_at)?;
        Party::check_optional("who answered", &self.agent)
    }
}

/// Checks a moment in UTC (Coordinated Universal Time): `2026-12-31T10:15:00Z`.
fn check_moment(moment: &Option<String>) -> Result<(), String> {
    let good = |text: &str| text.split_once('T').is_some_and(|(date, time)| date.len() == 10 && is_date(date) && time.ends_with('Z') && is_time(time));
    match moment {
        Some(text) if !good(text) => Err(format!("written_at {text:?} is not in the form 2026-12-31T10:15:00Z")),
        _ => Ok(()),
    }
}

/// One text at one position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextLine {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub position: Position,
    /// Where the text comes from: `caption`, `review note`, `speech to text`.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub line_type: Option<Term>,
    /// Who wrote it, or who speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Party>,
    /// A document on the web with the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// The place of the line among the others: EBUCore has text for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    /// When it was written, in UTC (Coordinated Universal Time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written_at: Option<String>,
    /// How far a review note is. None: the line is no review note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
}

impl TextLine {
    pub fn is_review_note(&self) -> bool {
        self.line_type.as_ref().and_then(|line_type| line_type.label.as_ref()).is_some_and(|label| label.trim().eq_ignore_ascii_case(REVIEW_NOTE))
    }

    fn check_answers(&self) -> Result<(), String> {
        if !self.is_review_note() && (self.state.is_some() || !self.answers.is_empty()) {
            return Err(format!("only a line with the type {REVIEW_NOTE:?} has a state and answers"));
        }
        if self.answers.len() > MOST_ANSWERS {
            return Err(format!("a note has at most {MOST_ANSWERS} answers"));
        }
        self.answers.iter().enumerate().try_for_each(|(position, answer)| {
            answer.check()?;
            let is_twice = self.answers[..position].iter().any(|before| before.identifier == answer.identifier);
            if is_twice { Err(format!("two answers have the identifier {:?}", answer.identifier)) } else { Ok(()) }
        })
    }

    fn load_answers(row: &EntryRow) -> rusqlite::Result<Vec<Answer>> {
        let mut statement = row.connection.prepare("SELECT identifier, content, language, written_at FROM text_line_answer WHERE entry_id = ?1 ORDER BY position")?;
        let answers = statement.query_map([row.entry], |columns| Ok(Answer { identifier: columns.get(0)?, text: columns.get(1)?, language: columns.get(2)?, written_at: columns.get(3)?, agent: None }))?;
        let with_agent = |(position, answer): (usize, rusqlite::Result<Answer>)| Ok(Answer { agent: Party::load(row, &format!("answer {position}"))?, ..answer? });
        answers.enumerate().map(with_agent).collect()
    }

    fn save_answers(&self, row: &EntryRow) -> rusqlite::Result<()> {
        self.answers.iter().enumerate().try_for_each(|(position, answer)| {
            let sql = "INSERT INTO text_line_answer (entry_id, position, identifier, content, language, written_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
            row.connection.execute(sql, (row.entry, position as i64, &answer.identifier, &answer.text, &answer.language, &answer.written_at))?;
            Party::save(row, &format!("answer {position}"), &answer.agent)
        })
    }
}

impl Entry for TextLine {
    const NAME: &'static str = "text_lines";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("text"), descriptive("language"), descriptive("position").with(POSITION), descriptive("type").with(TERM),
        descriptive("agent").with(PARTY), descriptive("link"), descriptive("identifier"), descriptive("order"),
        descriptive("written_at"), descriptive("state"),
        descriptive("answers").with(&[descriptive("identifier"), descriptive("text"), descriptive("language"), descriptive("written_at"), descriptive("agent").with(PARTY)]),
    ];
    /// `part` too: a line with a duration or a timecode is in one.
    const ELEMENTS: &'static [&'static str] = &["textLine", "part"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/text_lines/1.sql"), include_str!("../../migrations/text_lines/2.sql")];

    fn check(&self) -> Result<(), String> {
        check_text("the text", &self.text)?;
        check_language(&self.language)?;
        self.position.check()?;
        Term::check("the type", &self.line_type)?;
        Party::check_optional("the person or organisation", &self.agent)?;
        check_link("the link", &self.link)?;
        check_optional("the identifier", &self.identifier)?;
        check_optional("the order", &self.order)?;
        check_moment(&self.written_at)?;
        self.check_answers()
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        // The asset goes up by one revision after this, in the same transaction.
        let sql = "INSERT INTO text_line (entry_id, language, content, link, identifier, reading_order, written_at, state, line_revision)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, (SELECT revision + 1 FROM asset JOIN entry ON uuid = asset_uuid WHERE entry_id = ?1))";
        row.connection.execute(sql, (row.entry, &self.language, &self.text, &self.link, &self.identifier, &self.order, &self.written_at, self.state.map(State::name)))?;
        Position::save(&Some(self.position.clone()), row, "text_line")?;
        Party::save(row, "agent", &self.agent)?;
        row.save_term("type", &self.line_type)?;
        self.save_answers(row)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<TextLine> {
        let (line_type, agent) = (row.load_term("type")?, Party::load(row, "agent")?);
        // A line is never kept without a position.
        let position = Position::load(row, "text_line")?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let answers = TextLine::load_answers(row)?;
        row.connection.query_row("SELECT content, language, link, identifier, reading_order, written_at, state FROM text_line WHERE entry_id = ?1", [row.entry], |columns| {
            let state = columns.get::<_, Option<String>>(6)?.and_then(|name| State::of(&name));
            Ok(TextLine { text: columns.get(0)?, language: columns.get(1)?, position, line_type, agent, link: columns.get(2)?, identifier: columns.get(3)?, order: columns.get(4)?, written_at: columns.get(5)?, state, answers })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines = vec![LanguageText { language: self.language.clone(), text: self.text.clone() }];
        lines.extend(Term::search_line(&self.line_type));
        lines.extend(self.answers.iter().map(|answer| LanguageText { language: answer.language.clone(), text: answer.text.clone() }));
        lines.extend(self.agent.iter().chain(self.answers.iter().filter_map(|answer| answer.agent.as_ref())).flat_map(Party::search_lines));
        lines
    }

    fn to_xml(&self) -> Element {
        let element = Element::new("ebucore:textLine").attribute("textLineId", self.identifier.as_ref()).attribute("order", self.order.as_ref()).attribute("xml:lang", self.language.as_ref());
        let mut agent = self.agent.clone();
        if self.language.is_some() {
            // The language of the line goes down to the names in it. An empty one says that nobody declared theirs.
            agent.iter_mut().flat_map(|agent| &mut agent.names).for_each(|name| name.language = Some(name.language.take().unwrap_or_default()));
        }
        // The schema asks for each of these four. One that nobody declared is there and empty.
        let element = Term::to_xml(&self.line_type, "type", element)
            .child(Element::new("ebucore:textLink").text(self.link.as_deref().unwrap_or_default()))
            .child(Element::new("ebucore:text").text(&self.text))
            .child(Party::related_agent(&agent))
            .child(self.position.start("ebucore:timestamp"));
        self.position.hold(element)
    }

    fn find<'node, 'input>(core: Node<'node, 'input>) -> Vec<Node<'node, 'input>> {
        timeline::find(core, &["textLine"])
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<TextLine, String> {
        tell_others(node, "textLine", &["type*", "textLink", "text", "relatedAgent", "timestamp", "textLineId", "order"], not_read);
        let text = children_named(node, "text").find_map(text_of).ok_or("a line with no text")?;
        let position = Position::read(node, children_named(node, "timestamp").next(), None, not_read)?.ok_or("a line with no time")?;
        Ok(TextLine {
            text,
            language: language_of(node),
            position,
            line_type: Term::from_xml(node, "type"),
            agent: Party::read_beside(node, "relatedAgent", not_read),
            link: children_named(node, "textLink").find_map(text_of),
            identifier: attribute_of(node, "textLineId"),
            order: attribute_of(node, "order"),
            written_at: None,
            state: None,
            answers: Vec::new(),
        })
    }
}

#[cfg(test)]
#[path = "text_lines_tests.rs"]
mod tests;
