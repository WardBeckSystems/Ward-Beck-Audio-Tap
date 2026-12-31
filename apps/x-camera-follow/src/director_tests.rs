// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rules of the director, with made-up times. Input 1: HOST, 2: GUEST, 9: wide, 8: slate.

use super::*;

const WIDE: u16 = 9;
const SLATE: u16 = 8;
/// The time between two looks.
const LOOK: u64 = 40;

fn rules() -> Rules {
    Rules { wide: WIDE, slate: SLATE, minimum_shot: Duration::from_secs(3), hold: Duration::from_secs(2), wide_every: Duration::ZERO, two_talkers_wide: true }
}

/// A studio with a switcher that obeys, and a director that looks at it.
struct Studio {
    director: Director,
    rules: Rules,
    now: Duration,
    microphones: [Microphone; MICROPHONES],
    buses: Buses,
    obeys: bool,
    switcher_there: bool,
    microphones_there: bool,
    controller: bool,
    orders: Vec<(Duration, Order)>,
    events: Vec<Event>,
}

impl Studio {
    /// AUTO is on, the wide shot is on programme, two microphones are open.
    fn new() -> Studio {
        let mut studio = Studio::with_auto_off();
        studio.look();
        assert_eq!(studio.director.switch_on(studio.now), Some(Event::AutoOn));
        studio
    }

    fn with_auto_off() -> Studio {
        let mut microphones = [Microphone::default(); MICROPHONES];
        microphones[0] = Microphone { input: 1, talking: false, open: true };
        microphones[1] = Microphone { input: 2, talking: false, open: true };
        Studio { director: Director::default(), rules: rules(), now: Duration::from_secs(100), microphones, buses: Buses { program: WIDE, preview: 5, in_transition: false }, obeys: true, switcher_there: true,
            microphones_there: true, controller: true, orders: Vec::new(), events: Vec::new() }
    }

    fn look(&mut self) {
        let view = View { microphones: self.microphones_there.then_some(self.microphones), switcher: self.switcher_there.then_some(self.buses), controller: self.controller };
        let (orders, events) = self.director.step(self.now, &view, &self.rules);
        for order in orders {
            self.orders.push((self.now, order));
            if self.obeys {
                match order {
                    Order::Preview(source) => self.buses.preview = source,
                    Order::Cut => std::mem::swap(&mut self.buses.program, &mut self.buses.preview),
                }
            }
        }
        self.events.extend(events);
        self.now += Duration::from_millis(LOOK);
    }

    fn run(&mut self, milliseconds: u64) {
        for _ in 0..milliseconds / LOOK {
            self.look();
        }
    }

    fn talk(&mut self, host: bool, guest: bool) {
        self.microphones[0].talking = host;
        self.microphones[1].talking = guest;
    }

    fn cuts(&self) -> Vec<Duration> {
        self.orders.iter().filter(|(_, order)| *order == Order::Cut).map(|(at, _)| *at).collect()
    }

    /// AUTO is off for `reason`, and no order follows whatever happens.
    fn is_stopped(&mut self, reason: Stop) {
        assert!(!self.director.is_on());
        assert_eq!(self.events.iter().filter(|event| matches!(event, Event::AutoOff(_))).collect::<Vec<_>>(), [&Event::AutoOff(reason)]);
        let (orders, program) = (self.orders.len(), self.buses.program);
        (self.switcher_there, self.microphones_there, self.controller, self.obeys) = (true, true, true, true);
        self.buses.in_transition = false;
        self.talk(true, false);
        self.run(10_000);
        self.talk(false, true);
        self.run(10_000);
        assert_eq!((self.orders.len(), self.buses.program), (orders, program), "the shot stays");
        assert!(!self.director.is_on(), "AUTO does not come back by itself");
    }

    /// Runs until the director is in the phase that `wanted` tells.
    fn until(&mut self, wanted: impl Fn(Phase) -> bool) {
        for _ in 0..1000 {
            if wanted(self.director.phase()) {
                return;
            }
            self.look();
        }
        panic!("not reached: {:?}", self.director.phase());
    }
}

#[test]
fn the_shot_follows_the_talker_by_preview_then_cut() {
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.run(4000);
    assert_eq!(studio.orders.iter().map(|(_, order)| *order).collect::<Vec<_>>(), [Order::Preview(1), Order::Cut]);
    assert_eq!(studio.buses.program, 1);
    studio.talk(false, true);
    studio.run(4000);
    assert_eq!(studio.buses.program, 2);
    assert!(studio.events.contains(&Event::Shot { input: 2, by_director: true }));
    assert!(studio.director.is_on());
}

#[test]
fn no_cut_is_faster_than_the_minimum_shot_time() {
    let mut studio = Studio::new();
    let start = studio.now;
    for turn in 0..60 {
        studio.talk(turn % 2 == 0, turn % 2 == 1);
        studio.run(700);
    }
    let cuts = studio.cuts();
    assert!(cuts.len() > 5, "{cuts:?}");
    assert!(cuts[0] - start >= studio.rules.minimum_shot, "also the first");
    for pair in cuts.windows(2) {
        assert!(pair[1] - pair[0] >= studio.rules.minimum_shot, "{pair:?}");
    }
}

#[test]
fn a_cough_takes_no_shot() {
    let mut studio = Studio::new();
    studio.run(5000);
    studio.talk(true, false);
    studio.run(200);
    studio.talk(false, false);
    studio.run(1000);
    assert!(studio.orders.is_empty());
}

#[test]
fn the_shot_holds_after_speech_then_goes_wide_or_to_the_slate() {
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.run(8000);
    studio.talk(false, false);
    studio.run(1900);
    assert_eq!(studio.buses.program, 1, "within the hold time");
    studio.run(400);
    assert_eq!(studio.buses.program, WIDE);
    (studio.microphones[0].open, studio.microphones[1].open) = (false, false);
    studio.run(4000);
    assert_eq!(studio.buses.program, SLATE, "no microphone is open");
    studio.rules.slate = 0;
    studio.run(4000);
    assert_eq!(studio.buses.program, WIDE, "no slate is set");
    studio.rules.wide = 0;
    studio.talk(true, false);
    studio.microphones[0].open = true;
    studio.run(8000);
    studio.talk(false, false);
    studio.run(8000);
    assert_eq!(studio.buses.program, 1, "no wide shot is set: the shot stays");
}

#[test]
fn a_closed_microphone_takes_no_shot() {
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.microphones[0].open = false;
    studio.run(8000);
    assert!(studio.orders.is_empty());
}

#[test]
fn a_fader_start_takes_the_shot_when_nobody_talks() {
    let mut studio = Studio::new();
    studio.microphones[1].open = false;
    studio.run(5000);
    studio.microphones[1].open = true;
    studio.run(200);
    assert_eq!(studio.buses.program, 2);
    assert!(studio.events.contains(&Event::FaderStart(1)));
    // and not while another person talks
    studio.talk(true, false);
    studio.microphones[1].open = false;
    studio.run(4000);
    studio.microphones[1].open = true;
    studio.run(4000);
    assert_eq!(studio.buses.program, 1);
}

#[test]
fn two_talkers_go_wide_and_a_change_of_talker_does_not() {
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.run(8000);
    studio.talk(true, true); // the speech gate of the host stays open for a moment
    studio.run(600);
    studio.talk(false, true);
    studio.run(200);
    assert_eq!(studio.buses.program, 2, "straight to the guest");
    studio.run(4000);
    studio.talk(true, true);
    studio.run(1500);
    assert_eq!(studio.buses.program, WIDE);
    // without the rule: who has the shot keeps it
    studio.rules.two_talkers_wide = false;
    studio.talk(false, true);
    studio.run(4000);
    studio.talk(true, true);
    studio.run(8000);
    assert_eq!(studio.buses.program, 2);
}

#[test]
fn two_talkers_on_one_camera_are_one_shot() {
    let mut studio = Studio::new();
    studio.microphones[1].input = 1;
    studio.talk(true, true);
    studio.run(8000);
    assert_eq!(studio.buses.program, 1);
}

#[test]
fn a_long_close_shot_goes_wide_and_comes_back() {
    let mut studio = Studio::new();
    studio.rules.wide_every = Duration::from_secs(10);
    studio.talk(true, false);
    studio.run(4000);
    assert_eq!(studio.buses.program, 1);
    studio.run(10_000);
    assert_eq!(studio.buses.program, WIDE);
    studio.run(3000);
    assert_eq!(studio.buses.program, 1);
}

#[test]
fn a_manual_cut_wins_in_each_phase() {
    let phases: [fn(Phase) -> bool; 3] = [|phase| phase == Phase::Watching, |phase| matches!(phase, Phase::Previewing { .. }), |phase| matches!(phase, Phase::Cutting { .. })];
    for phase in phases {
        let mut studio = Studio::new();
        studio.talk(true, false);
        studio.obeys = false;
        if phase(Phase::Cutting { target: 1, since: Duration::ZERO }) {
            studio.until(|phase| matches!(phase, Phase::Previewing { .. }));
            studio.buses.preview = 1;
        }
        studio.until(phase);
        studio.buses.program = 6;
        studio.look();
        assert!(studio.events.contains(&Event::Shot { input: 6, by_director: false }));
        studio.is_stopped(Stop::ManualCut);
    }
}

#[test]
fn a_manual_transition_wins_before_it_ends() {
    let mut studio = Studio::new();
    studio.buses.in_transition = true;
    studio.look();
    studio.is_stopped(Stop::ManualCut);
}

#[test]
fn a_cut_back_between_preview_and_cut_wins() {
    // the operator presses CUT just before the director's cut arrives: the two cuts cancel each other
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.until(|phase| matches!(phase, Phase::Cutting { .. }));
    studio.buses = Buses { program: WIDE, preview: 1, in_transition: false };
    studio.obeys = false;
    studio.run(1200);
    studio.is_stopped(Stop::SwitcherSilent);
}

#[test]
fn a_lost_switcher_stops_auto_in_each_phase() {
    for previewing in [false, true] {
        let mut studio = Studio::new();
        studio.talk(true, false);
        studio.obeys = false;
        if previewing {
            studio.until(|phase| matches!(phase, Phase::Previewing { .. }));
        }
        let orders = studio.orders.len();
        studio.switcher_there = false;
        studio.run(900);
        assert!(studio.director.is_on(), "one missed answer is not a loss");
        assert_eq!(studio.orders.len(), orders, "no order while it does not answer");
        studio.run(200);
        studio.is_stopped(Stop::SwitcherLost);
    }
}

#[test]
fn lost_microphones_and_a_lost_controller_stop_auto() {
    let mut studio = Studio::new();
    studio.microphones_there = false;
    studio.run(1200);
    studio.is_stopped(Stop::MicrophonesLost);
    let mut studio = Studio::new();
    studio.controller = false;
    studio.look();
    studio.is_stopped(Stop::ControllerLost);
}

#[test]
fn no_cut_goes_out_before_the_preview_is_confirmed() {
    let mut studio = Studio::new();
    studio.talk(true, false);
    studio.obeys = false;
    studio.until(|phase| matches!(phase, Phase::Previewing { .. }));
    studio.run(500);
    assert!(studio.orders.len() > 1, "the preview order goes again");
    assert!(studio.orders.iter().all(|(_, order)| *order == Order::Preview(1)));
    studio.run(1000);
    studio.is_stopped(Stop::SwitcherSilent);
}

#[test]
fn a_restart_leaves_auto_off() {
    let mut studio = Studio::with_auto_off();
    studio.talk(true, false);
    studio.run(10_000);
    assert!(studio.orders.is_empty() && !studio.director.is_on());
    // the log still sees the operator's cuts
    studio.buses.program = 4;
    studio.look();
    assert_eq!(studio.events.last(), Some(&Event::Shot { input: 4, by_director: false }));
}

#[test]
fn the_auto_key_and_another_switcher_stop_auto() {
    let mut studio = Studio::new();
    assert_eq!(studio.director.switch_off(Stop::Operator), Some(Event::AutoOff(Stop::Operator)));
    assert_eq!(studio.director.switch_off(Stop::Operator), None);
    studio.director.switch_on(studio.now);
    assert_eq!(studio.director.forget_switcher(), Some(Event::AutoOff(Stop::SettingsChanged)));
}
