// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The table of the TSL (Television Systems Limited tally protocol) displays: what each source last said about each
//! display, and which of them shows (XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#296).
//!
//! Why a separate file: the rules (priority, stale, the limit) need no socket, so tests try them with a made-up clock.
//!
//! Rules: a display is a (screen, index). Among the sources that are not stale, the highest priority shows; with the
//! same priority, the one heard last. When every source is stale, the best of them still shows, marked stale. A
//! display is never removed by being silent; only when the table is full does the longest silent stale one make room.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use wbs_tsl::Colour;

/// The most displays kept. Why: any 16-bit address can arrive from the network.
pub const DISPLAYS: usize = 512;
/// The source of a value set by hand (API (Application Programming Interface) or IS-12). Never stale.
pub const HAND: u8 = 0;
/// The source of lamps that follow an IS-07 tally. Never stale; inputs are 1 … 8.
pub const FOLLOWED: u8 = 9;
/// The source of a TEST. Never stale, and it shows above every other source, also above a value set by hand, so that
/// the value set by hand is still there when the test ends (XTM issue WardBeckSystems/XTM.WBSps.ca#449).
pub const TESTED: u8 = 10;

/// A display: (screen, index).
pub type Key = (u16, u16);

/// Gives "screen.index". Why: the name of a display in the API.
pub fn key_text(key: Key) -> String {
    format!("{}.{}", key.0, key.1)
}

/// Reads "screen.index".
pub fn key_of(text: &str) -> Option<Key> {
    let (screen, index) = text.split_once('.')?;
    Some((screen.parse().ok()?, index.parse().ok()?))
}

/// What a display shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub left: Colour,
    /// The text lamp.
    pub middle: Colour,
    pub right: Colour,
    pub brightness: u8,
    pub text: String,
}

#[derive(Clone, Debug)]
struct Report {
    content: Content,
    priority: u8,
    heard: Instant,
}

/// What shows on a display now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub content: Content,
    pub source: u8,
    pub stale: bool,
    pub age: Duration,
}

/// The table.
#[derive(Default)]
pub struct Table {
    entries: BTreeMap<Key, BTreeMap<u8, Report>>,
    /// Reports refused because the table was full of live displays.
    pub dropped: u64,
}

fn is_stale(source: u8, report: &Report, now: Instant, stale_after: Duration) -> bool {
    source != HAND && source != FOLLOWED && source != TESTED && now.saturating_duration_since(report.heard) > stale_after
}

impl Table {
    /// Takes what `source` says about a display. False: the table is full and nothing in it is stale.
    pub fn report(&mut self, key: Key, source: u8, priority: u8, content: Content, now: Instant, stale_after: Duration) -> bool {
        if !self.entries.contains_key(&key) && self.entries.len() >= DISPLAYS {
            let oldest = self.entries.iter()
                .filter(|(_, reports)| reports.iter().all(|(source, report)| is_stale(*source, report, now, stale_after)))
                .min_by_key(|(_, reports)| reports.values().map(|report| report.heard).max())
                .map(|(key, _)| *key);
            let Some(oldest) = oldest else {
                self.dropped += 1;
                return false;
            };
            self.entries.remove(&oldest);
        }
        self.entries.entry(key).or_default().insert(source, Report { content, priority, heard: now });
        true
    }

    /// Takes away what one source said. A display with no source left is gone.
    pub fn release(&mut self, key: Key, source: u8) {
        if let Some(reports) = self.entries.get_mut(&key) {
            reports.remove(&source);
            if reports.is_empty() {
                self.entries.remove(&key);
            }
        }
    }

    pub fn forget(&mut self, key: Key) {
        self.entries.remove(&key);
    }

    /// Gives what shows on a display.
    pub fn shown(&self, key: Key, now: Instant, stale_after: Duration) -> Option<Shown> {
        self.best(key, now, stale_after, true)
    }

    /// Gives what a display shows when no TEST lies over it. Why: a value set by hand during a test starts from the
    /// real content, not from the three red lamps of the test.
    pub fn real(&self, key: Key, now: Instant, stale_after: Duration) -> Option<Shown> {
        self.best(key, now, stale_after, false)
    }

    /// Tells if a TEST lies over the display.
    pub fn tested(&self, key: Key) -> bool {
        self.entries.get(&key).is_some_and(|reports| reports.contains_key(&TESTED))
    }

    fn best(&self, key: Key, now: Instant, stale_after: Duration, with_test: bool) -> Option<Shown> {
        let reports = self.entries.get(&key)?;
        let (source, report) = reports.iter().filter(|(source, _)| with_test || **source != TESTED)
            .max_by_key(|(source, report)| (**source == TESTED, !is_stale(**source, report, now, stale_after), report.priority, report.heard))?;
        Some(Shown { content: report.content.clone(), source: *source, stale: is_stale(*source, report, now, stale_after), age: now.saturating_duration_since(report.heard) })
    }

    pub fn keys(&self) -> Vec<Key> {
        self.entries.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STALE: Duration = Duration::from_secs(10);

    fn text(text: &str) -> Content {
        Content { text: text.into(), ..Content::default() }
    }

    #[test]
    fn the_priority_decides_and_a_stale_source_gives_way() {
        let (mut table, start) = (Table::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        table.report((0, 1), 1, 5, text("MAIN"), at(0), STALE);
        table.report((0, 1), 2, 1, text("BACKUP"), at(1), STALE);
        assert_eq!(table.shown((0, 1), at(2), STALE).unwrap().content.text, "MAIN", "priority, not the last one heard");
        table.report((0, 1), 2, 1, text("BACKUP"), at(12), STALE);
        let shown = table.shown((0, 1), at(13), STALE).unwrap();
        assert_eq!((shown.content.text.as_str(), shown.source, shown.stale), ("BACKUP", 2, false));
        let shown = table.shown((0, 1), at(60), STALE).unwrap();
        assert_eq!((shown.content.text.as_str(), shown.stale), ("MAIN", true), "all silent: still shown, marked stale");
        table.report((0, 1), HAND, 255, text("HAND"), at(60), STALE);
        assert_eq!(table.shown((0, 1), at(600), STALE).unwrap().content.text, "HAND");
        table.release((0, 1), HAND);
        assert_eq!(table.shown((0, 1), at(600), STALE).unwrap().content.text, "MAIN");
    }

    /// A TEST lies over a value set by hand; when it ends the value set by hand is back, also one set meanwhile.
    #[test]
    fn a_test_lies_over_the_hand_and_gives_it_back() {
        let (mut table, start) = (Table::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        table.report((0, 5), HAND, 255, text("BY HAND"), at(0), STALE);
        table.report((0, 5), TESTED, 255, text("TEST"), at(1), STALE);
        assert_eq!(table.shown((0, 5), at(2), STALE).unwrap().content.text, "TEST");
        assert!(table.tested((0, 5)));
        table.report((0, 5), HAND, 255, text("NEW BY HAND"), at(3), STALE);
        assert_eq!(table.shown((0, 5), at(600), STALE).unwrap().content.text, "TEST", "the test stays above a later hand");
        assert_eq!(table.real((0, 5), at(4), STALE).unwrap().content.text, "NEW BY HAND");
        table.release((0, 5), TESTED);
        assert_eq!(table.shown((0, 5), at(5), STALE).unwrap().content.text, "NEW BY HAND");
        assert!(!table.tested((0, 5)));
    }

    #[test]
    fn the_table_is_bounded() {
        let (mut table, start) = (Table::default(), Instant::now());
        for index in 0..DISPLAYS as u16 {
            assert!(table.report((0, index), 1, 1, text(""), start + Duration::from_millis(u64::from(index)), STALE));
        }
        assert!(!table.report((1, 0), 1, 1, text(""), start + Duration::from_secs(1), STALE), "full of live displays");
        assert_eq!(table.dropped, 1);
        assert!(table.report((1, 0), 1, 1, text(""), start + Duration::from_secs(60), STALE), "the longest silent one makes room");
        assert_eq!(table.keys().len(), DISPLAYS);
        assert!(table.shown((0, 0), start, STALE).is_none());
    }
}
