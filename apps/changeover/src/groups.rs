// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio groups of the sources: the changeover judges each group by itself, and the groups of the main programme
//! decide.
//!
//! Why: WardBeckSystems/WBSps.ca-Site-building-tools#168. One wide flow carries the main programme and, beside it, the
//! described video, a second language or a clean feed. Judged as one, the flow is not silent while any channel sounds:
//! a dead main programme is not seen while the description still speaks. The map of the groups (wbs-audio-groups) says
//! which channels are the main programme.
//!
//! - One map is for both sources: PRIMARY and SECONDARY carry the same programme in the same channels.
//! - The groups with the content `PRM` decide. A map without one: each group decides but those that are silent on
//!   purpose (`MOS`).
//! - A source is faulty when one of the groups that decide is. A group that does not decide is judged and shown, and
//!   takes nothing: a description is rightly silent for minutes.
//! - A group whose channels the flow does not have is lost.
//!
//! No text and no list is made here, so that a pass allocates nothing: the map is brought to `Spans` once in each pass.

use crate::engine::{Monitor, Rules, CONDITIONS};
use wbs_audio_groups::{AudioGroups, Content};

/// The most groups of one map: a flow of the map has 16 channels at most, and a group has one or more.
pub const MOST_GROUPS: usize = wbs_audio_groups::MOST_CHANNELS as usize;

/// The channels of one group, as a pass needs them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// the first channel, counted from 0
    pub first: usize,
    pub count: usize,
    /// the group decides whether the source is faulty
    pub decides: bool,
}

/// The groups of a map, in its order. Empty: no map, the flow is judged as one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spans {
    each: [Span; MOST_GROUPS],
    count: usize,
}

impl Spans {
    /// Gives the groups of `map`. A map that is not valid gives none: `apply` (lib.rs) refuses it before.
    pub fn of(map: Option<&AudioGroups>) -> Spans {
        let mut spans = Spans::default();
        let Some(map) = map.filter(|map| map.groups.len() <= MOST_GROUPS) else { return spans };
        let has_primary = map.groups.iter().any(|group| group.content == Content::Primary);
        for (span, group) in spans.each.iter_mut().zip(&map.groups) {
            let decides = if has_primary { group.content == Content::Primary } else { group.content != Content::Silence };
            *span = Span { first: usize::from(group.first_channel).saturating_sub(1), count: usize::from(group.channel_count), decides };
        }
        spans.count = map.groups.len();
        spans
    }

    pub fn list(&self) -> &[Span] {
        &self.each[..self.count]
    }
}

/// The detectors of each group of one source.
#[derive(Clone, Debug, Default)]
pub struct GroupMonitors {
    each: [Monitor; MOST_GROUPS],
}

impl GroupMonitors {
    /// Takes new planar samples of the whole flow: each group takes its channels. A group with no channel in the flow
    /// takes the time with no sample.
    pub fn feed(&mut self, spans: &Spans, rules: &Rules, planar: &[Vec<f32>], rate: f64) {
        let frame_count = planar.iter().map(Vec::len).min().unwrap_or(0);
        for (monitor, span) in self.each.iter_mut().zip(spans.list()) {
            let end = (span.first + span.count).min(planar.len());
            match planar.get(span.first..end).filter(|channels| !channels.is_empty()) {
                Some(channels) => monitor.feed(rules, channels, rate),
                None => monitor.idle(rules, frame_count as f64 / rate),
            }
        }
    }

    /// Takes `seconds` with no sample of the flow.
    pub fn idle(&mut self, spans: &Spans, rules: &Rules, seconds: f64) {
        for (monitor, _) in self.each.iter_mut().zip(spans.list()) {
            monitor.idle(rules, seconds);
        }
    }

    /// Gives the conditions that are true of each group, in the order of the map.
    pub fn faults_of_each(&self, spans: &Spans, rules: &Rules) -> [[bool; CONDITIONS]; MOST_GROUPS] {
        let mut faults = [[false; CONDITIONS]; MOST_GROUPS];
        for ((monitor, _), faults) in self.each.iter().zip(spans.list()).zip(&mut faults) {
            *faults = monitor.faults(rules);
        }
        faults
    }
}

/// Gives the conditions that are true of the source: those of one or more of the groups that decide. None: there is no
/// map.
pub fn faults_of_source(spans: &Spans, faults_of_each: &[[bool; CONDITIONS]; MOST_GROUPS]) -> Option<[bool; CONDITIONS]> {
    if spans.list().is_empty() {
        return None;
    }
    let mut faults = [false; CONDITIONS];
    for (_, of_group) in spans.list().iter().zip(faults_of_each).filter(|(span, _)| span.decides) {
        for (fault, of_group) in faults.iter_mut().zip(of_group) {
            *fault |= of_group;
        }
    }
    Some(faults)
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
