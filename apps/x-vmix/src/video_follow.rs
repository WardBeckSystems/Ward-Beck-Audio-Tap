// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! VIDEO FOLLOW (audio-follows-video): a crosspoint table from mixer source to console channel, so that the sound of a
//! picture goes up when the picture goes on air and down when it leaves. No input and no output here: the share of each
//! source in the picture comes in, the channel levels to set go out.
//!
//! Why: XTM.WBSps.ca#270. It is the other direction of follow.rs, where an announcer's audio drives the picture.
//!
//! - TABLE: one rule for each of 64 sources: the channel (FADERS strip 1 … 128; 0 = none), ON and OFF levels, ATTACK,
//!   RELEASE, DELAY (to match the video latency), OVER-RUN (the sound stays this much longer after the picture has
//!   left) and LOCK-OUT (the follow leaves that channel alone).
//! - MIX EFFECTS: which of the four count as programme (M/E 1 alone at the start). An M/E that one of them shows
//!   (re-entry) is followed through it.
//! - KEYS: each keyer and each DSK (Downstream Keyer) of each M/E can be followed or not.
//! - T-BAR: a source part way in or out follows the bar with equal power (no ramp of its own).
//! - AUTO: the fade lasts at least as long as the video transition.
//! - Sources that share a channel: the loudest wins.

use crate::engine::{DSKS, INPUTS, KEYERS, MIX_EFFECTS};
use serde_json::{json, Map, Value};

/// The sources of the table: every input of the surface (a re-entry source is followed through its M/E).
pub const TABLE_SOURCES: usize = INPUTS;
/// The console channels (the FADERS strips).
pub const CHANNELS: usize = 128;
/// The level range of a rule in decibels of gain, as the FADERS fader: the bottom is off.
pub const LEVEL_RANGE: (f64, f64) = (-80.0, 15.0);
/// The ATTACK and RELEASE range, milliseconds.
pub const RAMP_RANGE: (f64, f64) = (0.0, 5000.0);
/// The DELAY range, milliseconds.
pub const DELAY_RANGE: (f64, f64) = (0.0, 2000.0);
/// The OVER-RUN range, milliseconds.
pub const OVER_RUN_RANGE: (f64, f64) = (0.0, 10_000.0);

/// One row of the crosspoint table: what one source does to one channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule {
    /// the console channel, 1 … 128; 0 = none
    pub channel: usize,
    pub on_level_decibels: f64,
    pub off_level_decibels: f64,
    pub attack_milliseconds: f64,
    pub release_milliseconds: f64,
    pub delay_milliseconds: f64,
    pub over_run_milliseconds: f64,
    pub locked_out: bool,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule { channel: 0, on_level_decibels: 0.0, off_level_decibels: LEVEL_RANGE.0, attack_milliseconds: 100.0, release_milliseconds: 300.0, delay_milliseconds: 0.0, over_run_milliseconds: 0.0, locked_out: false }
    }
}

/// The settings of the VIDEO FOLLOW. Why: what a person sets, kept in vmix.json.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub enabled: bool,
    /// the M/Es (Mix Effects) whose pictures are programme
    pub mix_effects: [bool; MIX_EFFECTS],
    /// follow the fill of this keyer, by M/E
    pub keyers: [[bool; KEYERS]; MIX_EFFECTS],
    /// follow the fill of this DSK, by M/E
    pub downstream_keyers: [[bool; DSKS]; MIX_EFFECTS],
    /// rule n - 1 is source n
    pub rules: Vec<Rule>,
}

impl Default for Table {
    fn default() -> Table {
        Table { enabled: false, mix_effects: std::array::from_fn(|index| index == 0), keyers: [[true; KEYERS]; MIX_EFFECTS], downstream_keyers: [[true; DSKS]; MIX_EFFECTS], rules: vec![Rule::default(); TABLE_SOURCES] }
    }
}

/// Reads kept key switches: one row an M/E, or the one row of a file from before the four M/Es (for each M/E).
fn read_keys<const COUNT: usize>(rows: &mut [[bool; COUNT]; MIX_EFFECTS], kept: &Value) {
    for (index, row) in rows.iter_mut().enumerate() {
        let own = if kept[0].is_array() { &kept[index] } else { kept };
        for (follow, one) in row.iter_mut().zip(own.as_array().into_iter().flatten()) {
            *follow = one.as_bool().unwrap_or(true);
        }
    }
}

/// Reads a number (clamped to the range).
fn number_in(value: &Value, what: &str, (minimum, maximum): (f64, f64)) -> Result<f64, String> {
    value.as_f64().filter(|number| number.is_finite()).map(|number| number.clamp(minimum, maximum)).ok_or_else(|| format!("{what}: {minimum} … {maximum}"))
}
/// Reads a whole number in `minimum` … `maximum`.
fn whole_in(value: &Value, what: &str, minimum: usize, maximum: usize) -> Result<usize, String> {
    value.as_u64().map(|number| number as usize).filter(|number| (minimum..=maximum).contains(number)).ok_or_else(|| format!("{what}: {minimum} … {maximum}"))
}
/// Reads a switch (true / false / 1 / 0).
fn switch(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(state) => Ok(*state),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}

impl Table {
    /// The table as GET /api/vmix gives it under "video_follow"; vmix.json keeps the same.
    pub fn json(&self) -> Value {
        json!({
            "enabled": self.enabled, "mix_effects": self.mix_effects, "keys": self.keyers, "dsks": self.downstream_keyers,
            "sources": self.rules.iter().enumerate().map(|(position, rule)| json!({
                "source": position + 1, "channel": rule.channel, "on_db": rule.on_level_decibels, "off_db": rule.off_level_decibels,
                "attack_ms": rule.attack_milliseconds, "release_ms": rule.release_milliseconds, "delay_ms": rule.delay_milliseconds,
                "over_run_ms": rule.over_run_milliseconds, "lock_out": rule.locked_out,
            })).collect::<Vec<_>>(),
        })
    }

    /// Reads kept settings over the defaults; a wrong entry keeps its default.
    pub fn from_json(value: &Value) -> Table {
        let mut table = Table { enabled: value["enabled"].as_bool().unwrap_or(false), ..Default::default() };
        for (follow, kept) in table.mix_effects.iter_mut().zip(value["mix_effects"].as_array().into_iter().flatten()) {
            *follow = kept.as_bool().unwrap_or(*follow);
        }
        read_keys(&mut table.keyers, &value["keys"]);
        read_keys(&mut table.downstream_keyers, &value["dsks"]);
        for row in value["sources"].as_array().into_iter().flatten() {
            if let Some(row) = row.as_object() {
                let _ = table.apply(row);
            }
        }
        table
    }

    /// Applies the object posted as {"video_follow": {…}}: {"enabled"}, {"me": m, "follow"} (is M/E m programme),
    /// {"key": k, "follow"} or {"dsk": d, "follow"} (with "me": that M/E's key, else the key of every M/E), or
    /// {"source": n, "channel" | "on_db" | "off_db" | "attack_ms" | "release_ms" | "delay_ms" | "over_run_ms" |
    /// "lock_out"}. An error changes nothing.
    pub fn apply(&mut self, body: &Map<String, Value>) -> Result<(), String> {
        let mut next = self.clone();
        let get = |name: &str| body.get(name).filter(|value| !value.is_null());
        if let Some(value) = get("enabled") {
            next.enabled = switch(value, "enabled")?;
        }
        let mix_effect = get("me").map(|value| whole_in(value, "me", 1, MIX_EFFECTS)).transpose()?;
        let of_it = |index: usize| mix_effect.is_none_or(|number| number == index + 1);
        let follow = || switch(get("follow").unwrap_or(&Value::Null), "follow");
        if let Some(value) = get("key") {
            let (number, on) = (whole_in(value, "key", 1, KEYERS)?, follow()?);
            next.keyers.iter_mut().enumerate().filter(|(index, _)| of_it(*index)).for_each(|(_, keys)| keys[number - 1] = on);
        }
        if let Some(value) = get("dsk") {
            let (number, on) = (whole_in(value, "dsk", 1, DSKS)?, follow()?);
            next.downstream_keyers.iter_mut().enumerate().filter(|(index, _)| of_it(*index)).for_each(|(_, keys)| keys[number - 1] = on);
        }
        if let (Some(number), None, None) = (mix_effect, get("key"), get("dsk")) {
            next.mix_effects[number - 1] = follow()?;
        }
        if let Some(value) = get("source") {
            let rule = &mut next.rules[whole_in(value, "source", 1, TABLE_SOURCES)? - 1];
            if let Some(value) = get("channel") {
                rule.channel = whole_in(value, "channel", 0, CHANNELS)?;
            }
            for (name, field, range) in [
                ("on_db", &mut rule.on_level_decibels, LEVEL_RANGE),
                ("off_db", &mut rule.off_level_decibels, LEVEL_RANGE),
                ("attack_ms", &mut rule.attack_milliseconds, RAMP_RANGE),
                ("release_ms", &mut rule.release_milliseconds, RAMP_RANGE),
                ("delay_ms", &mut rule.delay_milliseconds, DELAY_RANGE),
                ("over_run_ms", &mut rule.over_run_milliseconds, OVER_RUN_RANGE),
            ] {
                if let Some(value) = get(name) {
                    *field = number_in(value, name, range)?;
                }
            }
            if let Some(value) = get("lock_out") {
                rule.locked_out = switch(value, "lock_out")?;
            }
        }
        *self = next;
        Ok(())
    }
}

/// A level as a gain; the bottom of the range is off.
fn gain_of(decibels: f64) -> f64 {
    if decibels <= LEVEL_RANGE.0 { 0.0 } else { 10f64.powf(decibels / 20.0) }
}

/// The gain between OFF and ON at `share` (0 … 1) of the picture, with equal power: at a half, a source that comes in
/// and one that goes out are each 3 decibels down.
pub fn equal_power(rule: &Rule, share: f64) -> f64 {
    let (off, on) = (gain_of(rule.off_level_decibels), gain_of(rule.on_level_decibels));
    (off * off * (1.0 - share) + on * on * share).sqrt()
}

/// A change that waits for its DELAY (and OVER-RUN).
#[derive(Clone, Debug)]
struct Change {
    due: f64,
    share: f64,
    /// the video transition's time, seconds (0: a cut)
    fade_seconds: f64,
}

/// What runs for one source.
#[derive(Clone, Debug, Default)]
struct Running {
    /// the last share that came in
    asked: f64,
    /// where the ramp goes and where it is
    target: f64,
    current: f64,
    /// share per second
    speed: f64,
    waiting: Vec<Change>,
}

/// The ramps, delays and what was last sent to each channel.
#[derive(Clone, Debug, Default)]
pub struct Follower {
    sources: Vec<Running>,
    /// (channel, level in decibels) last sent
    sent: std::collections::BTreeMap<usize, f64>,
    last_step: f64,
}

impl Follower {
    /// Forgets what was sent for `channel`, so the next step sends it again. Why: a send that failed.
    pub fn forget(&mut self, channel: usize) {
        self.sent.remove(&channel);
    }

    /// One step at `now` (seconds): `shares[n - 1]` is how much of source n is in the picture (0 … 1) and
    /// `fade_seconds` is the time of the transition that made a change. Gives the channels to set: (channel, decibels).
    /// A table that is off gives nothing; turned on, it sets each channel at once.
    pub fn step(&mut self, now: f64, table: &Table, shares: &[f64], fade_seconds: f64) -> Vec<(usize, f64)> {
        if !table.enabled {
            *self = Follower::default();
            return Vec::new();
        }
        let share_of = |position: usize| shares.get(position).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        if self.sources.is_empty() {
            self.sources = (0..TABLE_SOURCES).map(|position| {
                let share = share_of(position);
                Running { asked: share, target: share, current: share, ..Default::default() }
            }).collect();
            self.last_step = now;
        }
        let elapsed = (now - self.last_step).max(0.0);
        self.last_step = now;
        for (position, (running, rule)) in self.sources.iter_mut().zip(&table.rules).enumerate() {
            let travel = running.speed * elapsed;
            running.current += (running.target - running.current).clamp(-travel, travel);

            let share = share_of(position);
            if share != running.asked {
                let part_way = share > 0.0 && share < 1.0;
                let over_run = if share < running.asked && !part_way { rule.over_run_milliseconds } else { 0.0 };
                running.asked = share;
                let due = now + (rule.delay_milliseconds + over_run) / 1000.0;
                // a newer change takes the place of those that would come after it (back on air within the OVER-RUN)
                running.waiting.retain(|change| change.due < due);
                running.waiting.push(Change { due, share, fade_seconds });
            }
            while running.waiting.first().is_some_and(|change| change.due <= now + 1e-9) {
                let change = running.waiting.remove(0);
                let rising = change.share > running.current;
                running.target = change.share;
                let milliseconds = if rising { rule.attack_milliseconds } else { rule.release_milliseconds };
                let seconds = (milliseconds / 1000.0).max(change.fade_seconds);
                // the T-bar part way: the sound is where the bar is
                if seconds <= 0.0 || (change.share > 0.0 && change.share < 1.0) {
                    running.current = change.share;
                    running.speed = 0.0;
                } else {
                    running.speed = (change.share - running.current).abs() / seconds;
                }
            }
        }
        // each channel: the loudest of its sources; a LOCK-OUT leaves the whole channel alone
        let mut gains = std::collections::BTreeMap::<usize, f64>::new();
        for (running, rule) in self.sources.iter().zip(&table.rules).filter(|(_, rule)| rule.channel > 0) {
            let gain = gains.entry(rule.channel).or_insert(0.0);
            *gain = gain.max(equal_power(rule, running.current));
        }
        for rule in table.rules.iter().filter(|rule| rule.locked_out) {
            gains.remove(&rule.channel);
            self.sent.remove(&rule.channel);
        }
        let mut levels = Vec::new();
        for (channel, gain) in gains {
            let decibels = if gain <= 0.0 { LEVEL_RANGE.0 } else { ((20.0 * gain.log10()) * 10.0).round().max(LEVEL_RANGE.0 * 10.0) / 10.0 };
            if self.sent.get(&channel) != Some(&decibels) {
                self.sent.insert(channel, decibels);
                levels.push((channel, decibels));
            }
        }
        levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Source n on channel n, ON at 0 decibels, OFF silent, no ramps.
    fn table() -> Table {
        let mut table = Table { enabled: true, ..Default::default() };
        for (position, rule) in table.rules.iter_mut().enumerate() {
            *rule = Rule { channel: position + 1, attack_milliseconds: 0.0, release_milliseconds: 0.0, ..Default::default() };
        }
        table
    }
    fn on_air(sources: &[(usize, f64)]) -> Vec<f64> {
        let mut shares = vec![0.0; TABLE_SOURCES];
        for (source, share) in sources {
            shares[source - 1] = *share;
        }
        shares
    }

    /// Every one of the 64 sources drives its own channel up on air and down off air.
    #[test]
    fn all_64_sources_follow() {
        let (table, mut follower) = (table(), Follower::default());
        let first = follower.step(0.0, &table, &on_air(&[]), 0.0);
        assert_eq!(first.len(), 64);
        assert!(first.iter().all(|(_, decibels)| *decibels == -80.0));
        for source in 1..=64 {
            let levels = follower.step(source as f64, &table, &on_air(&[(source, 1.0)]), 0.0);
            assert!(levels.contains(&(source, 0.0)), "{source}: {levels:?}");
            assert!(source == 1 || levels.contains(&(source - 1, -80.0)), "{source}: {levels:?}");
            assert_eq!(levels.len(), if source == 1 { 1 } else { 2 });
        }
    }

    /// Half way on the T-bar both sources are 3 decibels down; the ramp times do not hold the bar back.
    #[test]
    fn transition_bar_is_equal_power() {
        let mut table = table();
        table.rules[1].attack_milliseconds = 1000.0;
        let mut follower = Follower::default();
        follower.step(0.0, &table, &on_air(&[(1, 1.0)]), 0.0);
        assert_eq!(follower.step(0.1, &table, &on_air(&[(1, 0.5), (2, 0.5)]), 0.0), [(1, -3.0), (2, -3.0)]);
    }

    /// DELAY holds the change; ATTACK and RELEASE ramp it; AUTO makes the ramp at least as long as the video fade.
    #[test]
    fn delay_and_ramps() {
        let mut table = table();
        table.rules[0].delay_milliseconds = 100.0;
        table.rules[0].attack_milliseconds = 100.0;
        let mut follower = Follower::default();
        follower.step(0.0, &table, &on_air(&[]), 0.0);
        assert!(follower.step(1.0, &table, &on_air(&[(1, 1.0)]), 0.0).is_empty(), "the DELAY");
        assert!(follower.step(1.1, &table, &on_air(&[(1, 1.0)]), 0.0).is_empty(), "the ramp starts");
        assert_eq!(follower.step(1.15, &table, &on_air(&[(1, 1.0)]), 0.0), [(1, -3.0)]);
        assert_eq!(follower.step(1.3, &table, &on_air(&[(1, 1.0)]), 0.0), [(1, 0.0)]);
        // source 2 with an AUTO of one second
        follower.step(2.0, &table, &on_air(&[(2, 1.0)]), 1.0);
        let levels = follower.step(2.5, &table, &on_air(&[(2, 1.0)]), 1.0);
        assert!(levels.contains(&(2, -3.0)), "{levels:?}");
    }

    /// OVER-RUN keeps the sound after the picture left; back on air within it, nothing moves. LOCK-OUT sends nothing.
    #[test]
    fn over_run_and_lock_out() {
        let mut table = table();
        table.rules[0].over_run_milliseconds = 500.0;
        table.rules[1].locked_out = true;
        let mut follower = Follower::default();
        follower.step(0.0, &table, &on_air(&[(1, 1.0)]), 0.0);
        assert!(follower.step(1.0, &table, &on_air(&[(2, 1.0)]), 0.0).is_empty());
        assert!(follower.step(1.2, &table, &on_air(&[(1, 1.0)]), 0.0).is_empty());
        assert!(follower.step(3.0, &table, &on_air(&[(1, 1.0)]), 0.0).is_empty());
        follower.step(4.0, &table, &on_air(&[]), 0.0);
        assert_eq!(follower.step(4.5, &table, &on_air(&[]), 0.0), [(1, -80.0)]);
    }

    /// Two sources on one channel: the channel stays up while either is on air. A wrong body changes nothing.
    #[test]
    fn shared_channel_and_bad_body() {
        let mut table = table();
        table.apply(json!({"source": 2, "channel": 1}).as_object().unwrap()).unwrap();
        let mut follower = Follower::default();
        follower.step(0.0, &table, &on_air(&[(1, 1.0)]), 0.0);
        assert!(follower.step(1.0, &table, &on_air(&[(2, 1.0)]), 0.0).is_empty());
        let before = table.clone();
        assert!(table.apply(json!({"source": 3, "channel": 4, "on_db": "loud"}).as_object().unwrap()).is_err());
        assert!(table.apply(json!({"source": 65}).as_object().unwrap()).is_err());
        assert_eq!(table, before);
        assert_eq!(Table::from_json(&table.json()), table);
    }
}
