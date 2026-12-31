// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The playlist and the cue logic: which file is cued, and what follows the file on air.
//!
//! Why: one rule, shown on the face: the file on the CUED screen comes next. A take cues the file after it at once, so
//! that it is preloaded long before it is wanted:
//! - LOOP cues the same file again, and it follows without a gap.
//! - Otherwise the next file of the playlist is cued (the first one after the last, with REPEAT). It follows by itself
//!   while AUTO is lit; else it waits for PLAY.
//! - A file that the operator cues replaces it.
//!
//! The files are opened by threads of their own (media.rs), never by the caller and never by the playout.
//!
//! Used by: api.rs (every request), output.rs (`tick`).

mod as_run;

use crate::channel::{Channel, Event, Frame};
use crate::library::{self, Settings};
use crate::media::{self, Clip};
use crate::timeline::{format_named, VideoFormat, FORMATS};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};
use wbs_asset_address::{rename, Address, Followed, References, Seeker};

/// The most entries of a playlist.
const LONGEST_PLAYLIST: usize = 500;
/// The most memory that the loop player takes for pictures, when WBS_AVPLAYER_LOOP_BYTES does not say.
const LOOP_BYTES: usize = 1_500_000_000;

/// The two outputs.
pub const DECK: usize = 0;
pub const LOOP: usize = 1;

/// One entry of the playlist. Why an identifier: a move or a removal must not change which file is on air or cued.
#[derive(Clone, Debug)]
pub struct Item {
    pub identifier: u64,
    pub file: String,
}

/// What one output holds beside its clips.
#[derive(Default)]
pub struct Slot {
    /// The entry that is cued, or is being opened.
    pub cued: Option<u64>,
    /// The entry on air.
    pub on_air: Option<u64>,
    /// The name of the file that is cued or being opened.
    pub cued_file: String,
    /// True while a thread opens the cued file.
    pub loading: bool,
    /// Counts the cues, so that a file that was opened too late is dropped.
    generation: u64,
    /// Why the last file could not be opened.
    pub fault: String,
}

/// The whole player.
pub struct Player {
    pub settings: Settings,
    pub items: Vec<Item>,
    next_identifier: u64,
    pub library: Vec<String>,
    /// The address of each file. A file that is not found is named by its address, not by a path.
    pub references: References,
    pub channels: [Channel; 2],
    pub slots: [Slot; 2],
    /// Why nothing is written (no libmxl).
    pub output_fault: String,
    /// What is really played, for the as-run log.
    as_run: as_run::Watch,
}

impl Player {
    pub fn new(settings: Settings, library: Vec<String>) -> Player {
        let format = format_named(&settings.format).unwrap_or(FORMATS[0]);
        let mut player = Player { items: Vec::new(), next_identifier: 1, library, references: References::default(), channels: [Channel::new(format), Channel::new(format)], slots: Default::default(), settings, output_fault: String::new(), as_run: as_run::Watch::new() };
        for file in player.settings.playlist.clone() {
            player.push_item(file);
        }
        player.channels[LOOP].looping = true;
        player.apply_settings();
        player
    }

    fn push_item(&mut self, file: String) {
        self.items.push(Item { identifier: self.next_identifier, file });
        self.next_identifier += 1;
    }

    /// Gives the channels what the settings say.
    pub fn apply_settings(&mut self) {
        for channel in &mut self.channels {
            channel.match_loudness = self.settings.match_loudness;
        }
        self.channels[DECK].follow_on = self.settings.auto || self.settings.loop_file;
    }

    /// Writes the settings and the playlist to the disk.
    pub fn save(&mut self) {
        self.settings.playlist = self.items.iter().map(|item| item.file.clone()).collect();
        library::save(&self.settings, &self.references);
    }

    /// Every file that the player names, each entry of the playlist and the one of the loop player.
    fn files(&self) -> Vec<String> {
        self.items.iter().map(|item| &item.file).chain([&self.settings.loop_player_file]).filter(|file| !file.is_empty()).cloned().collect()
    }

    /// Gives the lists the new name of each file in `followed`: it moved, or is not found. What is open plays on.
    fn rename_files(&mut self, followed: &Followed) {
        let cued = self.slots.iter_mut().map(|slot| &mut slot.cued_file);
        self.items.iter_mut().map(|item| &mut item.file).chain([&mut self.settings.loop_player_file]).chain(cued).for_each(|file| rename(followed, file));
    }

    /// Takes back a copy of the references that looked for the files.
    fn follow(&mut self, references: References, followed: &Followed) {
        self.references.absorb(references, followed);
        self.rename_files(followed);
        if !followed.is_empty() {
            self.save();
        }
    }

    /// Notes the address of each file that a request picks. The other entries keep the file that they mean.
    pub fn pick(&mut self, picked: Vec<(String, Option<Address>)>) {
        for (file, address) in picked {
            let followed = self.references.pick(&file, address);
            self.rename_files(&followed);
        }
    }

    /// The place of an entry in the playlist.
    pub fn position(&self, identifier: Option<u64>) -> Option<usize> {
        self.items.iter().position(|item| Some(item.identifier) == identifier)
    }

    /// The entry that should follow the entry `current`.
    fn follower(&self, current: u64) -> Option<u64> {
        if self.settings.loop_file {
            return Some(current);
        }
        let next = self.position(Some(current)).map_or(0, |position| position + 1);
        let next = if next >= self.items.len() && self.settings.repeat { 0 } else { next };
        self.items.get(next).map(|item| item.identifier)
    }

    /// Adds a file of the media folder to the end of the playlist.
    pub fn add(&mut self, file: &str) -> Result<(), String> {
        if !self.library.iter().any(|known| known == file) {
            return Err(format!("{file} is not in the media folder"));
        }
        if self.items.len() >= LONGEST_PLAYLIST {
            return Err(format!("the playlist holds {LONGEST_PLAYLIST} entries"));
        }
        self.push_item(file.to_string());
        Ok(())
    }

    /// Takes entry `position` out of the playlist. The file on air plays on.
    pub fn remove(&mut self, position: usize) -> Result<(), String> {
        if position >= self.items.len() {
            return Err("no such entry".into());
        }
        let item = self.items.remove(position);
        if self.slots[DECK].cued == Some(item.identifier) {
            self.uncue(DECK);
        }
        Ok(())
    }

    /// Moves entry `position` up (-1) or down (1).
    pub fn move_item(&mut self, position: usize, step: i64) -> Result<(), String> {
        let target = position as i64 + step.signum();
        if position >= self.items.len() || target < 0 || target as usize >= self.items.len() {
            return Err("no such move".into());
        }
        self.items.swap(position, target as usize);
        Ok(())
    }

    /// Drops the cue of output `channel`; a file that is being opened for it is dropped when it arrives.
    pub fn uncue(&mut self, channel: usize) {
        let slot = &mut self.slots[channel];
        slot.generation += 1;
        slot.cued = None;
        slot.cued_file.clear();
        slot.loading = false;
        self.channels[channel].cued = None;
        self.channels[channel].take = false;
    }

    /// Marks `file` as the cue of output `channel` and gives the number under which it is opened.
    fn mark_cue(&mut self, channel: usize, identifier: Option<u64>, file: &str) -> u64 {
        let take = self.channels[channel].take;
        self.uncue(channel);
        // a PLAY that waits for a file stays
        self.channels[channel].take = take;
        let slot = &mut self.slots[channel];
        slot.cued = identifier;
        slot.cued_file = file.to_string();
        slot.loading = true;
        slot.fault.clear();
        slot.generation
    }

    /// Takes a file that a thread has opened for output `channel`; one that was cued over is dropped.
    fn arrived(&mut self, channel: usize, generation: u64, opened: Result<Clip, String>) {
        if self.slots[channel].generation != generation {
            return;
        }
        self.slots[channel].loading = false;
        if opened.is_err() {
            self.as_run.not_opened(channel, &self.channels[channel], &self.slots[channel].cued_file);
        }
        match opened {
            Ok(clip) => self.channels[channel].cued = Some(clip),
            Err(error) => {
                wbs_log::warn("avplayer", &format!("{}: {error}", self.slots[channel].cued_file));
                self.slots[channel].fault = error;
                self.slots[channel].cued = None;
                self.channels[channel].take = false;
            }
        }
    }

    /// Plays one frame of output `channel`, and says what must be opened next (the entry to cue).
    pub fn tick(&mut self, channel: usize, frame: u64) -> (Frame, Option<u64>) {
        let is_taken = self.as_run.before(channel, &self.channels[channel]);
        let output = self.channels[channel].tick(frame);
        self.as_run.after(channel, &self.channels[channel], &output, is_taken);
        let mut wanted = None;
        match output.event {
            Some(Event::Started) => {
                self.slots[channel].on_air = self.slots[channel].cued.take();
                self.slots[channel].cued_file.clear();
                if channel == DECK {
                    wanted = self.slots[DECK].on_air.and_then(|current| self.follower(current));
                }
            }
            Some(Event::Finished) => {
                self.slots[channel].on_air = None;
                // the file that should follow is not open yet: it starts as soon as it is, after the black
                if self.channels[channel].follow_on && self.slots[channel].loading {
                    self.channels[channel].take = true;
                }
            }
            None => {}
        }
        (output, wanted)
    }
}

/// Reads the media folder and the saved lists.
fn load() -> Player {
    let folder = library::folder();
    let files = library::scan(&folder);
    let (settings, references) = library::load(&folder, &files);
    seek();
    Player { references, ..Player::new(settings, files) }
}

/// Reads the media folder again, without the lock: the playout needs it. The entries follow their files.
pub fn rescan() {
    let folder = library::folder();
    let files = library::scan(&folder);
    let (mut references, tracks) = {
        let player = player();
        (player.references.clone(), player.files())
    };
    let followed = references.follow(&folder, files.iter().map(String::as_str), tracks.iter().map(String::as_str));
    let mut player = player();
    player.library = files;
    player.follow(references, &followed);
    seek();
}

/// Asks the asset catalogue, on a thread of its own, for the files that are not in the media folder any more.
fn seek() {
    static SEEKER: Seeker = Seeker::new();
    let list = || {
        let player = player();
        Some((library::folder(), player.references.clone(), player.files()))
    };
    SEEKER.seek("player-seek", list, |_, references, followed| player().follow(references, &followed));
}

/// The player of this process.
pub fn player() -> MutexGuard<'static, Player> {
    static PLAYER: OnceLock<Mutex<Player>> = OnceLock::new();
    let made = || {
        wbs_as_run::open(as_run::PLAYER, library::folder());
        Mutex::new(load())
    };
    PLAYER.get_or_init(made).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The bytes that the loop player may take.
pub fn loop_bytes() -> usize {
    std::env::var("WBS_AVPLAYER_LOOP_BYTES").ok().and_then(|text| text.parse().ok()).unwrap_or(LOOP_BYTES)
}

/// A file to open for one output.
struct Order {
    generation: u64,
    file: String,
    format: VideoFormat,
}

/// The orders of one output: the newest one that waits, and if a thread is opening files.
///
/// Why: a file that is cued over is not needed. Each cue had its own thread, and the loop player reads a whole file into
/// memory; many cues in a short time then read many files at once.
#[derive(Default)]
struct Desk {
    waiting: Option<Order>,
    busy: bool,
}

impl Desk {
    /// Takes an order in the place of the one that waits. True when a thread must be started for it.
    fn order(&mut self, order: Order) -> bool {
        self.waiting = Some(order);
        !std::mem::replace(&mut self.busy, true)
    }

    /// Gives the order to do next; with none, the thread ends.
    fn next(&mut self) -> Option<Order> {
        let order = self.waiting.take();
        self.busy = order.is_some();
        order
    }
}

/// The orders of output `channel`.
fn desk(channel: usize) -> MutexGuard<'static, Desk> {
    static DESKS: [Mutex<Desk>; 2] = [const { Mutex::new(Desk { waiting: None, busy: false }) }; 2];
    DESKS[channel].lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Opens `file` on the thread of its output and hands the clip to the player. Of the files that are cued while it opens
/// another one, only the last is opened.
fn open_later(player: &mut Player, channel: usize, generation: u64, file: String) {
    if let Some(problem) = player.references.problem(&file) {
        return player.arrived(channel, generation, Err(problem));
    }
    let format = player.channels[channel].format;
    if !desk(channel).order(Order { generation, file, format }) {
        return;
    }
    let started = std::thread::Builder::new().name("player-cue".into()).spawn(move || {
        loop {
            let Some(Order { generation, file, format }) = desk(channel).next() else { return };
            let path = library::folder().join(&file);
            let opened = std::panic::catch_unwind(|| if channel == LOOP { media::open_memory(&path, &file, format, loop_bytes()) } else { media::open_stream(&path, &file, format) });
            self::player().arrived(channel, generation, opened.unwrap_or_else(|_| Err("THE FILE COULD NOT BE READ".into())));
        }
    });
    if let Err(error) = started {
        desk(channel).busy = false;
        wbs_log::warn("avplayer", &format!("no thread to open a file: {error}"));
    }
}

/// Cues the entry `identifier` of the playlist on the deck, and starts the playout when it is not running.
pub fn cue(player: &mut Player, identifier: u64) -> Result<(), String> {
    let file = player.items.iter().find(|item| item.identifier == identifier).map(|item| item.file.clone()).ok_or("no such entry")?;
    let generation = player.mark_cue(DECK, Some(identifier), &file);
    open_later(player, DECK, generation, file);
    crate::output::start();
    Ok(())
}

/// Puts a file of the media folder into the loop player's memory.
pub fn load_loop(player: &mut Player, file: &str) -> Result<(), String> {
    if !player.library.iter().any(|known| known == file) {
        return Err(format!("{file} is not in the media folder"));
    }
    open_loop(player, file)
}

/// Puts the saved file of the loop player into its memory. It can be outside the media folder, where the catalogue found it.
pub fn load_stored_loop(player: &mut Player) -> Result<(), String> {
    let file = player.settings.loop_player_file.clone();
    if let Some(problem) = player.references.problem(&file) {
        return Err(problem);
    }
    let is_found = Path::new(&file).is_absolute() && player.references.address(&file).is_some();
    if is_found { open_loop(player, &file) } else { load_loop(player, &file) }
}

fn open_loop(player: &mut Player, file: &str) -> Result<(), String> {
    let generation = player.mark_cue(LOOP, None, file);
    player.settings.loop_player_file = file.to_string();
    open_later(player, LOOP, generation, file.to_string());
    crate::output::start();
    Ok(())
}

/// PLAY: the cued file starts on the next frame, or as soon as it is open. With nothing cued, the entry after the one on
/// air (or the first) is cued and played.
pub fn play(player: &mut Player) -> Result<(), String> {
    if player.slots[DECK].cued.is_none() {
        let next = match player.slots[DECK].on_air {
            Some(current) => player.follower(current),
            None => player.items.first().map(|item| item.identifier),
        };
        cue(player, next.ok_or("the playlist is empty")?)?;
    }
    player.channels[DECK].take = true;
    Ok(())
}

/// NEXT: the next file now. While LOOP has cued the file on air again, the entry after it is taken instead.
pub fn next(player: &mut Player) -> Result<(), String> {
    let slot = &player.slots[DECK];
    if let (Some(current), true) = (slot.on_air, slot.cued == slot.on_air) {
        let position = player.position(Some(current)).map_or(0, |position| (position + 1) % player.items.len().max(1));
        let identifier = player.items.get(position).ok_or("the playlist is empty")?.identifier;
        cue(player, identifier)?;
    }
    play(player)
}

/// LOOP: the file on air is cued again, or the next entry, unless the operator cued another one.
pub fn set_loop(player: &mut Player, on: bool) -> Result<(), String> {
    let before = player.slots[DECK].on_air.and_then(|current| player.follower(current));
    player.settings.loop_file = on;
    player.apply_settings();
    let after = player.slots[DECK].on_air.and_then(|current| player.follower(current));
    match after {
        Some(identifier) if before != after && (player.slots[DECK].cued == before || player.slots[DECK].cued.is_none()) => cue(player, identifier),
        _ => Ok(()),
    }
}

/// Sets the output format. Refused while something is on air; the cued files are opened again.
pub fn set_format(player: &mut Player, name: &str) -> Result<(), String> {
    let format = format_named(name).ok_or_else(|| format!("unknown format {name}"))?;
    if format == player.channels[DECK].format {
        return Ok(());
    }
    if player.channels.iter().any(Channel::on_air) {
        return Err("STOP first: the format cannot change on air".into());
    }
    player.settings.format = format.name.into();
    for channel in [DECK, LOOP] {
        player.uncue(channel);
        player.channels[channel].format = format;
        player.channels[channel].clear_black();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
