// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The control of the players: load, play, stop, seek, loop, MATCH and the comparison.
//!
//! What it does takes two steps when a player must start: the reading thread reads ahead, and [`Bank::settle`] then gives
//! the start to the audio thread, at a sample of the media clock a moment from now. Players that start together get one
//! sample, in one mail.

use crate::audio::AudioSide;
use crate::library::{self, not_possible, Locate, Programme, ProgrammeFacts, Refused, Request};
use crate::mail::{lock, Mail, Order};
use crate::matching::{compared_loudness, factor, stored_levels};
use crate::reading::{Desk, Job, Reading};
use crate::status::{BankStatus, CompareStatus, MatchStatus, PlayerStatus};
use crate::stream::{Motion, Route, Stream, Turn};
use crate::wave::BeforeRead;
use crate::{BUS_RATE, LEAST_LOOP, MOST_CHANNELS, MOST_PLAYERS};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use wbs_fault_detectors::matched::{Levels, Match};

/// The time from the order to the first sample: 60 milliseconds. Why: the audio thread must find the mail before it, also
/// when it rests.
const LEAD: u64 = BUS_RATE as u64 * 60 / 1000;
/// The time in which a loop that is set while the player plays is read: a quarter of a second.
const LOOP_LEAD: u64 = BUS_RATE as u64 / 4;
/// No player is chosen in the comparison.
const NOBODY: usize = usize::MAX;

/// What a program gives a bank.
pub struct Settings {
    pub player_count: usize,
    /// The channels of each player and of the comparison.
    pub channel_count: usize,
    /// The media clock now, in samples at [`BUS_RATE`].
    pub clock: fn() -> u64,
    /// Where the recording with a UUID (Universally Unique Identifier) is now. More than one path: copies of one file.
    pub locate: Locate,
    /// The folder of the stored profiles (`wbs_audio_profile::store_profile`).
    pub profiles: PathBuf,
}

/// The first and the last sample of a loop, both included. None: no loop.
pub type Loop = Option<(u64, u64)>;

/// What the control and the audio thread both have.
pub(crate) struct Shared {
    pub mail: Mail,
    pub late: Vec<AtomicU64>,
    pub stalls: AtomicU64,
    /// The player that is heard in the comparison.
    pub chosen: AtomicUsize,
}

/// Whether a player is to roll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Rest,
    /// It starts with the others of this group, when all of them can.
    Start(u64),
    /// The audio thread has the order.
    Ordered,
}

struct Loaded {
    facts: ProgrammeFacts,
    levels: Result<Levels, String>,
    stream: Arc<Stream>,
    /// The loop, from the first sample of the programme.
    turn: Option<Turn>,
}

struct Deck {
    loaded: Option<Loaded>,
    wish: Wish,
    matching: bool,
    matched: Option<Match>,
    /// The number of the last load that was asked for.
    ticket: u64,
    /// Players with the same number started or moved together.
    together: u64,
}

struct Control {
    decks: Vec<Deck>,
    compared: Option<[usize; 2]>,
    /// The last number that was given to a group or a load.
    last_number: u64,
}

pub struct Bank {
    settings: Settings,
    shared: Arc<Shared>,
    desks: Vec<Arc<Desk>>,
    control: Mutex<Control>,
    stop: AtomicBool,
    pub(crate) before_read: Mutex<Option<BeforeRead>>,
}

impl Loaded {
    fn position(&self) -> u64 {
        self.facts.first_sample + self.stream.position()
    }

    /// Gives `position`, counted from the first sample of the programme.
    fn inside(&self, position: u64) -> Result<u64, Refused> {
        let ProgrammeFacts { first_sample, last_sample, .. } = self.facts;
        if (first_sample..=last_sample).contains(&position) {
            return Ok(position - first_sample);
        }
        Err(not_possible(format!("sample {position} is not in {first_sample} … {last_sample}")))
    }

    /// Checks a loop against the programme.
    fn turn_of(&self, looped: Loop) -> Result<Option<Turn>, Refused> {
        let Some((first, last)) = looped else { return Ok(None) };
        let (start, last) = (self.inside(first)?, self.inside(last)?);
        if last < start || last - start + 1 < LEAST_LOOP {
            return Err(not_possible(format!("a loop goes from its first to its last sample and has {LEAST_LOOP} samples or more")));
        }
        Ok(Some(Turn { start, end: last + 1 }))
    }
}

impl Deck {
    /// Tells whether the player plays, or will without another command.
    fn is_wanted(&self) -> bool {
        match self.wish {
            Wish::Rest => false,
            Wish::Start(_) => true,
            Wish::Ordered => self.loaded.as_ref().is_some_and(|loaded| loaded.stream.motion() != Motion::Ended),
        }
    }

    fn gain(&self) -> f64 {
        factor(self.matched)
    }

    /// Sets the gain of MATCH for a target of `wanted` LUFS (Loudness Units relative to Full Scale).
    fn match_to(&mut self, wanted: f64) {
        let levels = self.loaded.as_ref().filter(|_| self.matching).and_then(|loaded| loaded.levels.as_ref().ok());
        self.matched = levels.map(|levels| levels.matched_to(wanted));
        if let Some(loaded) = &self.loaded {
            loaded.stream.set_gain(self.gain());
        }
    }
}

impl Control {
    fn number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Gives player `player` (the first one is 1) with what it has loaded.
    fn loaded(&self, player: usize) -> Result<(&Deck, &Loaded), Refused> {
        let deck = &self.decks[player - 1];
        deck.loaded.as_ref().map(|loaded| (deck, loaded)).ok_or_else(|| not_possible(format!("player {player} is empty")))
    }

    /// Sets the gain of every player: to the target, or to the loudness that both compared players can reach.
    fn match_all(&mut self) {
        let alone = compared_loudness(&[]);
        let together = self.compared.and_then(|players| {
            let decks = players.map(|player| &self.decks[player]);
            let levels = decks.map(|deck| deck.loaded.as_ref().filter(|_| deck.matching).map(|loaded| &loaded.levels));
            let [Some(first), Some(second)] = levels else { return None };
            Some(compared_loudness(&[first, second]))
        });
        for (player, deck) in self.decks.iter_mut().enumerate() {
            let is_compared = self.compared.is_some_and(|players| players.contains(&player));
            deck.match_to(together.filter(|_| is_compared).unwrap_or(alone));
        }
    }
}

impl Bank {
    /// Makes a bank, and the side of it that runs on the audio thread.
    pub fn new(settings: Settings) -> (Arc<Bank>, AudioSide) {
        let (player_count, channel_count) = (settings.player_count, settings.channel_count);
        assert!((1..=MOST_PLAYERS).contains(&player_count) && (1..=MOST_CHANNELS).contains(&channel_count), "1 … {MOST_PLAYERS} players of 1 … {MOST_CHANNELS} channels");
        let shared = Arc::new(Shared {
            mail: Mail::new(player_count),
            late: (0..player_count).map(|_| AtomicU64::new(0)).collect(),
            stalls: AtomicU64::new(0),
            chosen: AtomicUsize::new(NOBODY),
        });
        let deck = || Deck { loaded: None, wish: Wish::Rest, matching: false, matched: None, ticket: 0, together: 0 };
        let bank = Bank {
            settings,
            shared: shared.clone(),
            desks: (0..player_count).map(|_| Arc::default()).collect(),
            control: Mutex::new(Control { decks: (0..player_count).map(|_| deck()).collect(), compared: None, last_number: 0 }),
            stop: AtomicBool::new(false),
            before_read: Mutex::new(None),
        };
        (Arc::new(bank), AudioSide::new(shared, player_count, channel_count))
    }

    /// Starts the reading threads, one for each player. They end after [`Bank::close`].
    pub fn start_reading(self: &Arc<Bank>) -> std::io::Result<()> {
        for number in 0..self.desks.len() {
            let (bank, reading) = (self.clone(), self.reading(number));
            std::thread::Builder::new().name(format!("recording-rd-{}", number + 1)).spawn(move || reading.run(&bank.stop, || bank.settle()))?;
        }
        Ok(())
    }

    /// Ends the reading threads.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Gives the reading side of player number `number` (the first one is 0).
    pub(crate) fn reading(&self, number: usize) -> Reading {
        Reading::new(self.desks[number].clone())
    }

    fn check_players(&self, players: impl IntoIterator<Item = usize>) -> Result<(), Refused> {
        let count = self.desks.len();
        let mut seen = Vec::new();
        for player in players {
            if !(1..=count).contains(&player) {
                return Err(Refused::NotFound(format!("there is no player {player}; there are 1 … {count}")));
            }
            if seen.contains(&player) {
                return Err(not_possible(format!("player {player} is named two times")));
            }
            seen.push(player);
        }
        if seen.is_empty() { Err(not_possible("name a player")) } else { Ok(()) }
    }

    /// Loads `request` into `player` (the first one is 1) and reads its start. It stops what played there. It finds and
    /// opens files, so it can take time; the other players go on.
    pub fn load(&self, player: usize, request: &Request) -> Result<(), Refused> {
        self.check_players([player])?;
        let ticket = {
            let mut control = lock(&self.control);
            let ticket = control.number();
            control.decks[player - 1].ticket = ticket;
            ticket
        };
        let programme = library::open(request, &self.settings.locate, lock(&self.before_read).clone(), self.settings.channel_count)?;
        let levels = stored_levels(&programme.facts, &self.settings.profiles, self.settings.channel_count);
        let mut control = lock(&self.control);
        if control.decks[player - 1].ticket != ticket {
            return Err(not_possible("another load of this player came after this one"));
        }
        self.install(&mut control, player - 1, programme, levels);
        Ok(())
    }

    fn install(&self, control: &mut Control, number: usize, programme: Programme, levels: Result<Levels, String>) {
        self.shared.mail.put(vec![(number, Order::Stop)]);
        let facts = programme.facts.clone();
        let stream = self.stream(Route { start: 0, sample_count: facts.sample_count(), turn: None });
        let deck = &mut control.decks[number];
        deck.loaded = Some(Loaded { facts, levels, stream: stream.clone(), turn: None });
        deck.wish = Wish::Rest;
        control.match_all();
        self.shared.late[number].store(0, Ordering::Relaxed);
        self.desks[number].put(Job { programme: Some(programme), stream: Some(stream) });
    }

    fn stream(&self, route: Route) -> Arc<Stream> {
        Arc::new(Stream::new(route, self.settings.channel_count, 1.0))
    }

    /// Stops `player` and lets its recording go.
    pub fn unload(&self, player: usize) -> Result<(), Refused> {
        self.check_players([player])?;
        let mut control = lock(&self.control);
        self.shared.mail.put(vec![(player - 1, Order::Stop)]);
        let number = control.number();
        let deck = &mut control.decks[player - 1];
        (deck.loaded, deck.wish, deck.ticket) = (None, Wish::Rest, number);
        self.desks[player - 1].put(Job::default());
        control.match_all();
        Ok(())
    }

    /// Plays from where each player stands, all from one sample of the media clock on. A player at its end starts again
    /// from its first sample. When one of them is empty, or plays already beside one that does not, none starts.
    pub fn play(&self, players: &[usize]) -> Result<(), Refused> {
        self.check_players(players.iter().copied())?;
        let mut control = lock(&self.control);
        let mut wanted = 0;
        for player in players {
            wanted += usize::from(control.loaded(*player)?.0.is_wanted());
        }
        if wanted == players.len() {
            return Ok(());
        }
        if wanted > 0 {
            return Err(not_possible("some of these players play already; stop them first, or seek them together"));
        }
        let group = control.number();
        for player in players {
            let deck = &mut control.decks[player - 1];
            let start_again = deck.loaded.as_ref().filter(|loaded| loaded.stream.motion() == Motion::Ended).map(|loaded| loaded.turn.map_or(0, |turn| turn.start));
            if let Some(position) = start_again {
                self.move_to(deck, player - 1, position);
            }
            (deck.wish, deck.together) = (Wish::Start(group), group);
        }
        self.start_ready(&mut control);
        Ok(())
    }

    /// Stops the players where they are.
    pub fn stop(&self, players: &[usize]) -> Result<(), Refused> {
        self.check_players(players.iter().copied())?;
        let mut control = lock(&self.control);
        players.iter().for_each(|player| control.decks[player - 1].wish = Wish::Rest);
        self.shared.mail.put(players.iter().map(|player| (player - 1, Order::Stop)).collect());
        Ok(())
    }

    /// Moves each player to a sample of its recording or clip. Those that played are silent until the new place is read,
    /// and then all start at one sample of the media clock, with exactly the samples that were asked for.
    pub fn seek(&self, places: &[(usize, u64)]) -> Result<(), Refused> {
        self.check_players(places.iter().map(|(player, _)| *player))?;
        let mut control = lock(&self.control);
        let positions = places.iter().map(|(player, position)| control.loaded(*player)?.1.inside(*position)).collect::<Result<Vec<_>, _>>()?;
        let group = control.number();
        self.shared.mail.put(places.iter().map(|(player, _)| (player - 1, Order::Stop)).collect());
        for ((player, _), position) in places.iter().zip(positions) {
            let deck = &mut control.decks[player - 1];
            deck.wish = if deck.is_wanted() { Wish::Start(group) } else { Wish::Rest };
            deck.together = group;
            self.move_to(deck, player - 1, position);
        }
        Ok(())
    }

    /// Moves the second player to the time of day at which the first one is, by the timecode of both, as [`Bank::seek`].
    pub fn align(&self, players: [usize; 2]) -> Result<(), Refused> {
        self.check_players(players)?;
        let [first, second] = {
            let control = lock(&self.control);
            let place = |player: usize| {
                let (_, loaded) = control.loaded(player)?;
                let day = loaded.facts.samples_of_day.ok_or_else(|| not_possible(format!("player {player} has nothing that says its time of day")))?;
                Ok((loaded.position() as i64, day as i64))
            };
            [place(players[0])?, place(players[1])?]
        };
        let position = u64::try_from(first.0 + first.1 - second.1).map_err(|_| not_possible(format!("player {} starts later than where player {} is", players[1], players[0])))?;
        self.seek(&[(players[0], first.0 as u64), (players[1], position)])
    }

    /// Gives a player that does not roll a new stream from `position` on, counted from the first sample of the programme.
    fn move_to(&self, deck: &mut Deck, number: usize, position: u64) {
        let gain = deck.gain();
        let Some(loaded) = &mut deck.loaded else { return };
        // A player that is put after its loop goes on to the end.
        let turn = loaded.turn.filter(|turn| position < turn.end);
        let stream = self.stream(Route { start: position, sample_count: loaded.facts.sample_count(), turn });
        stream.set_gain(gain);
        loaded.stream = stream.clone();
        self.desks[number].put(Job { programme: None, stream: Some(stream) });
    }

    /// Sets or ends the loop of each player. One that rolls goes on without a gap; when it is after the loop, it goes to
    /// the start of it.
    pub fn set_loop(&self, loops: &[(usize, Loop)]) -> Result<(), Refused> {
        self.check_players(loops.iter().map(|(player, _)| *player))?;
        let mut control = lock(&self.control);
        let mut turns = Vec::with_capacity(loops.len());
        for (player, looped) in loops {
            let (deck, loaded) = control.loaded(*player)?;
            if deck.wish == Wish::Ordered && loaded.stream.motion() == Motion::Held {
                return Err(not_possible(format!("player {player} starts just now; ask again in a moment")));
            }
            turns.push(loaded.turn_of(*looped)?);
        }
        let at = (self.settings.clock)() + LOOP_LEAD;
        let mut orders = Vec::new();
        for ((player, _), turn) in loops.iter().zip(turns) {
            orders.extend(self.turn(&mut control.decks[player - 1], player - 1, turn, at).map(|order| (player - 1, order)));
        }
        self.shared.mail.put(orders);
        Ok(())
    }

    /// Changes the loop of one player. When it rolls, this gives the order to go on with it at sample `at` of the clock.
    fn turn(&self, deck: &mut Deck, number: usize, turn: Option<Turn>, at: u64) -> Option<Order> {
        let rolls = deck.wish == Wish::Ordered;
        let loaded = deck.loaded.as_mut()?;
        loaded.turn = turn;
        let (stream, sample_count) = (&loaded.stream, loaded.facts.sample_count());
        let rolls = rolls && stream.motion() == Motion::Rolling;
        let mut position = if rolls { stream.route.position(at - stream.anchor.load(Ordering::Acquire)) } else { stream.position() };
        if position == sample_count && !rolls {
            // It stands at its end: the loop is for the next play.
            return None;
        }
        if turn.is_some_and(|turn| position >= turn.end) {
            position = turn.map_or(0, |turn| turn.start);
        } else if position == sample_count {
            // It ends before the change.
            return None;
        }
        self.move_to(deck, number, position);
        let stream = deck.loaded.as_ref().filter(|_| rolls)?.stream.clone();
        Some(Order::Start { stream, at, follows_clock: true })
    }

    /// Switches MATCH on or off for these players, also while they play.
    pub fn set_match(&self, players: &[usize], on: bool) -> Result<(), Refused> {
        self.check_players(players.iter().copied())?;
        let mut control = lock(&self.control);
        players.iter().for_each(|player| control.decks[player - 1].matching = on);
        control.match_all();
        Ok(())
    }

    /// Puts two players on the comparison output, the first of them to be heard. None: the comparison is silent.
    pub fn compare(&self, players: Option<[usize; 2]>) -> Result<(), Refused> {
        if let Some(players) = players {
            self.check_players(players)?;
        }
        let mut control = lock(&self.control);
        control.compared = players.map(|players| players.map(|player| player - 1));
        self.shared.chosen.store(players.map_or(NOBODY, |players| players[0] - 1), Ordering::Release);
        control.match_all();
        Ok(())
    }

    /// Lets the other compared player be heard. Both play all the time, so nothing is missing at the switch.
    pub fn choose(&self, player: usize) -> Result<(), Refused> {
        self.check_players([player])?;
        let control = lock(&self.control);
        if !control.compared.is_some_and(|players| players.contains(&(player - 1))) {
            return Err(not_possible(format!("player {player} is not compared")));
        }
        self.shared.chosen.store(player - 1, Ordering::Release);
        Ok(())
    }

    /// Starts the players whose groups are ready. The reading threads call it.
    pub(crate) fn settle(&self) {
        self.start_ready(&mut lock(&self.control));
    }

    fn start_ready(&self, control: &mut Control) {
        let mut groups: Vec<u64> = control.decks.iter().filter_map(|deck| if let Wish::Start(group) = deck.wish { Some(group) } else { None }).collect();
        groups.dedup();
        for group in groups {
            let members: Vec<usize> = (0..control.decks.len()).filter(|number| control.decks[*number].wish == Wish::Start(group)).collect();
            let all = |test: fn(&Stream) -> bool| members.iter().all(|number| control.decks[*number].loaded.as_ref().is_some_and(|loaded| test(&loaded.stream)));
            if !all(|stream| !stream.failed.load(Ordering::Acquire)) {
                // A start that comes long after its command would surprise: the command is given again.
                members.iter().for_each(|number| control.decks[*number].wish = Wish::Rest);
            } else if all(|stream| stream.ready.load(Ordering::Acquire)) {
                let at = (self.settings.clock)() + LEAD;
                let mut orders = Vec::with_capacity(members.len());
                for number in members {
                    let deck = &mut control.decks[number];
                    deck.wish = Wish::Ordered;
                    orders.extend(deck.loaded.as_ref().map(|loaded| (number, Order::Start { stream: loaded.stream.clone(), at, follows_clock: false })));
                }
                self.shared.mail.put(orders);
            }
        }
    }

    /// Holds the mail, as another thread can at any time.
    #[cfg(test)]
    pub(crate) fn held_mail(&self) -> impl Drop + '_ {
        self.shared.mail.try_open().expect("nobody has the mail")
    }

    pub fn status(&self) -> BankStatus {
        self.shared.mail.empty();
        let control = lock(&self.control);
        BankStatus {
            sample_rate: BUS_RATE,
            channels: self.settings.channel_count,
            players: (0..control.decks.len()).map(|number| self.player_status(&control.decks[number], number)).collect(),
            compare: control.compared.map(|players| self.compare_status(&control, players)),
            stalls: self.shared.stalls.load(Ordering::Relaxed),
        }
    }

    fn player_status(&self, deck: &Deck, number: usize) -> PlayerStatus {
        let loaded = deck.loaded.as_ref();
        let facts = loaded.map(|loaded| &loaded.facts);
        PlayerStatus {
            player: number + 1,
            state: state_of(deck),
            uuid: facts.map(|facts| facts.identifier.to_string()),
            kind: facts.map(|facts| if facts.is_clip { "clip" } else { "recording" }),
            first_sample: facts.map(|facts| facts.first_sample),
            last_sample: facts.map(|facts| facts.last_sample),
            position: loaded.map(Loaded::position),
            samples_of_day: facts.and_then(|facts| facts.samples_of_day),
            looped: loaded.and_then(|loaded| loaded.turn.map(|turn| [turn.start, turn.end - 1].map(|sample| sample + loaded.facts.first_sample))),
            late_samples: self.shared.late[number].load(Ordering::Relaxed),
            samples_ahead: loaded.map_or(0, |loaded| samples_ahead(&loaded.stream)),
            audio_checked: facts.is_some_and(|facts| facts.audio_checked),
            file_moved: loaded.is_some() && self.desks[number].moved.load(Ordering::Acquire),
            matching: match_status(deck),
            error: loaded.filter(|loaded| loaded.stream.failed.load(Ordering::Acquire)).and_then(|loaded| loaded.facts.files.iter().find_map(|file| file.trouble())),
        }
    }

    fn compare_status(&self, control: &Control, players: [usize; 2]) -> CompareStatus {
        let decks = players.map(|number| &control.decks[number]);
        let rolling = decks.map(|deck| deck.loaded.as_ref().filter(|loaded| loaded.stream.motion() == Motion::Rolling));
        let aligned = decks[0].together == decks[1].together && rolling.iter().all(Option::is_some);
        let distance = match rolling {
            // From the clock, not from the positions: the audio thread can be between the two.
            [Some(first), Some(second)] if aligned && first.turn.is_none() && second.turn.is_none() => {
                let origin = |loaded: &Loaded| (loaded.facts.first_sample + loaded.stream.route.start) as i64 - loaded.stream.anchor.load(Ordering::Acquire) as i64;
                Some(origin(second) - origin(first))
            }
            _ => None,
        };
        let loudness = decks.map(|deck| deck.matched.map(|matched| matched.loudness));
        CompareStatus {
            players: players.map(|number| number + 1),
            chosen: self.shared.chosen.load(Ordering::Acquire).saturating_add(1),
            aligned,
            distance,
            equally_loud: matches!(loudness, [Some(first), Some(second)] if (first - second).abs() < 1e-6),
        }
    }
}

fn samples_ahead(stream: &Stream) -> u64 {
    let end = stream.route.length().unwrap_or(u64::MAX);
    stream.read_to.load(Ordering::Acquire).min(end).saturating_sub(stream.consumed.load(Ordering::Acquire))
}

fn state_of(deck: &Deck) -> &'static str {
    let Some(loaded) = &deck.loaded else { return "empty" };
    if loaded.stream.failed.load(Ordering::Acquire) {
        return "failed";
    }
    match (deck.wish, loaded.stream.motion()) {
        (_, Motion::Ended) => "ended",
        (Wish::Start(_), _) => "cueing",
        (Wish::Ordered, _) => "playing",
        (Wish::Rest, _) => "stopped",
    }
}

fn match_status(deck: &Deck) -> MatchStatus {
    let levels = deck.loaded.as_ref().map(|loaded| &loaded.levels);
    let state = match (deck.matching, levels) {
        (_, None) => "empty",
        (false, _) => "off",
        (true, Some(Ok(_))) => "matched",
        (true, Some(Err(_))) => "not measured",
    };
    let loudness = levels.and_then(|levels| levels.as_ref().ok()).map(|levels| deck.matched.map_or(levels.loudness, |matched| matched.loudness));
    MatchStatus {
        on: deck.matching,
        state,
        gain_decibels: deck.matched.map_or(0.0, |matched| matched.gain_decibels),
        loudness,
        held_by_peak: deck.matched.is_some_and(|matched| matched.held_by_peak),
        reason: levels.and_then(|levels| levels.as_ref().err().cloned()),
    }
}
