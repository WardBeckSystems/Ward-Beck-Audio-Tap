// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A picture delay on MXL (Media eXchange Layer) video flows that grows, dumps and covers while it runs
//! (XTM.WBSps.ca#282, profanity delay).
//!
//! It runs as its own process: `<program> --delay-video <job>`. It decides nothing about the delay: the sound does. Each
//! line of its standard input is an [`Order`] (the delay the sound has now, the DUMP count, whether to cover); it writes
//! one [`Report`] a line on its standard output for each picture (ten a second with none): the delay the picture really
//! has. It ends when its
//! standard input ends.
//!
//! The output of grain index `n` shows the input of grain index `n − delay`, so the output is on the source's own time.
//! The pictures are held in memory, not compressed; `WBS_VIDEO_DELAY_MEGABYTES` (4096) bounds them.

pub mod line;

use serde::{Deserialize, Serialize};

/// The word before the job on the command line.
pub const FLAG: &str = "--delay-video";
/// The memory the held pictures may take when `WBS_VIDEO_DELAY_MEGABYTES` says nothing.
pub const DEFAULT_MEGABYTES: usize = 4096;

/// What one process does, as the word after `--delay-video`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub domain: String,
    pub input_flow: String,
    pub output_flow: String,
    pub label: String,
}

/// What the sound does now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// The delay of the sound, seconds; None when no sound runs: the picture is then black.
    pub delay_seconds: Option<f64>,
    /// The sound the sound delay holds, seconds: the picture holds as much.
    pub keep_seconds: f64,
    /// DUMP presses so far: a new count throws away every picture held.
    pub dumps: u64,
    /// A DUMP is rebuilding.
    pub covering: bool,
    /// What goes out while covering: "" the delayed programme, "black", or the identifier of a video flow.
    pub cover: String,
}

/// What the picture does now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The delay of the last picture written, seconds; None when it was not the programme.
    pub shown_seconds: Option<f64>,
    /// "programme", "cover", "black", or "" before the first picture.
    pub picture: String,
    /// The longest delay the memory allows, seconds.
    pub most_seconds: f64,
    /// Pictures written so far.
    pub written: u64,
    /// One picture, seconds.
    pub picture_seconds: f64,
    /// Why the process cannot do what it was told; "" when it can.
    pub fault: String,
}

/// Runs one job until the standard input ends. Gives the exit code. Errors go to the standard error as `ERROR …`.
pub fn run(arguments: &[String]) -> i32 {
    let outcome = arguments.first().ok_or_else(|| "no job".to_string()).and_then(|text| serde_json::from_str::<Job>(text).map_err(|error| error.to_string())).and_then(|job| engine::work(&job));
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("ERROR {error}");
            1
        }
    }
}

#[cfg(not(unix))]
mod engine {
    pub fn work(_job: &super::Job) -> Result<(), String> {
        Err("the MXL SDK is for Linux and macOS".into())
    }
}

#[cfg(unix)]
mod engine;
