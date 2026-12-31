// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the playlist and cue logic (player.rs). No file is opened: clips are handed in from memory.

use super::*;
use crate::media::Picture;

fn player_of(files: &[&str]) -> Player {
    let settings = Settings { playlist: files.iter().map(|file| file.to_string()).collect(), format: "640x360p25".into(), ..Default::default() };
    Player::new(settings, files.iter().map(|file| file.to_string()).collect())
}

fn clip(frames: usize) -> Clip {
    Clip::in_memory("clip", vec![Picture::new(vec![1]); frames], vec![0.0; frames * 3840])
}

/// Cues entry `position` by hand, as `cue` does, without a thread.
fn cue_by_hand(player: &mut Player, position: usize) {
    let identifier = player.items[position].identifier;
    let generation = player.mark_cue(DECK, Some(identifier), "clip");
    player.arrived(DECK, generation, Ok(clip(2)));
}

#[test]
fn a_take_asks_for_the_file_after_it() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    cue_by_hand(&mut player, 0);
    player.channels[DECK].take = true;
    let (_, wanted) = player.tick(DECK, 100);
    assert_eq!(wanted, Some(player.items[1].identifier));
    assert_eq!(player.position(player.slots[DECK].on_air), Some(0));
    assert_eq!(player.slots[DECK].cued, None);
}

#[test]
fn the_last_file_is_followed_only_with_repeat() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    let (first, last) = (player.items[0].identifier, player.items[1].identifier);
    assert_eq!(player.follower(last), None);
    player.settings.repeat = true;
    assert_eq!(player.follower(last), Some(first));
    player.settings.loop_file = true;
    assert_eq!(player.follower(last), Some(last));
}

#[test]
fn a_file_that_arrives_after_another_cue_is_dropped() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    let early = player.mark_cue(DECK, Some(1), "a.mp4");
    player.mark_cue(DECK, Some(2), "b.mp4");
    player.arrived(DECK, early, Ok(clip(2)));
    assert!(player.channels[DECK].cued.is_none() && player.slots[DECK].loading);
}

#[test]
fn a_play_that_waits_for_a_file_stays_over_the_cue() {
    let mut player = player_of(&["a.mp4"]);
    player.channels[DECK].take = true;
    let generation = player.mark_cue(DECK, Some(1), "a.mp4");
    assert!(player.tick(DECK, 1).0.event.is_none());
    player.arrived(DECK, generation, Ok(clip(2)));
    assert_eq!(player.tick(DECK, 2).0.event, Some(Event::Started));
}

#[test]
fn a_file_that_cannot_be_opened_drops_the_play() {
    let mut player = player_of(&["a.mp4"]);
    let generation = player.mark_cue(DECK, Some(1), "a.mp4");
    player.channels[DECK].take = true;
    player.arrived(DECK, generation, Err("NOT A MEDIA FILE".into()));
    assert!(!player.channels[DECK].take);
    assert_eq!(player.slots[DECK].fault, "NOT A MEDIA FILE");
}

#[test]
fn only_files_of_the_folder_are_added_and_the_playlist_can_be_edited() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    assert!(player.add("../secret.mp4").is_err());
    player.add("a.mp4").expect("added");
    player.move_item(2, -1).expect("moved");
    assert_eq!(player.items.iter().map(|item| item.file.as_str()).collect::<Vec<_>>(), ["a.mp4", "a.mp4", "b.mp4"]);
    cue_by_hand(&mut player, 2);
    player.remove(2).expect("removed");
    assert!(player.channels[DECK].cued.is_none() && player.slots[DECK].cued.is_none());
}

#[test]
fn a_follower_that_is_still_opening_starts_when_it_arrives() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    cue_by_hand(&mut player, 0);
    player.channels[DECK].take = true;
    player.tick(DECK, 100);
    let generation = player.mark_cue(DECK, Some(player.items[1].identifier), "b.mp4");
    player.tick(DECK, 101);
    assert_eq!(player.tick(DECK, 102).0.event, Some(Event::Finished));
    player.arrived(DECK, generation, Ok(clip(2)));
    assert_eq!(player.tick(DECK, 103).0.event, Some(Event::Started));
}

#[test]
fn the_path_follows_the_file_on_air() {
    let mut player = player_of(&["a.mp4", "b.mp4"]);
    let origin = |player: &Player| format!("{:?}", crate::plugin::hop_of(player, 1));
    assert!(origin(&player).contains("is stopped"));
    cue_by_hand(&mut player, 1);
    player.channels[DECK].take = true;
    player.tick(DECK, 100);
    assert!(origin(&player).contains("media file: b.mp4"));
}

#[test]
fn many_cues_open_one_file_at_a_time_and_then_the_last_one() {
    let order = |generation: u64| Order { generation, file: format!("{generation}.mp4"), format: FORMATS[0] };
    let mut desk = Desk::default();
    assert!(desk.order(order(1)), "the first one starts the thread");
    assert_eq!(desk.next().map(|order| order.generation), Some(1));
    // while the first file opens
    let started = (2..100).filter(|generation| desk.order(order(*generation))).count();
    assert_eq!(started, 0, "no more threads");
    assert_eq!(desk.next().map(|order| order.generation), Some(99));
    assert!(desk.next().is_none(), "the thread ends");
    assert!(desk.order(order(100)), "and the next cue starts one");
}
