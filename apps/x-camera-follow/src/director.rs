// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The director: the rules that choose a shot. A pure state machine: it has no clock, no thread and no network. The
//! caller gives the time and what it sees; `step` gives the orders for the switcher and what happened.
//!
//! Why a separate file: each rule can be tested with times that the test makes up.
//!
//! The rules, in this order:
//! 1. A cut or a transition that the director did not order is a manual cut. AUTO goes off.
//! 2. A switcher, a microphone source or a controller that is lost: AUTO goes off and the shot stays.
//! 3. No cut before the shot is as old as the minimum shot time. A cut goes out only after the switcher says that the
//!    wanted input is on preview. Why: the network can lose a packet, and a cut after a lost preview shows the wrong
//!    input.
//! 4. One person talks: their input. Two or more on different inputs, for `TOGETHER_CONFIRMED`: the wide shot, if set.
//! 5. Nobody talks: the shot stays for the hold time. A fader that starts then takes the shot. After the hold time: the
//!    slate when no microphone is open, else the wide shot. What is not set (input 0) is passed over.
//! 6. A close shot as old as the "wide every" time: the wide shot, for one minimum shot time.

use std::time::Duration;

/// The number of microphones: the inputs of the A566 automatic mixer.
pub const MICROPHONES: usize = 8;
/// Speech must last this long to take a shot. Why: a cough must not cut.
pub const SPEECH_CONFIRMED: Duration = Duration::from_millis(300);
/// Two persons must talk together this long for the wide shot. Why: the speech gate stays open 0.25 seconds after the
/// last word, so each change of talker looks like two talkers for a moment.
pub const TOGETHER_CONFIRMED: Duration = Duration::from_secs(1);
/// The preview order goes again after this time without a confirmation. Why: a lost packet. It is safe to repeat.
const PREVIEW_AGAIN: Duration = Duration::from_millis(250);
/// No confirmation from the switcher after this time: AUTO goes off. The cut order never goes again. Why: a second cut
/// would take the shot back.
pub const CONFIRMATION_LIMIT: Duration = Duration::from_secs(1);
/// No answer for this time: the switcher or the microphones are lost.
pub const LOST_AFTER: Duration = Duration::from_secs(1);

/// What the operator sets. Input 0: not set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub wide: u16,
    pub slate: u16,
    pub minimum_shot: Duration,
    pub hold: Duration,
    /// zero: never
    pub wide_every: Duration,
    pub two_talkers_wide: bool,
}

/// One microphone now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Microphone {
    /// the switcher input that shows this person (0: none, the microphone is passed over)
    pub input: u16,
    /// the speech gate
    pub talking: bool,
    /// not muted, and its fader (if it has one) is open
    pub open: bool,
}

/// The mix effect bus that the director drives, as the switcher tells it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Buses {
    pub program: u16,
    pub preview: u16,
    pub in_transition: bool,
}

/// What the caller sees now. None: no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub microphones: Option<[Microphone; MICROPHONES]>,
    pub switcher: Option<Buses>,
    /// the page that switched AUTO on is still there
    pub controller: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Preview(u16),
    Cut,
}

/// Why AUTO went off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Operator,
    ManualCut,
    SwitcherLost,
    SwitcherSilent,
    MicrophonesLost,
    ControllerLost,
    SettingsChanged,
}

impl Stop {
    /// The words for the log and the face.
    pub fn words(self) -> &'static str {
        match self {
            Stop::Operator => "AUTO KEY",
            Stop::ManualCut => "MANUAL CUT",
            Stop::SwitcherLost => "SWITCHER LOST",
            Stop::SwitcherSilent => "SWITCHER DID NOT OBEY",
            Stop::MicrophonesLost => "MICROPHONES LOST",
            Stop::ControllerLost => "CONTROLLER LOST",
            Stop::SettingsChanged => "SWITCHER CHANGED",
        }
    }
}

/// What happened, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    AutoOn,
    AutoOff(Stop),
    /// a new input is on programme
    Shot { input: u16, by_director: bool },
    TalkStart(usize),
    TalkEnd(usize),
    FaderStart(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Off,
    /// AUTO is on and no order is under way
    Watching,
    /// the preview order went out
    Previewing { target: u16, since: Duration, sent: Duration },
    /// the cut order went out
    Cutting { target: u16, since: Duration },
}

impl Phase {
    pub fn words(self) -> &'static str {
        match self {
            Phase::Off => "off",
            Phase::Watching => "watching",
            Phase::Previewing { .. } => "preview",
            Phase::Cutting { .. } => "cut",
        }
    }
}

/// The speech of one microphone over time.
#[derive(Clone, Copy, Debug, Default)]
struct Talker {
    input: u16,
    talks_since: Option<Duration>,
    /// None: not seen yet
    open: Option<bool>,
}

#[derive(Debug)]
pub struct Director {
    phase: Phase,
    talkers: [Talker; MICROPHONES],
    /// when two or more inputs began to talk together
    together_since: Option<Duration>,
    last_speech: Option<Duration>,
    /// the input of the newest fader start, until a person talks or the hold time ends
    fader_start: Option<(u16, Duration)>,
    /// the input on programme as the switcher last told it
    program: Option<u16>,
    shot_since: Duration,
    microphones_missing: Option<Duration>,
    switcher_missing: Option<Duration>,
}

impl Default for Director {
    /// AUTO is off. Why: a restart must never cut.
    fn default() -> Director {
        Director {
            phase: Phase::Off,
            talkers: Default::default(),
            together_since: None,
            last_speech: None,
            fader_start: None,
            program: None,
            shot_since: Duration::ZERO,
            microphones_missing: None,
            switcher_missing: None,
        }
    }
}

/// Tells if `missing` has lasted `LOST_AFTER`; keeps its start.
fn lost(missing: &mut Option<Duration>, answered: bool, now: Duration) -> bool {
    if answered {
        *missing = None;
        return false;
    }
    now.saturating_sub(*missing.get_or_insert(now)) >= LOST_AFTER
}

impl Director {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_on(&self) -> bool {
        self.phase != Phase::Off
    }

    /// How long the shot on programme has been there, as far as the director saw it.
    pub fn shot_age(&self, now: Duration) -> Option<Duration> {
        self.program.map(|_| now.saturating_sub(self.shot_since))
    }

    /// The AUTO key goes on. The shot counts as new. Why: its true age is not known, and the first cut must not be too
    /// early.
    pub fn switch_on(&mut self, now: Duration) -> Option<Event> {
        if self.is_on() {
            return None;
        }
        self.phase = Phase::Watching;
        self.shot_since = now;
        (self.microphones_missing, self.switcher_missing) = (None, None);
        Some(Event::AutoOn)
    }

    /// AUTO goes off; the shot stays.
    pub fn switch_off(&mut self, reason: Stop) -> Option<Event> {
        if !self.is_on() {
            return None;
        }
        self.phase = Phase::Off;
        Some(Event::AutoOff(reason))
    }

    /// Another switcher or mix effect: what was on programme there says nothing now.
    pub fn forget_switcher(&mut self) -> Option<Event> {
        self.program = None;
        self.switch_off(Stop::SettingsChanged)
    }

    /// Takes what the caller sees at `now`. Gives the orders for the switcher, in order, and what happened.
    pub fn step(&mut self, now: Duration, view: &View, rules: &Rules) -> (Vec<Order>, Vec<Event>) {
        let (mut orders, mut events) = (Vec::new(), Vec::new());
        if let Some(microphones) = &view.microphones {
            self.listen(now, microphones, &mut events);
        }
        if let Some(buses) = &view.switcher {
            self.watch_program(now, buses, &mut events);
        }
        if let Some(reason) = self.reason_to_stop(now, view) {
            events.extend(self.switch_off(reason));
        }
        // with one of the two missing for a moment, no order goes out
        if let (true, Some(buses), Some(_)) = (self.is_on(), &view.switcher, &view.microphones) {
            match self.direct(now, buses, rules) {
                Ok(order) => orders.extend(order),
                Err(reason) => events.extend(self.switch_off(reason)),
            }
        }
        (orders, events)
    }

    fn reason_to_stop(&mut self, now: Duration, view: &View) -> Option<Stop> {
        let switcher_lost = lost(&mut self.switcher_missing, view.switcher.is_some(), now);
        let microphones_lost = lost(&mut self.microphones_missing, view.microphones.is_some(), now);
        if switcher_lost {
            Some(Stop::SwitcherLost)
        } else if microphones_lost {
            Some(Stop::MicrophonesLost)
        } else {
            (!view.controller).then_some(Stop::ControllerLost)
        }
    }

    /// Keeps who talks and since when.
    fn listen(&mut self, now: Duration, microphones: &[Microphone; MICROPHONES], events: &mut Vec<Event>) {
        for (place, (talker, microphone)) in self.talkers.iter_mut().zip(microphones).enumerate() {
            talker.input = microphone.input;
            let talks = microphone.talking && microphone.open;
            match (talks, talker.talks_since) {
                (true, None) => {
                    talker.talks_since = Some(now);
                    events.push(Event::TalkStart(place));
                }
                (false, Some(_)) => {
                    talker.talks_since = None;
                    events.push(Event::TalkEnd(place));
                }
                _ => {}
            }
            if microphone.input != 0 && talks {
                self.last_speech = Some(now);
                self.fader_start = None;
            }
            // the first look is not a start: the fader was open before
            if microphone.open && talker.open == Some(false) {
                events.push(Event::FaderStart(place));
                if microphone.input != 0 {
                    self.fader_start = Some((microphone.input, now));
                }
            }
            talker.open = Some(microphone.open);
        }
        let together = self.talking_inputs(now).len() > 1;
        self.together_since = if together { self.together_since.or(Some(now)) } else { None };
    }

    /// The different inputs of the persons whose speech is confirmed, the one who began first in front.
    fn talking_inputs(&self, now: Duration) -> Vec<u16> {
        let mut talking: Vec<(Duration, u16)> = self.talkers.iter().filter(|talker| talker.input != 0)
            .filter_map(|talker| talker.talks_since.filter(|since| now.saturating_sub(*since) >= SPEECH_CONFIRMED).map(|since| (since, talker.input))).collect();
        talking.sort();
        let mut inputs = Vec::new();
        for (_, input) in talking {
            if !inputs.contains(&input) {
                inputs.push(input);
            }
        }
        inputs
    }

    /// Sees each change of programme. One that the director did not order is a manual cut.
    fn watch_program(&mut self, now: Duration, buses: &Buses, events: &mut Vec<Event>) {
        let before = self.program.replace(buses.program);
        let changed = before.is_some_and(|before| before != buses.program);
        let ordered = matches!(self.phase, Phase::Cutting { target, .. } if target == buses.program);
        if changed {
            self.shot_since = now;
            events.push(Event::Shot { input: buses.program, by_director: ordered });
        }
        if ordered {
            self.phase = Phase::Watching;
        } else if changed || (buses.in_transition && !matches!(self.phase, Phase::Cutting { .. })) {
            // while the director's own cut is under way, a switcher may say "in transition" for a moment
            events.extend(self.switch_off(Stop::ManualCut));
        }
    }

    /// The input that the rules want now; None: the shot that is there stays.
    fn wanted(&self, now: Duration, program: u16, rules: &Rules) -> Option<u16> {
        let set = |input: u16| (input != 0).then_some(input);
        let talking = self.talking_inputs(now);
        match talking.as_slice() {
            [] => {
                let within_hold = |since: Duration| now.saturating_sub(since) < rules.hold;
                if let Some((input, _)) = self.fader_start.filter(|(_, since)| within_hold(*since)) {
                    return Some(input);
                }
                if self.last_speech.is_some_and(within_hold) {
                    return None;
                }
                let anyone_open = self.talkers.iter().any(|talker| talker.input != 0 && talker.open == Some(true));
                if anyone_open { set(rules.wide) } else { set(rules.slate).or(set(rules.wide)) }
            }
            [input] => Some(*input),
            inputs => match set(rules.wide).filter(|_| rules.two_talkers_wide) {
                Some(wide) => self.together_since.is_some_and(|since| now.saturating_sub(since) >= TOGETHER_CONFIRMED).then_some(wide),
                None => (!inputs.contains(&program)).then_some(inputs[0]),
            },
        }
    }

    /// The input that must be on programme: what the rules want, or the wide shot when a close shot is old enough.
    pub fn target(&self, now: Duration, rules: &Rules) -> Option<u16> {
        let program = self.program?;
        let wanted = self.wanted(now, program, rules).unwrap_or(program);
        let close = program != rules.wide && program != rules.slate;
        let old = !rules.wide_every.is_zero() && now.saturating_sub(self.shot_since) >= rules.wide_every;
        Some(if wanted == program && close && old && rules.wide != 0 { rules.wide } else { wanted })
    }

    /// The next order while AUTO is on.
    fn direct(&mut self, now: Duration, buses: &Buses, rules: &Rules) -> Result<Option<Order>, Stop> {
        let target = self.target(now, rules).unwrap_or(buses.program);
        let waited = |since: Duration| now.saturating_sub(since) >= CONFIRMATION_LIMIT;
        match self.phase {
            Phase::Off => Ok(None),
            Phase::Cutting { since, .. } => if waited(since) { Err(Stop::SwitcherSilent) } else { Ok(None) },
            _ if target == buses.program || now.saturating_sub(self.shot_since) < rules.minimum_shot => {
                self.phase = Phase::Watching;
                Ok(None)
            }
            _ if target == buses.preview => {
                self.phase = Phase::Cutting { target, since: now };
                Ok(Some(Order::Cut))
            }
            Phase::Previewing { target: asked, since, sent } if asked == target => {
                if waited(since) {
                    return Err(Stop::SwitcherSilent);
                }
                if now.saturating_sub(sent) < PREVIEW_AGAIN {
                    return Ok(None);
                }
                self.phase = Phase::Previewing { target, since, sent: now };
                Ok(Some(Order::Preview(target)))
            }
            Phase::Watching | Phase::Previewing { .. } => {
                self.phase = Phase::Previewing { target, since: now, sent: now };
                Ok(Some(Order::Preview(target)))
            }
        }
    }
}

#[cfg(test)]
#[path = "director_tests.rs"]
mod tests;
