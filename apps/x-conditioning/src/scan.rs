// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The program that changes the scan of one MXL (Media eXchange Layer) video flow:
//! `ward-beck-audio-tap --convert-scan <job>` (XTM.WBSps.ca#281).
//!
//! An interlaced MXL flow has one field in each grain, at twice the frame rate its definition says, the top field at the
//! even grain indexes. So interlacing takes, of the progressive picture at an index, the lines that belong to the field
//! of that index; de-interlacing makes a whole picture of each field, the missing lines half way between their
//! neighbours. Neither changes the grain index, so the number of moments a second and their times stay.
//!
//! Why our own program: `mxlsrc` and `mxlsink` of GStreamer refuse interlaced flows. Unix only.

use crate::tables::line_bytes;

/// What one scan converter process does, as the words after `--convert-scan`.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub domain: String,
    pub input_flow: String,
    pub output_flow: String,
    pub label: String,
    /// True makes fields of progressive pictures; false makes progressive pictures of fields.
    pub interlace: bool,
}

/// Gives the frame rate (numerator, denominator) of an interlaced flow whose fields come at `field_rate`. Err for a
/// rate the MXL library does not take for interlaced video.
pub fn frame_rate_of_fields(field_rate: (u64, u64)) -> Result<(u64, u64), String> {
    [(25, 1), (30_000, 1001)]
        .into_iter()
        .find(|frame_rate| field_rate.0 * frame_rate.1 == 2 * frame_rate.0 * field_rate.1)
        .ok_or_else(|| "INTERLACED NEEDS 50 OR 59.94".into())
}

/// Changes a flow definition into that of the output. Gives (line length in bytes, lines of the whole picture).
pub fn define(job: &Job, definition: &mut serde_json::Value) -> Result<(usize, usize), String> {
    let number = |pointer: &str| definition.pointer(pointer).and_then(serde_json::Value::as_u64);
    let width = number("/frame_width").ok_or("the input has no frame width")? as usize;
    let height = number("/frame_height").ok_or("the input has no frame height")? as usize;
    let rate = (number("/grain_rate/numerator").ok_or("the input has no grain rate")?, number("/grain_rate/denominator").unwrap_or(1));
    if definition["media_type"] != "video/v210" || !height.is_multiple_of(2) {
        return Err("the input is not v210 video with an even number of lines".into());
    }
    let (numerator, denominator, mode) = if job.interlace {
        let frame_rate = frame_rate_of_fields(rate)?;
        (frame_rate.0, frame_rate.1, "interlaced_tff")
    } else {
        // twice the frame rate, written in its lowest terms
        let (numerator, denominator) = (2 * rate.0, rate.1);
        let halved = numerator % 2 == 0 && denominator % 2 == 0;
        (numerator / if halved { 2 } else { 1 }, denominator / if halved { 2 } else { 1 }, "progressive")
    };
    definition["id"] = job.output_flow.clone().into();
    definition["label"] = job.label.clone().into();
    definition["tags"]["urn:x-nmos:tag:grouphint/v1.0"] = serde_json::json!([format!("{}:Video", job.label)]);
    definition["grain_rate"] = serde_json::json!({"numerator": numerator, "denominator": denominator});
    definition["interlace_mode"] = mode.into();
    Ok((line_bytes(width), height))
}

/// Copies into `field` the lines of `picture` that belong to the field of grain `index`.
pub fn interlace(picture: &[u8], field: &mut [u8], line: usize, index: u64) {
    let first = (index % 2) as usize;
    for (from, to) in picture.chunks_exact(line).skip(first).step_by(2).zip(field.chunks_exact_mut(line)) {
        to.copy_from_slice(from);
    }
}

/// Gives the v210 word half way between two: each of its three 10-bit components on its own.
fn between(first: u32, second: u32) -> u32 {
    [0, 10, 20].into_iter().fold(0, |word, shift| word | (((first >> shift & 0x3ff) + (second >> shift & 0x3ff)).div_ceil(2) << shift))
}

/// Makes a whole `picture` of the `field` of grain `index`: its own lines as they are, each other line half way between
/// the field lines above and below it (at an edge, the one there is).
pub fn deinterlace(field: &[u8], picture: &mut [u8], line: usize, index: u64) {
    let first = (index % 2) as usize;
    let field_lines = field.len() / line;
    if field_lines == 0 {
        return;
    }
    let field_line = |number: usize| &field[number * line..(number + 1) * line];
    for (position, output) in picture.chunks_exact_mut(line).enumerate() {
        if position % 2 == first {
            output.copy_from_slice(field_line((position / 2).min(field_lines - 1)));
            continue;
        }
        // the field lines above and below: at picture lines `position - 1` and `position + 1`
        let above = if position == 0 { 0 } else { ((position - 1) / 2).min(field_lines - 1) };
        let below = ((position + 1).saturating_sub(first) / 2).min(field_lines - 1);
        let above = if position == 0 { below } else { above };
        for ((output, above), below) in output.chunks_exact_mut(4).zip(field_line(above).chunks_exact(4)).zip(field_line(below).chunks_exact(4)) {
            let word = |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            output.copy_from_slice(&between(word(above), word(below)).to_le_bytes());
        }
    }
}

/// Runs one job until the process is told to stop. Gives the exit code. Errors go to the standard error as `ERROR …`.
pub fn run(arguments: &[String]) -> i32 {
    let outcome = arguments.first().ok_or_else(|| "no job".to_string()).and_then(|text| serde_json::from_str::<Job>(text).map_err(|error| error.to_string())).and_then(|job| work(&job));
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("ERROR {error}");
            1
        }
    }
}

#[cfg(not(unix))]
fn work(_job: &Job) -> Result<(), String> {
    Err("the MXL SDK is for Linux and macOS".into())
}

#[cfg(unix)]
fn work(job: &Job) -> Result<(), String> {
    crate::converter::follow(&job.domain, &job.input_flow, |definition| define(job, definition), |&(line, _height), index, input, output| {
        if job.interlace {
            interlace(input, output, line, index);
        } else {
            deinterlace(input, output, line, index);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: usize = 4;

    /// A picture whose line `number` holds the three components 10 x number.
    fn picture(lines: u32) -> Vec<u8> {
        (0..lines).flat_map(|number| (10 * number * (1 | 1 << 10 | 1 << 20)).to_le_bytes()).collect()
    }

    /// The first of the three components of each line.
    fn values(bytes: &[u8]) -> Vec<u32> {
        bytes.chunks_exact(LINE).map(|word| u32::from_le_bytes(word.try_into().unwrap()) & 0x3ff).collect()
    }

    /// Even grain indexes take the top field, odd ones the bottom field.
    #[test]
    fn fields_take_every_second_line() {
        let mut field = vec![0; 4 * LINE];
        interlace(&picture(8), &mut field, LINE, 100);
        assert_eq!(values(&field), [0, 20, 40, 60]);
        interlace(&picture(8), &mut field, LINE, 101);
        assert_eq!(values(&field), [10, 30, 50, 70]);
    }

    /// The lines of the field stay; those between are half way; an edge line repeats its neighbour.
    #[test]
    fn a_picture_from_a_field() {
        let mut whole = vec![0; 8 * LINE];
        let mut field = vec![0; 4 * LINE];
        interlace(&picture(8), &mut field, LINE, 100);
        deinterlace(&field, &mut whole, LINE, 100);
        assert_eq!(values(&whole), [0, 10, 20, 30, 40, 50, 60, 60]);
        interlace(&picture(8), &mut field, LINE, 101);
        deinterlace(&field, &mut whole, LINE, 101);
        assert_eq!(values(&whole), [10, 10, 20, 30, 40, 50, 60, 70]);
    }

    /// Fields at 50 or 59.94 make frames at 25 or 29.97; no other rate is taken. The definition says the frame rate.
    #[test]
    fn the_rates_of_fields() {
        assert_eq!(frame_rate_of_fields((50, 1)), Ok((25, 1)));
        assert_eq!(frame_rate_of_fields((60_000, 1001)), Ok((30_000, 1001)));
        assert!(frame_rate_of_fields((60, 1)).is_err());
        let mut job = Job { domain: "d".into(), input_flow: "i".into(), output_flow: "o".into(), label: "A".into(), interlace: true };
        let mut definition = serde_json::json!({"media_type": "video/v210", "frame_width": 1920, "frame_height": 1080, "grain_rate": {"numerator": 60000, "denominator": 1001}, "tags": {}});
        assert_eq!(define(&job, &mut definition), Ok((5120, 1080)));
        assert_eq!((definition["grain_rate"].clone(), definition["interlace_mode"].clone()), (serde_json::json!({"numerator": 30000, "denominator": 1001}), "interlaced_tff".into()));
        job.interlace = false;
        define(&job, &mut definition).unwrap();
        assert_eq!(definition["grain_rate"], serde_json::json!({"numerator": 60000, "denominator": 1001}));
    }
}
