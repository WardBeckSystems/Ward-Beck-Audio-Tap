// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The channel layout: a person must be able to tell what each channel is, and the descriptions must fit the audio.
//!
//! A channel is described by a loudspeaker position (the format chunk), by the name or the function of its track (iXML), or by
//! the Audio Definition Model (axml, of which only the presence is known here). Whether a name says enough is not judged.

use crate::fields::{number, shown};
use crate::Limits;
use std::collections::BTreeSet;
use wbs_ingest::{Headers, Ixml, Track};

/// The mask that means "every loudspeaker" and gives no positions.
const ALL_SPEAKERS: u32 = 0x8000_0000;

pub(crate) fn check(headers: &Headers, limits: &Limits, faults: &mut Vec<String>) {
    let Some(format) = &headers.format else { return };
    let channels = usize::from(format.channels);
    let positions = format.speaker_mask.filter(|mask| *mask != ALL_SPEAKERS).map_or(0, |mask| mask.count_ones() as usize);
    if positions > channels {
        faults.push(format!("the format chunk names {positions} loudspeakers for {channels} channels"));
    }
    let described = headers.ixml.as_ref().map(|ixml| tracks_of(headers, ixml, channels, faults)).unwrap_or_default();
    let undescribed: Vec<usize> = (1..=channels).filter(|channel| *channel > positions && !described.contains(channel)).collect();
    if format.channels > limits.channels_without_layout && headers.axml_bytes.is_none() && !undescribed.is_empty() {
        let first: Vec<String> = undescribed.iter().take(8).map(usize::to_string).collect();
        faults.push(format!("nothing says what {} of the {channels} channels are (first: {})", undescribed.len(), first.join(", ")));
    }
}

/// Compares the tracks with the channels. Gives the channels that a track describes.
fn tracks_of(headers: &Headers, ixml: &Ixml, channels: usize, faults: &mut Vec<String>) -> BTreeSet<usize> {
    let count = number(headers, "TRACK_LIST/TRACK_COUNT", faults);
    if let Some(count) = count.filter(|count| *count != channels as u64) {
        faults.push(format!("the iXML chunk counts {count} tracks and the audio has {channels} channels"));
    }
    if !ixml.tracks.is_empty() && ixml.tracks.len() != channels {
        faults.push(format!("the iXML chunk lists {} tracks and the audio has {channels} channels", ixml.tracks.len()));
    }
    let (mut taken, mut described) = (BTreeSet::new(), BTreeSet::new());
    for (place, track) in ixml.tracks.iter().enumerate() {
        match channel_of(track, place) {
            Some(channel) if (1..=channels).contains(&channel) && taken.insert(channel) => {
                if [&track.name, &track.function].into_iter().flatten().any(|text| !text.is_empty()) {
                    described.insert(channel);
                }
            }
            // One is enough: a file can have a thousand tracks.
            _ => {
                let told = track.interleave.as_deref().map_or_else(|| (place + 1).to_string(), shown);
                faults.push(format!("track {} of the iXML chunk is on channel {told}, which is taken or does not exist", place + 1));
                break;
            }
        }
    }
    described
}

/// Gives the channel of a track, from 1. Without an index the tracks stand in the order of the channels.
pub(crate) fn channel_of(track: &Track, place: usize) -> Option<usize> {
    track.interleave.as_ref().map_or(Some(place + 1), |index| index.parse().ok())
}
