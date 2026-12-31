// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The outputs with the hook of the as-run log and without it: the same picture and sound to the last bit, no memory more, no
//! file; and what the log is told in each case.

use super::*;
use crate::timeline::FORMATS;
use crate::library::Settings;
use crate::media::{Clip, Picture};
use crate::player::{Player, DECK};
use std::sync::{Mutex, OnceLock, PoisonError};
use wbs_as_run::Note;
use wbs_pass_proof::{watch, Counting, Found};

#[global_allocator]
static COUNTING: Counting = Counting;

/// Gives the notes since the last call whose file starts with `folder`. The queue of the program is one: the notes
/// of the other tests are kept for them.
fn told(folder: &str) -> Vec<(Event, String, u64, bool)> {
    static RECEIVER: OnceLock<Mutex<(std::sync::mpsc::Receiver<Note>, Vec<Note>)>> = OnceLock::new();
    let mut kept = RECEIVER.get_or_init(|| Mutex::new((wbs_as_run::attach().unwrap(), Vec::new()))).lock().unwrap_or_else(PoisonError::into_inner);
    let (receiver, notes) = &mut *kept;
    notes.extend(receiver.try_iter());
    let (own, others): (Vec<Note>, Vec<Note>) = notes.drain(..).partition(|note| note.item.as_str().starts_with(folder));
    *notes = others;
    own.iter().map(|note| (note.event, note.item.as_str().trim_start_matches(folder).to_string(), note.played_samples, note.is_through)).collect()
}

fn clip(name: &str, frames: usize) -> Clip {
    let mut state = frames as u32 + 7;
    let sound = (0..frames * 3_840)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32 - 0.5
        })
        .collect();
    Clip::in_memory(name, (0..frames).map(|frame| Picture::new(vec![frame as u8])).collect(), sound)
}

fn player() -> Player {
    Player::new(Settings { format: "640x360p25".into(), ..Default::default() }, Vec::new())
}

/// The samples of one frame of 25 in a second.
const FRAME: u64 = 1_920;

#[test]
fn the_sound_is_the_same_with_the_hook_and_the_frame_takes_no_more_memory() {
    told("sound/");
    let mut player = player();
    let format = FORMATS.into_iter().find(|format| format.name == "640x360p25").unwrap();
    let mut plain = Channel::new(format);
    plain.follow_on = player.channels[DECK].follow_on;
    for frame in 0..30u64 {
        for channel in [&mut player.channels[DECK], &mut plain] {
            match frame {
                2 => (channel.cued, channel.take) = (Some(clip("sound/one", 5)), true),
                9 => (channel.cued, channel.take) = (Some(clip("sound/two", 50)), true),
                14 => (channel.cued, channel.take) = (Some(clip("sound/three", 50)), true),
                20 => channel.stop(),
                _ => {}
            }
        }
        let (mut with, mut without) = (None, None);
        let found = watch(|| with = Some(player.tick(DECK, 1_000 + frame).0));
        let expected = watch(|| without = Some(plain.tick(1_000 + frame)));
        assert_eq!(found, expected, "frame {frame}");
        assert_eq!(found.file_opens, 0);
        let (with, without) = (with.unwrap(), without.unwrap());
        let bits = |frame: &Frame| -> Vec<u32> { frame.sound.iter().map(|sample| sample.to_bits()).collect() };
        assert!(bits(&with) == bits(&without) && with.event == without.event, "frame {frame}");
        assert_eq!(with.sound.iter().any(|sample| *sample != 0.0), (2..7).contains(&frame) || (9..20).contains(&frame));
    }
    let events: Vec<_> = told("sound/").into_iter().filter(|note| note.0 != Event::Started).map(|note| (note.0, note.1, note.2)).collect();
    assert_eq!(events, [(Event::Ended, "one".into(), 5 * FRAME), (Event::Cut, "two".into(), 5 * FRAME), (Event::Stopped, "three".into(), 6 * FRAME)]);
}

#[test]
fn the_hook_alone_takes_nothing() {
    let mut hook = Watch::new();
    let mut state = Channel::new(FORMATS[0]);
    (state.cued, state.take) = (Some(clip("alone/one", 3)), true);
    for frame in 0..6 {
        let mut is_taken = false;
        assert_eq!(watch(|| is_taken = hook.before(DECK, &state)), Found::NOTHING);
        let output = state.tick(frame);
        assert_eq!(watch(|| hook.after(DECK, &state, &output, is_taken)), Found::NOTHING);
    }
}

#[test]
fn files_that_follow_repeat_or_fail_are_told() {
    told("ways/");
    let mut player = player();
    player.channels[DECK].follow_on = true;
    (player.channels[DECK].cued, player.channels[DECK].take) = (Some(clip("ways/one", 2)), true);
    player.tick(DECK, 0);
    player.channels[DECK].cued = Some(clip("ways/two", 2));
    for frame in 1..5 {
        player.tick(DECK, frame);
    }
    assert_eq!(told("ways/"), [(Event::Started, "one".into(), 0, false), (Event::Ended, "one".into(), 2 * FRAME, true), (Event::Started, "two".into(), 0, false), (Event::Ended, "two".into(), 2 * FRAME, true)]);

    (player.channels[LOOP].cued, player.channels[LOOP].take) = (Some(clip("ways/bed", 2)), true);
    for frame in 0..5 {
        player.tick(LOOP, frame);
    }
    player.channels[LOOP].stop();
    player.tick(LOOP, 5);
    assert_eq!(told("ways/"), [(Event::Started, "bed".into(), 0, false), (Event::Stopped, "bed".into(), 5 * FRAME, true)], "a loop is one airing");

    let generation = player.mark_cue(DECK, None, "ways/only cued");
    player.arrived(DECK, generation, Err("NOT A MEDIA FILE".into()));
    assert_eq!(told("ways/"), [], "nobody wanted it on air");
    let generation = player.mark_cue(DECK, None, "ways/bad");
    player.channels[DECK].take = true;
    player.arrived(DECK, generation, Err("NOT A MEDIA FILE".into()));
    assert_eq!(told("ways/"), [(Event::Failed(Failure::NotReadable), "bad".into(), 0, false)]);
}
