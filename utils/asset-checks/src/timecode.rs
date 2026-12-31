// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The timecode: the start time of the file and the frame rate.
//!
//! A Broadcast WAVE has one time, that of its first sample. The times of all others follow from the sample rate, so a break
//! inside the file is seen only where two values for the start, or for its rate, do not agree.

use crate::fields::{field, number, shown};
use wbs_ingest::Headers;

/// The frame rates of film, television and SPROCKETS. Each can also run slower, by 1000 / 1001.
const FRAME_RATES: [f64; 8] = [24.0, 25.0, 30.0, 48.0, 50.0, 60.0, 100.0, 120.0];
const SLOWER: f64 = 1000.0 / 1001.0;
/// How far a rate may be off. Why: some recorders write 23.98 or 29.97.
const FRAME_RATE_TOLERANCE: f64 = 0.005;
/// The seconds in a day of timecode. Why more than 86 400: at 29.97 frames per second without dropped numbers, 24 hours of
/// timecode take 86 486.4 seconds.
const LONGEST_DAY_THOUSANDTHS: u64 = 86_486_400;

pub(crate) fn check(headers: &Headers, faults: &mut Vec<String>) {
    check_start(headers, faults);
    check_frame_rate(headers, faults);
}

fn check_start(headers: &Headers, faults: &mut Vec<String>) {
    let Some(rate) = headers.format.as_ref().map(|format| u64::from(format.rate_hertz)) else { return };
    let start = headers.bext.as_ref().map(|bext| bext.time_reference);
    if let Some(start) = start.filter(|start| u128::from(*start) * 1000 >= u128::from(LONGEST_DAY_THOUSANDTHS) * u128::from(rate)) {
        faults.push(format!("the start time is after the end of the day: {start} samples after midnight at {rate} Hz"));
    }
    let time_rate = number(headers, "SPEED/TIMESTAMP_SAMPLE_RATE", faults).unwrap_or(rate);
    if time_rate != rate {
        faults.push(format!("the start time is counted at {time_rate} Hz and the audio runs at {rate} Hz: the timecode drifts"));
        return;
    }
    if let Some((start, told)) = start.zip(told_start(headers, faults)).filter(|(start, told)| start != told) {
        faults.push(format!("the start time is {start} samples after midnight in the bext chunk and {told} in the iXML chunk"));
    }
}

/// Gives the start time of the iXML chunk, which has it in two halves of 32 bits.
fn told_start(headers: &Headers, faults: &mut Vec<String>) -> Option<u64> {
    let mut half = |path: &str| {
        let number = number(headers, path, faults)?;
        if number > u64::from(u32::MAX) {
            faults.push(format!("the iXML value {path} has more than 32 bits: {number}"));
            return None;
        }
        Some(number)
    };
    let high = half("SPEED/TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI");
    let low = half("SPEED/TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO")?;
    // A file without the upper half has a small time. An upper half that is no number is a fault already.
    if high.is_none() && field(headers, "SPEED/TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI").is_some() {
        return None;
    }
    Some(high.unwrap_or(0) << 32 | low)
}

fn check_frame_rate(headers: &Headers, faults: &mut Vec<String>) {
    let Some(text) = field(headers, "SPEED/TIMECODE_RATE") else { return };
    let is_near = |rate: f64, wanted: f64| (rate - wanted).abs() < FRAME_RATE_TOLERANCE;
    let rate = frames_per_second(text);
    let Some(whole) = rate.and_then(|rate| FRAME_RATES.into_iter().find(|whole| is_near(rate, *whole) || is_near(rate, whole * SLOWER))) else {
        faults.push(format!("the timecode has no known frame rate: {}", shown(text)));
        return;
    };
    // Dropped numbers exist only where a second has 30 frames, or a multiple.
    let is_dropping = field(headers, "SPEED/TIMECODE_FLAG").is_some_and(|flag| flag.eq_ignore_ascii_case("DF"));
    if is_dropping && whole % 30.0 != 0.0 {
        faults.push(format!("the timecode drops frame numbers at {} frames per second, which does not exist", shown(text)));
    }
}

/// Reads `30000/1001` or `29.97`.
fn frames_per_second(text: &str) -> Option<f64> {
    let (above, below) = text.split_once('/').unwrap_or((text, "1"));
    let rate = above.trim().parse::<f64>().ok()? / below.trim().parse::<f64>().ok()?;
    rate.is_finite().then_some(rate)
}
