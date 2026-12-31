// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The user's choice about the site update, kept in `tap.json` as
//! `"site_update": {"never": false, "later_until": 0, "channel": "latest"}`.
//!
//! Why a separate file: to keep the choice is one job. "Later" hides the prompt for one day; "never" for good, until
//! the user changes `tap.json`. The channel is the release that the check follows: `latest` (the default) or
//! `nightly`.

use serde_json::{json, Value};

/// One day in seconds. Why: "later" asks again the next day, and the check runs once a day.
pub const DAY_SECONDS: f64 = 86_400.0;

/// The release that the check follows. Why: a plant takes the tagged release; a tester can follow the nightly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Latest,
    Nightly,
}

impl Channel {
    /// Gives the name ("latest" or "nightly"). Why: the JSON (JavaScript Object Notation) and tap.json use it.
    pub fn name(self) -> &'static str {
        match self {
            Channel::Latest => "latest",
            Channel::Nightly => "nightly",
        }
    }
    /// Parses "latest" or "nightly". Why: tap.json and POST {channel}.
    pub fn parse(text: &str) -> Option<Channel> {
        match text.trim().to_ascii_lowercase().as_str() {
            "latest" => Some(Channel::Latest),
            "nightly" => Some(Channel::Nightly),
            _ => None,
        }
    }
}

/// The saved choice. Why: the check and the prompt read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub never: bool,
    pub later_until: f64,
    pub channel: Channel,
}

impl Default for Choice {
    /// Asks, now, and follows `latest`. Why: a new install shows a newer site at once.
    fn default() -> Choice {
        Choice { never: false, later_until: 0.0, channel: Channel::Latest }
    }
}

impl Choice {
    /// Reads the choice from the `site_update` value of tap.json; missing keys get the defaults.
    /// Why: load and the tests use it.
    pub fn from_json(saved: &Value) -> Choice {
        let defaults = Choice::default();
        Choice {
            never: saved["never"].as_bool().unwrap_or(defaults.never),
            later_until: saved["later_until"].as_f64().unwrap_or(defaults.later_until),
            channel: saved["channel"].as_str().and_then(Channel::parse).unwrap_or(defaults.channel),
        }
    }
    /// Gives the value to save in tap.json. Why: save writes it.
    pub fn to_json(self) -> Value {
        json!({"never": self.never, "later_until": self.later_until, "channel": self.channel.name()})
    }
    /// Tells if the prompt may show at `now`: not "never", and not within a day of "later".
    /// Why: the prompt asks only when the user has not put it off.
    pub fn asks(self, now: f64) -> bool {
        !self.never && now >= self.later_until
    }
    /// Gives the choice after "later" at `now`: ask again in one day. Why: POST {do: later}.
    pub fn later(self, now: f64) -> Choice {
        Choice { later_until: now + DAY_SECONDS, ..self }
    }
}

/// Reads the choice from tap.json. Why: the check and the routes read it each time, so a hand edit counts.
pub fn load() -> Choice {
    Choice::from_json(wbs_common::profile::configuration().rest.get("site_update").unwrap_or(&Value::Null))
}

/// Saves the choice in tap.json. Why: the choice stays after a restart.
pub fn save(choice: Choice) -> Result<(), String> {
    wbs_common::profile::set_key("site_update", choice.to_json())
}

/// Gives the time now in Unix seconds; `WBS_SITE_UPDATE_NOW` (Unix seconds) fakes it.
/// Why: a tester checks "later asks again the next day" without a wait of one day.
pub fn now() -> f64 {
    std::env::var("WBS_SITE_UPDATE_NOW").ok().and_then(|text| text.trim().parse().ok()).unwrap_or_else(wbs_common::now_seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_asks_again_the_next_day_and_never_stays() {
        let choice = Choice::default();
        assert!(choice.asks(1000.0), "a new install asks");
        let later = choice.later(1000.0);
        assert!(!later.asks(1000.0 + DAY_SECONDS - 1.0), "later: quiet for the rest of the day");
        assert!(later.asks(1000.0 + DAY_SECONDS), "later: asks again the next day");
        let never = Choice { never: true, ..choice };
        assert!(!never.asks(1e12), "never: never asks");
    }

    #[test]
    fn json_round_trip_and_defaults() {
        let choice = Choice { never: true, later_until: 5.0, channel: Channel::Nightly };
        assert_eq!(Choice::from_json(&choice.to_json()), choice);
        assert_eq!(Choice::from_json(&Value::Null), Choice::default());
        assert_eq!(Choice::from_json(&json!({"channel": "beta"})).channel, Channel::Latest, "an unknown channel is latest");
    }
}
