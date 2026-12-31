// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The delivery targets, and the judgement of a profile: pass, warn or fail.
//!
//! The targets are in `delivery-targets.json`. A copy of that file with other numbers or names can be given in its place.

use crate::report::Reading;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// The targets that come with the crate.
const DELIVERED: &str = include_str!("../delivery-targets.json");
/// The names that a limit can judge.
pub(crate) const MEASURES: [&str; 21] = [
    "clipped_runs", "dc_offset", "integrated_loudness", "invalid_samples", "leading_silence", "longest_clipped_run", "longest_silence", "loudness_range", "lowest_phase_correlation",
    "lowest_presence", "maximum_momentary", "maximum_short_term", "missing_frames", "phase_correlation", "repeated_blocks", "sample_peak", "share_out_of_phase", "total_silence",
    "trailing_silence", "true_peak", "zero_gaps",
];

/// From and to, both included. None: no limit on that side.
type Range = [Option<f64>; 2];

/// One limit of a target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub measure: String,
    pub pass: Range,
    /// A value outside `pass` and inside this is a warning. None: it fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warn: Option<Range>,
}

/// One named delivery target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub name: String,
    /// The document that the limits come from.
    pub source: String,
    pub limits: Vec<Limit>,
}

/// A list of targets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Targets {
    pub targets: Vec<Target>,
}

impl Targets {
    /// The targets that come with the crate.
    pub fn delivered() -> Targets {
        Targets::parse(DELIVERED).expect("delivery-targets.json is tested")
    }

    /// Reads the targets in the file at `path`.
    pub fn read(path: &Path) -> Result<Targets, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        Targets::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    fn parse(text: &str) -> Result<Targets, String> {
        let targets: Targets = serde_json::from_str(text).map_err(|error| error.to_string())?;
        for (index, target) in targets.targets.iter().enumerate() {
            if targets.targets[..index].iter().any(|other| other.name == target.name) {
                return Err(format!("two targets are named {}", target.name));
            }
            target.check()?;
        }
        Ok(targets)
    }

    /// Gives the target `name`.
    pub fn named(&self, name: &str) -> Result<Target, String> {
        self.targets.iter().find(|target| target.name == name).cloned().ok_or_else(|| {
            let names: Vec<&str> = self.targets.iter().map(|target| target.name.as_str()).collect();
            format!("no delivery target {name}: there are {}", names.join(", "))
        })
    }
}

impl Target {
    /// Refuses a limit that could never judge anything. Why: a wrong word in an edited file must not look like a pass.
    fn check(&self) -> Result<(), String> {
        if self.limits.is_empty() {
            return Err(format!("{}: no limits", self.name));
        }
        for limit in &self.limits {
            if !MEASURES.contains(&limit.measure.as_str()) {
                return Err(format!("{}: no measure {}: there are {}", self.name, limit.measure, MEASURES.join(", ")));
            }
            let is_empty = |range: &Range| matches!(range, [None, None]) || matches!(range, [Some(from), Some(to)] if from > to);
            if is_empty(&limit.pass) || limit.warn.as_ref().is_some_and(is_empty) {
                return Err(format!("{}: {} has no range", self.name, limit.measure));
            }
        }
        Ok(())
    }
}

/// How a value or a file stands against a target. The order is from good to bad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Warn,
    Fail,
}

/// One limit and what came of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitResult {
    #[serde(flatten)]
    pub limit: Limit,
    pub reading: Reading,
    pub outcome: Outcome,
}

/// The judgement of a file against one target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Judgement {
    pub target: String,
    pub source: String,
    /// The worst of the limits. A damaged file always fails.
    pub outcome: Outcome,
    pub limits: Vec<LimitResult>,
}

/// Judges one reading. A value that was not measured is a warning: it is no pass, and it is no fault of the audio.
fn judge_reading(limit: &Limit, reading: &Reading) -> Outcome {
    let Some(value) = reading.value() else { return Outcome::Warn };
    let is_in = |range: &Range| range[0].is_none_or(|from| value >= from) && range[1].is_none_or(|to| value <= to);
    match &limit.warn {
        _ if is_in(&limit.pass) => Outcome::Pass,
        Some(warn) if is_in(warn) => Outcome::Warn,
        _ => Outcome::Fail,
    }
}

/// Judges the readings of a file against `target`.
pub(crate) fn judge(target: &Target, measures: &BTreeMap<String, Reading>, damage: &[String]) -> Judgement {
    let limits: Vec<LimitResult> = target
        .limits
        .iter()
        .map(|limit| {
            let reading = measures.get(&limit.measure).cloned().unwrap_or_else(|| Reading::not_measured("no such measure"));
            LimitResult { outcome: judge_reading(limit, &reading), limit: limit.clone(), reading }
        })
        .collect();
    let worst = limits.iter().map(|result| result.outcome).max().unwrap_or(Outcome::Warn);
    Judgement { target: target.name.clone(), source: target.source.clone(), outcome: if damage.is_empty() { worst } else { Outcome::Fail }, limits }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome_of(name: &str, integrated: f64, true_peak: f64) -> Outcome {
        let measures = [("integrated_loudness", integrated), ("true_peak", true_peak), ("maximum_short_term", -20.0)];
        let measures = measures.into_iter().map(|(name, value)| (name.to_string(), Reading::measured(value, ""))).collect();
        judge(&Targets::delivered().named(name).unwrap(), &measures, &[]).outcome
    }

    #[test]
    fn the_delivered_targets_judge_as_their_documents_say() {
        assert_eq!(outcome_of("EBU R 128", -23.1, -1.0), Outcome::Pass);
        assert_eq!(outcome_of("EBU R 128", -22.1, -3.0), Outcome::Warn);
        assert_eq!(outcome_of("EBU R 128", -23.0, -0.8), Outcome::Warn);
        assert_eq!(outcome_of("EBU R 128", -21.9, -3.0), Outcome::Fail);
        assert_eq!(outcome_of("EBU R 128", -23.0, 0.1), Outcome::Fail);
        assert_eq!(outcome_of("EBU R 128 s1", -22.5, -3.0), Outcome::Fail);
        assert_eq!(outcome_of("ATSC A/85 short-form", -22.0, -2.0), Outcome::Pass);
    }

    #[test]
    fn what_was_not_measured_is_no_pass_and_damage_fails() {
        let target = Targets::delivered().named("EBU R 128").unwrap();
        assert_eq!(judge(&target, &BTreeMap::new(), &[]).outcome, Outcome::Warn);
        assert_eq!(judge(&target, &BTreeMap::new(), &["cut short".into()]).outcome, Outcome::Fail);
    }

    #[test]
    fn a_wrong_word_in_an_edited_file_is_refused() {
        let with = |limit: &str| Targets::parse(&format!(r#"{{"targets": [{{"name": "HOUSE", "source": "", "limits": [{limit}]}}]}}"#));
        assert!(with(r#"{"measure": "clipped_runs", "pass": [null, 0], "warn": [null, 3]}"#).is_ok());
        for wrong in [r#"{"measure": "loudness", "pass": [null, 0]}"#, r#"{"measure": "true_peak", "pass": [0, -1]}"#, r#"{"measure": "true_peak", "pass": [null, null]}"#, r#"{"measure": "true_peak", "pas": [null, 0]}"#, ""] {
            assert!(with(wrong).is_err(), "{wrong}");
        }
    }
}
