// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The timecode that was recorded as sound on a track: LTC (Linear Timecode, SMPTE (Society of Motion Picture and Television
//! Engineers) ST 12-1). The headers have one time, that of the first sample. A recorded timecode track has a time for every
//! frame, so a break inside the take shows in it (WardBeckSystems/WBSps.ca-Site-building-tools#145).
//!
//! - **Which track.** One whose name or function in the iXML chunk says timecode: `LTC`, `TC`, `TIMECODE`, `TIME CODE`, `SMPTE`.
//!   Without such a track the audio is not read at all.
//! - **What is a jump.** Each word of the timecode ends at a sample. Between two words that follow each other the labels must go on
//!   by as many frames as there is audio between them. Where they do not, the timecode jumps: the file goes to the quarantine.
//! - **What only warns.** A stretch where the timecode cannot be read and goes on in step after it, one word that was read
//!   wrong, and a track that is named as timecode and has none.
//! - The reader is that of the timecode readers of the Tap (wbs_generators::ltc::Decoder). The file is only read.

use crate::clock::Verdict;
use crate::layout::channel_of;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use wbs_generators::ltc::{Decoder, Tc, Word};
use wbs_ingest::{Format, Headers};

/// The words that name a timecode track. `TIME CODE` is looked for in the whole text.
const NAMES: [&str; 4] = ["LTC", "TC", "TIMECODE", "SMPTE"];
/// The frames of audio that are read at a time.
const BLOCK_FRAMES: usize = 16_384;
/// The fewest words from which anything is said. Why: a few chance words in noise are no timecode.
const FEWEST_WORDS: usize = 8;
/// The frame rates of the labels. 23.976 has the labels of 24, 29.97 those of 30, 59.94 those of 60.
const NOMINAL_RATES: [u64; 6] = [24, 25, 30, 50, 60, 100];
/// The most jumps and the most warnings of one track that are told in words. The count has all of them.
const MOST_TOLD: usize = 3;

pub(crate) fn check(headers: &Headers, copy: &Path, verdict: &mut Verdict) {
    let (Some(format), Some(audio), Some(ixml)) = (&headers.format, &headers.audio, &headers.ixml) else { return };
    let channels = usize::from(format.channels);
    for (place, track) in ixml.tracks.iter().enumerate() {
        let is_named = [&track.name, &track.function].into_iter().flatten().any(|text| names_timecode(text));
        let Some(channel) = channel_of(track, place).filter(|channel| is_named && (1..=channels).contains(channel)) else { continue };
        match read_words(copy, format, audio.start, audio.bytes, channel - 1) {
            Ok(words) => judge(channel, &words, f64::from(format.rate_hertz), verdict),
            Err(reason) => verdict.warnings.push(format!("the timecode recorded on channel {channel} was not checked: {reason}")),
        }
    }
}

/// Tells whether the name or the function of a track says that it carries timecode.
fn names_timecode(text: &str) -> bool {
    let capitals = text.to_ascii_uppercase();
    capitals.contains("TIME CODE") || capitals.split(|character: char| !character.is_ascii_alphanumeric()).any(|word| NAMES.contains(&word))
}

/// Gives one sample of the bytes of one channel, from -1 to 1. None: a form of sample that is not read here.
fn sample_of(bytes: &[u8], is_float: bool) -> Option<f32> {
    Some(match (bytes.len(), is_float) {
        (1, false) => (f32::from(bytes[0]) - 128.0) / 128.0,
        (2, false) => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
        (3, false) => (i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8) as f32 / 8_388_608.0,
        (4, false) => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0,
        (4, true) => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        (8, true) => f64::from_le_bytes(bytes.try_into().ok()?) as f32,
        _ => return None,
    })
}

/// Reads the words of the timecode on one channel (from 0) of the audio.
fn read_words(copy: &Path, format: &Format, start: u64, bytes: u64, channel: usize) -> Result<Vec<Word>, String> {
    let frame_bytes = usize::from(format.frame_bytes);
    let sample_bytes = frame_bytes.checked_div(usize::from(format.channels)).unwrap_or_default();
    let is_float = format.tag == 3;
    if !format.is_linear() || sample_bytes == 0 || sample_of(&[0; 8][..sample_bytes.min(8)], is_float).is_none() || sample_bytes > 8 {
        return Err("its audio is in a form that is not read here".into());
    }
    let mut file = BufReader::new(File::open(copy).map_err(|error| error.to_string())?);
    file.seek(SeekFrom::Start(start)).map_err(|error| error.to_string())?;
    let mut decoder = Decoder::new(format.rate_hertz);
    let mut words = Vec::new();
    let mut block = vec![0u8; BLOCK_FRAMES * frame_bytes];
    let mut samples = Vec::with_capacity(BLOCK_FRAMES);
    let mut left = bytes - bytes % frame_bytes as u64;
    while left > 0 {
        let wanted = left.min(block.len() as u64) as usize;
        file.read_exact(&mut block[..wanted]).map_err(|error| error.to_string())?;
        samples.clear();
        samples.extend(block[..wanted].chunks_exact(frame_bytes).filter_map(|frame| sample_of(&frame[channel * sample_bytes..(channel + 1) * sample_bytes], is_float)));
        words.extend(decoder.push(&samples));
        left -= wanted as u64;
    }
    Ok(words)
}

/// The rate of the labels, as the words themselves show it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Labels {
    /// The labels in one second: 30 for 29.97.
    nominal: u64,
    /// True: two or four labels are left out at the start of each minute, but not of each tenth.
    drops: bool,
    /// The samples of audio that one frame takes.
    frame_samples: f64,
}

impl Labels {
    /// Learns the rate from the words: one frame takes the usual distance between two words.
    fn of(words: &[Word], sample_rate: f64) -> Option<Labels> {
        let mut distances: Vec<u64> = words.windows(2).map(|pair| pair[1].at - pair[0].at).collect();
        distances.sort_unstable();
        let frame_samples = *distances.get(distances.len() / 2)? as f64;
        let heard = sample_rate / frame_samples.max(1.0);
        let nominal = *NOMINAL_RATES.iter().min_by(|one, other| (**one as f64 - heard).abs().total_cmp(&(**other as f64 - heard).abs()))?;
        let dropping = words.iter().filter(|word| word.drop).count();
        Some(Labels { nominal, drops: dropping * 2 > words.len() && nominal % 30 == 0, frame_samples })
    }

    /// Gives the number of the frame of a label, counted from midnight.
    fn number(&self, label: Tc) -> u64 {
        let minutes = u64::from(label.hours) * 60 + u64::from(label.minutes);
        let number = (minutes * 60 + u64::from(label.seconds)) * self.nominal + u64::from(label.frames);
        if self.drops { number.saturating_sub(self.nominal / 15 * (minutes - minutes / 10)) } else { number }
    }

    /// Gives the frames of one day.
    fn day(&self) -> u64 {
        self.number(Tc { hours: 24, minutes: 0, seconds: 0, frames: 0 })
    }

    /// Gives how many frames the labels go on from `one` to `other`, over midnight too.
    fn advance(&self, one: &Word, other: &Word) -> u64 {
        (self.number(other.tc) + self.day() - self.number(one.tc) % self.day()) % self.day()
    }

    /// Gives the frames of audio between the ends of two words.
    fn elapsed(&self, one: &Word, other: &Word) -> u64 {
        ((other.at - one.at) as f64 / self.frame_samples).round() as u64
    }

    /// Tells whether the labels go on from `one` to `other` as the audio between them does. Over a long stretch a frame in a
    /// thousand may be off: the source of the timecode and the recorder need not have the same clock.
    fn is_in_step(&self, one: &Word, other: &Word) -> bool {
        let (advance, elapsed) = (self.advance(one, other), self.elapsed(one, other));
        advance.abs_diff(elapsed) <= if elapsed > 1 { 1 + elapsed / 1000 } else { 0 }
    }
}

/// What was found between the words of one track.
#[derive(Default)]
struct Found {
    jumps: Vec<String>,
    gaps: Vec<String>,
    misread: usize,
}

/// Compares each word with the one before it.
fn compare(words: &[Word], labels: &Labels) -> Found {
    let mut found = Found::default();
    let mut place = 1;
    while place < words.len() {
        let (before, word) = (&words[place - 1], &words[place]);
        let elapsed = labels.elapsed(before, word);
        if !labels.is_in_step(before, word) {
            // One word that was read wrong: the word after it goes on from the word before it.
            if words.get(place + 1).is_some_and(|after| labels.is_in_step(before, after)) {
                found.misread += 1;
                place += 2;
                continue;
            }
            found.jumps.push(format!("from {} to {} about {} samples after the start, with {elapsed} frames of audio between them", before.tc, word.tc, before.at));
        } else if elapsed > 1 {
            found.gaps.push(format!("{elapsed} frames about {} samples after the start", before.at));
        }
        place += 1;
    }
    found
}

/// Gives the first of `told` in words, and how many there are when there are more.
fn first_of(told: &[String]) -> String {
    let more = if told.len() > MOST_TOLD { format!("; {} in all", told.len()) } else { String::new() };
    format!("{}{more}", told[..told.len().min(MOST_TOLD)].join("; "))
}

/// Says what the words of the timecode on `channel` (from 1) show.
fn judge(channel: usize, words: &[Word], sample_rate: f64, verdict: &mut Verdict) {
    let Some(labels) = Labels::of(words, sample_rate).filter(|_| words.len() >= FEWEST_WORDS) else {
        verdict.warnings.push(format!("channel {channel} is named as timecode, and no timecode could be read from it"));
        return;
    };
    let found = compare(words, &labels);
    if !found.jumps.is_empty() {
        verdict.faults.push(format!("the timecode recorded on channel {channel} jumps: {}", first_of(&found.jumps)));
    }
    if !found.gaps.is_empty() {
        verdict.warnings.push(format!("the timecode recorded on channel {channel} could not be read, and goes on in step after it, for {}", first_of(&found.gaps)));
    }
    if found.misread > 0 {
        verdict.warnings.push(format!("{} words of the timecode recorded on channel {channel} were read wrong; the words around them are in step", found.misread));
    }
}

#[cfg(test)]
#[path = "recorded_timecode_tests.rs"]
mod tests;
