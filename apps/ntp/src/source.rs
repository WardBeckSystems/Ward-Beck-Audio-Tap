// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which clock the computer follows, and the one alarm when it falls to a lower one (XTM (Ward-Beck XTM console) issue
//! WardBeckSystems/XTM.WBSps.ca#447).
//!
//! Why a separate file: the rules are a pure fold over what the time service and the PTP (Precision Time Protocol)
//! listener say, so tests try each row with made-up evidence and a made-up clock. lib.rs gathers the evidence;
//! plugin.rs has the thread and the routes. Nothing here changes the clock.
//!
//! Which source is in use:
//!
//! | Evidence                                                                 | Source            |
//! |--------------------------------------------------------------------------|-------------------|
//! | chrony selected (`*`) a reference clock (`#`), and a grandmaster is heard | `ptp`             |
//! | The same, and PTP was never used                                         | `reference_clock` |
//! | No chrony; `phc2sys` or `ptp4l` runs                                     | `ptp`             |
//! | chrony selected a server (`^`), or timesyncd is synchronized             | `network_time`    |
//! | None of these                                                            | `internal`        |
//! | No time service can be read                                              | `unknown`         |
//!
//! PTP is lost when the listener says `lost`; network time is lost when three probes of its server failed in a row.
//! A lost source is not in use, whatever the time service still says.
//!
//! What is a fall: `first` is the source that should be in use. When nobody chose it, it is the best source that was
//! in use for `LEARN_SECONDS`, so a site with only network time never gets a PTP alarm. A fall is a source below
//! `first` at two looks, `FALL_SECONDS` apart.
//!
//! Part 2, the list (only with the root job of linux/clock-list, `controls`): a source that is lost is held, and
//! chrony does not take it back by itself; RETURN ends the holds. The job reads the words that `words_for_job` gives.

use serde_json::{json, Value};

/// How long a source must be in use before it becomes `first` by itself.
pub const LEARN_SECONDS: f64 = 60.0;
/// The time between the two looks of a fall.
pub const FALL_SECONDS: f64 = 2.0;
/// The failed probes in a row after which network time is lost (each probe is 120 seconds after the last).
pub const PROBES_FAILED: u32 = 3;

/// A clock source. The order of the console is fixed: PTP and a reference clock, then network time, then internal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Ptp,
    ReferenceClock,
    NetworkTime,
    Internal,
    Unknown,
}

impl Source {
    /// The name in the API (Application Programming Interface) and in the file.
    pub fn name(self) -> &'static str {
        match self {
            Source::Ptp => "ptp",
            Source::ReferenceClock => "reference_clock",
            Source::NetworkTime => "network_time",
            Source::Internal => "internal",
            Source::Unknown => "unknown",
        }
    }

    /// The words on the console.
    pub fn words(self) -> &'static str {
        match self {
            Source::Ptp => "PTP",
            Source::ReferenceClock => "REFERENCE CLOCK",
            Source::NetworkTime => "NETWORK TIME",
            Source::Internal => "INTERNAL",
            Source::Unknown => "-",
        }
    }

    /// Reads a name; internal and unknown cannot be asked for, so they give None.
    pub fn listed(name: &str) -> Option<Source> {
        [Source::Ptp, Source::ReferenceClock, Source::NetworkTime].into_iter().find(|source| source.name() == name)
    }

    /// The place in the order: higher is better. A reference clock ranks with PTP.
    fn rank(self) -> u8 {
        match self {
            Source::Ptp | Source::ReferenceClock => 2,
            Source::NetworkTime => 1,
            Source::Internal | Source::Unknown => 0,
        }
    }
}

/// One line of `chronyc -c sources`: the mode (`^` server, `=` peer, `#` reference clock), the state (`*` selected)
/// and the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChronySource {
    pub mode: char,
    pub state: char,
    pub name: String,
}

/// What was read at one look. Why: the fold needs no command and no socket.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evidence {
    /// "chrony", "systemd-timesyncd", or "unknown" when no time service can be read.
    pub service: String,
    /// The sources of chrony (empty without chrony).
    pub chrony: Vec<ChronySource>,
    /// timesyncd says that it is synchronized.
    pub synchronized: bool,
    /// The state of the PTP listener (apps/aoip `clock_status`): "not_used", "locked", "unlocked" or "lost".
    pub ptp_state: String,
    /// The grandmaster that the listener names, for the reason of a fall.
    pub grandmaster: String,
    /// `phc2sys` or `ptp4l` runs.
    pub ptp_process: bool,
    /// The failed probes in a row of the server that the time service uses.
    pub probes_failed: u32,
    /// The root job of the list is installed: the Tap can hold a source and return to it.
    pub controls: bool,
}

impl Evidence {
    fn selected(&self) -> Option<&ChronySource> {
        self.chrony.iter().find(|source| source.state == '*')
    }
    fn ptp_lost(&self) -> bool {
        self.ptp_state == "lost"
    }
    fn ptp_heard(&self) -> bool {
        self.ptp_state == "locked" || self.ptp_state == "unlocked"
    }
    fn network_time_lost(&self) -> bool {
        self.probes_failed >= PROBES_FAILED
    }
    /// The time service has a network time server that answers, in use or not.
    fn network_time_there(&self) -> bool {
        !self.network_time_lost() && (self.chrony.iter().any(|source| source.mode == '^' && source.state != '?' && source.state != 'x') || self.synchronized)
    }
}

/// Gives the source in use, by the table at the top of this file.
pub fn in_use(evidence: &Evidence) -> Source {
    if evidence.service == "unknown" {
        return Source::Unknown;
    }
    let selected_mode = evidence.selected().map(|source| source.mode);
    let by_ptp = selected_mode == Some('#') || (evidence.service != "chrony" && evidence.ptp_process);
    if by_ptp && evidence.ptp_heard() {
        return Source::Ptp;
    }
    if selected_mode == Some('#') && !evidence.ptp_lost() {
        return Source::ReferenceClock;
    }
    if by_ptp && !evidence.ptp_lost() {
        return Source::Ptp;
    }
    let by_network = selected_mode == Some('^') || (evidence.service != "chrony" && evidence.synchronized);
    if by_network && !evidence.network_time_lost() {
        return Source::NetworkTime;
    }
    Source::Internal
}

/// Gives the state of one source of the list: "in_use", "lost", "ready" (there, and not in use) or "not_used".
pub fn state_of(source: Source, evidence: &Evidence, using: Source) -> &'static str {
    if using == source || (source == Source::Ptp && using == Source::ReferenceClock) {
        return "in_use";
    }
    let (lost, there) = match source {
        Source::Ptp | Source::ReferenceClock => (evidence.ptp_lost(), evidence.ptp_heard()),
        Source::NetworkTime => (evidence.network_time_lost(), evidence.network_time_there()),
        _ => (false, false),
    };
    if lost { "lost" } else if there { "ready" } else { "not_used" }
}

/// Gives why the clock is not on `first`, in words for the alarm and the log.
fn reason_of(first: Source, evidence: &Evidence) -> String {
    match first {
        Source::Ptp | Source::ReferenceClock if evidence.ptp_lost() && !evidence.grandmaster.is_empty() => format!("grandmaster {} is not heard", evidence.grandmaster),
        Source::Ptp | Source::ReferenceClock if evidence.ptp_lost() => "no grandmaster is heard".into(),
        Source::Ptp | Source::ReferenceClock => "the time service does not follow PTP".into(),
        Source::NetworkTime if evidence.network_time_lost() => "the network time server does not answer".into(),
        Source::NetworkTime => "the time service is not synchronized".into(),
        _ => String::new(),
    }
}

/// What a look changed. Why: the caller writes one line in the log for a fall and one for its end, and saves the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Nothing,
    /// `first` was learned, or a source was held: only the file changes.
    Kept,
    Fell,
    Returned,
}

/// The judgement, kept between the looks and in `clock-source.json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Judge {
    /// The source that should be in use (None: nothing better than internal was seen yet).
    pub first: Option<Source>,
    /// Somebody chose `first`; else it is learned.
    pub chosen: bool,
    /// Part 2: the sources that the time service must not take back until RETURN.
    pub held: Vec<Source>,
    pub fallen: bool,
    /// When the fall started (UTC (Coordinated Universal Time) seconds), 0.0 when not fallen.
    pub since: f64,
    pub reason: String,
    /// A better source than `first`, and since when it is in use.
    learning: Option<(Source, f64)>,
    /// Since when the source in use is below `first`.
    below_since: Option<f64>,
    /// The last look: the source in use, and the evidence, for GET.
    pub using: Option<Source>,
    pub evidence: Evidence,
}

impl Judge {
    /// Takes one look. Gives what changed.
    pub fn look(&mut self, evidence: &Evidence, now: f64) -> Change {
        let using = in_use(evidence);
        self.using = Some(using);
        self.evidence = evidence.clone();
        if using == Source::Unknown {
            // nothing can be read: no judgement and no alarm
            self.below_since = None;
            return Change::Nothing;
        }
        let mut change = Change::Nothing;
        if self.learn(using, now) {
            change = Change::Kept;
        }
        let Some(first) = self.first else { return change };
        if using.rank() >= first.rank() {
            self.below_since = None;
            if self.fallen {
                (self.fallen, self.since) = (false, 0.0);
                self.reason.clear();
                return Change::Returned;
            }
            return change;
        }
        let below_since = *self.below_since.get_or_insert(now);
        if evidence.controls && self.hold_lost(evidence, using) {
            change = Change::Kept;
        }
        let reason = reason_of(first, evidence);
        if !self.fallen && now - below_since >= FALL_SECONDS {
            (self.fallen, self.since, self.reason) = (true, below_since, reason);
            return Change::Fell;
        }
        if self.fallen && self.reason != reason {
            self.reason = reason;
        }
        change
    }

    /// Learns `first` when nobody chose it: the best source that was in use for `LEARN_SECONDS`. True: it changed.
    fn learn(&mut self, using: Source, now: f64) -> bool {
        let better = !self.chosen && using.rank() > self.first.map_or(0, Source::rank);
        if !better {
            self.learning = None;
            return false;
        }
        let since = match self.learning {
            Some((source, since)) if source == using => since,
            _ => now,
        };
        self.learning = Some((using, since));
        if now - since < LEARN_SECONDS {
            return false;
        }
        (self.first, self.learning) = (Some(using), None);
        true
    }

    /// Part 2: holds each listed source that is lost now. True: a source was added.
    fn hold_lost(&mut self, evidence: &Evidence, using: Source) -> bool {
        let mut added = false;
        for source in [Source::Ptp, Source::NetworkTime] {
            if state_of(source, evidence, using) == "lost" && !self.held.contains(&source) {
                self.held.push(source);
                added = true;
            }
        }
        added
    }

    /// POST {"first": name}: somebody chose the source that should be in use. Internal cannot be first.
    pub fn choose(&mut self, name: &str) -> Result<(), String> {
        let source = Source::listed(name).ok_or("first is ptp, reference_clock or network_time: internal is always last")?;
        (self.first, self.chosen, self.learning, self.below_since) = (Some(source), true, None, None);
        // the judgement starts again from the new first
        (self.fallen, self.since) = (false, 0.0);
        self.reason.clear();
        Ok(())
    }

    /// POST {"return": true} (Part 2): ends the holds, so that the time service takes the first source again.
    /// Refused when the source to return to is not ready.
    pub fn give_back(&mut self) -> Result<(), String> {
        if !self.evidence.controls {
            return Err("the clock list is not installed on this computer: the time service returns by itself".into());
        }
        let using = self.using.unwrap_or(Source::Unknown);
        let best = self.held.iter().copied().max_by_key(|source| source.rank()).ok_or("no source is held")?;
        if state_of(best, &self.evidence, using) != "ready" {
            return Err(format!("{} is not ready", best.words()));
        }
        self.held.clear();
        Ok(())
    }

    /// The words of the one alarm: "CLOCK: PTP LOST, ON NETWORK TIME". Empty when not fallen.
    pub fn alarm(&self) -> String {
        match (self.fallen, self.first, self.using) {
            (true, Some(first), Some(using)) => format!("CLOCK: {} LOST, ON {}", first.words(), using.words()),
            _ => String::new(),
        }
    }

    /// GET /api/clock-source.
    pub fn json(&self) -> Value {
        let using = self.using.unwrap_or(Source::Unknown);
        let mut listed = vec![Source::Ptp, Source::NetworkTime];
        if using == Source::ReferenceClock || self.first == Some(Source::ReferenceClock) {
            listed[0] = Source::ReferenceClock;
        }
        // the list in order: `first` at the top, internal always last
        if self.first == Some(Source::NetworkTime) {
            listed.reverse();
        }
        let mut sources: Vec<Value> = listed.iter().map(|source| json!({"name": source.name(), "words": source.words(), "state": state_of(*source, &self.evidence, using), "held": self.held.contains(source)})).collect();
        sources.push(json!({"name": "internal", "words": "INTERNAL", "state": if using == Source::Internal { "in_use" } else { "ready" }, "held": false}));
        json!({
            "in_use": using.name(), "words": using.words(), "first": self.first.map(Source::name), "chosen": self.chosen,
            "fallen": self.fallen, "since": self.since, "reason": self.reason, "alarm": self.alarm(),
            "service": self.evidence.service, "controls": self.evidence.controls, "sources": sources,
        })
    }

    /// What is kept in `clock-source.json`: `first`, `chosen`, `held`, and the fall, so that a restart in a fall still
    /// shows the fall.
    pub fn saved(&self) -> Value {
        json!({"first": self.first.map(Source::name), "chosen": self.chosen, "held": self.held.iter().map(|source| source.name()).collect::<Vec<_>>(),
            "fallen": self.fallen, "since": self.since, "reason": self.reason})
    }

    /// Reads `clock-source.json`. A damaged or missing file gives a judge that learns again.
    pub fn restored(saved: &Value) -> Judge {
        let first = saved["first"].as_str().and_then(Source::listed);
        let fallen = first.is_some() && saved["fallen"] == true;
        Judge {
            first,
            chosen: first.is_some() && saved["chosen"] == true,
            held: saved["held"].as_array().into_iter().flatten().filter_map(|name| name.as_str().and_then(Source::listed)).collect(),
            fallen,
            since: if fallen { saved["since"].as_f64().unwrap_or(0.0) } else { 0.0 },
            reason: if fallen { saved["reason"].as_str().unwrap_or("").to_string() } else { String::new() },
            ..Judge::default()
        }
    }

    /// The words for the root job of the list (linux/clock-list): one fixed word pair for each line, nothing else.
    pub fn words_for_job(&self) -> String {
        let mut lines = Vec::new();
        if let Some(first) = self.first.filter(|_| self.chosen) {
            lines.push(format!("first {}", first.name()));
        }
        lines.extend(self.held.iter().map(|source| format!("hold {}", source.name())));
        lines.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chrony(lines: &[(char, char, &str)]) -> Vec<ChronySource> {
        lines.iter().map(|(mode, state, name)| ChronySource { mode: *mode, state: *state, name: name.to_string() }).collect()
    }

    fn ptp_followed() -> Evidence {
        Evidence { service: "chrony".into(), chrony: chrony(&[('#', '*', "PHC0"), ('^', '+', "time.nrc.ca")]), ptp_state: "locked".into(), grandmaster: "00-1d-c1".into(), ..Evidence::default() }
    }

    fn network_time_followed() -> Evidence {
        Evidence { service: "chrony".into(), chrony: chrony(&[('#', '?', "PHC0"), ('^', '*', "time.nrc.ca")]), ptp_state: "lost".into(), grandmaster: "00-1d-c1".into(), ..Evidence::default() }
    }

    /// Each row of the table.
    #[test]
    fn the_source_in_use_follows_the_table() {
        assert_eq!(in_use(&ptp_followed()), Source::Ptp);
        // `locked` alone does not mean followed: chrony selected a server, so the clock is on network time
        let heard_not_followed = Evidence { chrony: chrony(&[('#', '+', "PHC0"), ('^', '*', "time.nrc.ca")]), ..ptp_followed() };
        assert_eq!(in_use(&heard_not_followed), Source::NetworkTime);
        assert_eq!(state_of(Source::Ptp, &heard_not_followed, Source::NetworkTime), "ready");
        let reference = Evidence { ptp_state: "not_used".into(), chrony: chrony(&[('#', '*', "GPS")]), ..ptp_followed() };
        assert_eq!(in_use(&reference), Source::ReferenceClock);
        let no_chrony = Evidence { service: "systemd-timesyncd".into(), ptp_process: true, ptp_state: "locked".into(), ..Evidence::default() };
        assert_eq!(in_use(&no_chrony), Source::Ptp);
        assert_eq!(in_use(&network_time_followed()), Source::NetworkTime);
        let timesyncd = Evidence { service: "systemd-timesyncd".into(), synchronized: true, ptp_state: "not_used".into(), ..Evidence::default() };
        assert_eq!(in_use(&timesyncd), Source::NetworkTime);
        // `synchronized` can stay true for hours: three failed probes say that network time is lost
        assert_eq!(in_use(&Evidence { probes_failed: 3, ..timesyncd.clone() }), Source::Internal);
        assert_eq!(in_use(&Evidence { probes_failed: 2, ..timesyncd }), Source::NetworkTime);
        assert_eq!(in_use(&Evidence { service: "chrony".into(), chrony: chrony(&[('^', '?', "time.nrc.ca")]), ..Evidence::default() }), Source::Internal);
        // the grandmaster is lost while chrony still holds the reference clock: not PTP
        assert_eq!(in_use(&Evidence { ptp_state: "lost".into(), ..ptp_followed() }), Source::Internal);
        assert_eq!(in_use(&Evidence { service: "unknown".into(), ..Evidence::default() }), Source::Unknown);
    }

    /// PTP for a minute, then the grandmaster goes: one fall after two looks, with the reason; it ends by itself.
    #[test]
    fn one_fall_after_two_looks_and_it_ends_by_itself() {
        let mut judge = Judge::default();
        assert_eq!(judge.look(&ptp_followed(), 0.0), Change::Nothing);
        assert_eq!(judge.look(&ptp_followed(), 59.0), Change::Nothing);
        assert_eq!(judge.first, None, "not learned before a minute");
        assert_eq!(judge.look(&ptp_followed(), 60.0), Change::Kept);
        assert_eq!((judge.first, judge.chosen), (Some(Source::Ptp), false));
        assert_eq!(judge.look(&network_time_followed(), 100.0), Change::Nothing, "one look is not a fall");
        assert_eq!(judge.look(&ptp_followed(), 101.0), Change::Nothing);
        assert_eq!(judge.look(&network_time_followed(), 110.0), Change::Nothing);
        assert_eq!(judge.look(&network_time_followed(), 112.0), Change::Fell);
        assert_eq!(judge.look(&network_time_followed(), 114.0), Change::Nothing, "one fall is one alarm");
        let shown = judge.json();
        assert_eq!((shown["in_use"].as_str(), shown["words"].as_str(), shown["first"].as_str(), shown["fallen"].as_bool(), shown["since"].as_f64()), (Some("network_time"), Some("NETWORK TIME"), Some("ptp"), Some(true), Some(110.0)));
        assert_eq!(shown["reason"], "grandmaster 00-1d-c1 is not heard");
        assert_eq!(shown["alarm"], "CLOCK: PTP LOST, ON NETWORK TIME");
        assert_eq!(shown["sources"], json!([{"name": "ptp", "words": "PTP", "state": "lost", "held": false}, {"name": "network_time", "words": "NETWORK TIME", "state": "in_use", "held": false}, {"name": "internal", "words": "INTERNAL", "state": "ready", "held": false}]));
        // the network goes too: INTERNAL, still the same fall
        assert_eq!(judge.look(&Evidence { probes_failed: 3, ..network_time_followed() }, 500.0), Change::Nothing);
        assert_eq!(judge.alarm(), "CLOCK: PTP LOST, ON INTERNAL");
        // Part 1: the time service returns by itself, and the fault leaves
        assert_eq!(judge.look(&ptp_followed(), 600.0), Change::Returned);
        assert_eq!((judge.fallen, judge.since, judge.alarm()), (false, 0.0, String::new()));
    }

    /// A site with only network time never gets a PTP alarm; its own loss is one alarm.
    #[test]
    fn network_time_only_learns_network_time() {
        let only = Evidence { service: "systemd-timesyncd".into(), synchronized: true, ptp_state: "not_used".into(), ..Evidence::default() };
        let mut judge = Judge::default();
        judge.look(&only, 0.0);
        assert_eq!(judge.look(&only, 60.0), Change::Kept);
        assert_eq!(judge.first, Some(Source::NetworkTime));
        assert_eq!(judge.look(&only, 5_000.0), Change::Nothing);
        assert!(!judge.fallen);
        let lost = Evidence { probes_failed: 3, ..only.clone() };
        judge.look(&lost, 6_000.0);
        assert_eq!(judge.look(&lost, 6_002.0), Change::Fell);
        assert_eq!(judge.alarm(), "CLOCK: NETWORK TIME LOST, ON INTERNAL");
        // a time service that cannot be read: no judgement, no new alarm
        let mut blind = Judge::default();
        assert_eq!(blind.look(&Evidence { service: "unknown".into(), ..Evidence::default() }, 0.0), Change::Nothing);
        assert_eq!((blind.json()["in_use"].as_str(), blind.json()["fallen"].as_bool()), (Some("unknown"), Some(false)));
    }

    /// PTP removed on purpose: FIRST network time changes the judgement. A restart in a fall still shows the fall.
    #[test]
    fn first_is_chosen_and_a_restart_keeps_the_fall() {
        let mut judge = Judge::default();
        judge.look(&ptp_followed(), 0.0);
        judge.look(&ptp_followed(), 60.0);
        judge.look(&network_time_followed(), 100.0);
        assert_eq!(judge.look(&network_time_followed(), 102.0), Change::Fell);
        let again = Judge::restored(&judge.saved());
        assert_eq!((again.first, again.fallen, again.since), (Some(Source::Ptp), true, 100.0));
        assert!(judge.choose("internal").is_err());
        judge.choose("network_time").unwrap();
        assert_eq!(judge.look(&network_time_followed(), 104.0), Change::Nothing);
        assert_eq!((judge.fallen, judge.chosen, judge.json()["sources"][0]["name"].as_str()), (false, true, Some("network_time")));
        // PTP comes back: better than first is no fall, and a chosen first is not learned away
        judge.look(&ptp_followed(), 200.0);
        judge.look(&ptp_followed(), 300.0);
        assert_eq!((judge.first, judge.fallen), (Some(Source::NetworkTime), false));
        // no file, or a damaged one: learn again
        assert_eq!(Judge::restored(&json!("damaged")), Judge::default());
        assert_eq!(Judge::restored(&json!({"first": "sound_card", "fallen": true})).fallen, false);
    }

    /// Part 2: with the root job, a lost first source is held. It comes back READY and is not taken until RETURN;
    /// RETURN is refused while it is not ready.
    #[test]
    fn a_held_source_waits_for_return() {
        let with_job = |evidence: Evidence| Evidence { controls: true, ..evidence };
        let mut judge = Judge::default();
        judge.choose("ptp").unwrap();
        judge.look(&with_job(ptp_followed()), 0.0);
        assert_eq!(judge.look(&with_job(network_time_followed()), 10.0), Change::Kept, "the lost source is held at once");
        assert_eq!(judge.held, vec![Source::Ptp]);
        assert_eq!(judge.words_for_job(), "first ptp\nhold ptp\n");
        assert_eq!(judge.look(&with_job(network_time_followed()), 12.0), Change::Fell);
        assert_eq!(judge.give_back(), Err("PTP is not ready".into()));
        // the grandmaster is back; the job keeps chrony on the server, so the clock stays on network time
        let back_and_held = with_job(Evidence { ptp_state: "locked".into(), ..network_time_followed() });
        assert_eq!(judge.look(&back_and_held, 100.0), Change::Nothing);
        let shown = judge.json();
        assert_eq!((shown["sources"][0]["state"].as_str(), shown["sources"][0]["held"].as_bool(), shown["fallen"].as_bool(), shown["controls"].as_bool()), (Some("ready"), Some(true), Some(true), Some(true)));
        judge.give_back().unwrap();
        assert_eq!(judge.words_for_job(), "first ptp\n");
        assert_eq!(judge.look(&with_job(ptp_followed()), 104.0), Change::Returned);
        // all lost: both are held, and INTERNAL stays until RETURN
        judge.look(&with_job(Evidence { probes_failed: 3, ..network_time_followed() }), 200.0);
        assert_eq!(judge.held, vec![Source::Ptp, Source::NetworkTime]);
        // without the job nothing is held, and RETURN says why
        let mut alone = Judge::default();
        alone.choose("ptp").unwrap();
        alone.look(&network_time_followed(), 0.0);
        assert!(alone.held.is_empty());
        assert!(alone.give_back().unwrap_err().contains("not installed"));
    }
}
