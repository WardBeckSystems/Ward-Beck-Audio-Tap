// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Measures finished recordings from the command line, one at a time at the lowest priority, and prints each profile as
//! JSON (JavaScript Object Notation).

use std::path::PathBuf;
use std::process::ExitCode;
use wbs_audio_profile::{lower_this_thread, profile_file_alone, store_profile, Layout, Options, Outcome, Targets};

const HELP: &str = "wbs-audio-profile [options] <file.wav> …

Measures finished WAVE recordings and prints a JSON profile for each. It never writes to a recording.

  --target <name>         judge against this delivery target
  --targets <file>        take the delivery targets from this file
  --print-targets         print the delivery targets, to make such a file, and stop
  --layout <layout>       separate, mono, stereo, 5.0, 5.1, 7.1 or 0x… (loudspeaker bits)
  --expected-frames <n>   the number of frames that the recorder expected
  --block-sizes <n,n>     the block sizes to search for repeats and gaps, in frames
  --store <folder>        also write each profile there, as <audio checksum>.json

Exit code: 0 pass or not judged, 1 a file could not be measured, 2 wrong options, 3 warn, 4 fail (the highest wins).";

const COULD_NOT_MEASURE: u8 = 1;
const WRONG_OPTIONS: u8 = 2;

/// What the command line asks for.
#[derive(Default)]
struct Request {
    options: Options,
    target: Option<String>,
    targets: Option<PathBuf>,
    print_targets: bool,
    store: Option<PathBuf>,
    files: Vec<PathBuf>,
}

/// Reads the command line. None: help was asked.
fn parse(arguments: impl Iterator<Item = std::ffi::OsString>) -> Result<Option<Request>, String> {
    let (mut request, mut arguments) = (Request::default(), arguments);
    while let Some(argument) = arguments.next() {
        let name = argument.to_string_lossy().into_owned();
        let mut path = || arguments.next().map(PathBuf::from).ok_or(format!("{name} needs a value"));
        let mut text = || path().map(|value| value.to_string_lossy().into_owned());
        let number = |digits: &str| digits.trim().parse::<u64>().map_err(|_| format!("{name}: {digits} is no whole number"));
        match name.as_str() {
            "--help" | "-h" => return Ok(None),
            "--print-targets" => request.print_targets = true,
            "--target" => request.target = Some(text()?),
            "--layout" => request.options.layout = Some(Layout::named(&text()?)?),
            "--expected-frames" => request.options.expected_frames = Some(number(&text()?)?),
            "--block-sizes" => request.options.block_sizes = text()?.split(',').map(|size| number(size).map(|size| size as usize)).collect::<Result<_, _>>()?,
            "--targets" => request.targets = Some(path()?),
            "--store" => request.store = Some(path()?),
            _ if name.starts_with("--") => return Err(format!("no option {name}")),
            _ => request.files.push(argument.into()),
        }
    }
    Ok(Some(request))
}

/// Measures one file, prints its profile and gives its exit code.
fn measure(file: &std::path::Path, request: &Request) -> Result<u8, String> {
    let profile = profile_file_alone(file, &request.options)?;
    if let Some(folder) = &request.store {
        store_profile(folder, &profile)?;
    }
    println!("{}", serde_json::to_string_pretty(&profile).map_err(|error| error.to_string())?);
    Ok(match profile.judgement.map(|judgement| judgement.outcome) {
        None | Some(Outcome::Pass) => 0,
        Some(Outcome::Warn) => 3,
        Some(Outcome::Fail) => 4,
    })
}

/// Does what the command line asks. An error is a wrong option.
fn run() -> Result<u8, String> {
    let Some(mut request) = parse(std::env::args_os().skip(1))? else {
        println!("{HELP}");
        return Ok(0);
    };
    let targets = request.targets.as_deref().map_or_else(|| Ok(Targets::delivered()), Targets::read)?;
    if request.print_targets {
        println!("{}", serde_json::to_string_pretty(&targets).map_err(|error| error.to_string())?);
        return Ok(0);
    }
    if request.files.is_empty() {
        return Err("no file".into());
    }
    request.options.target = request.target.as_deref().map(|name| targets.named(name)).transpose()?;
    lower_this_thread();
    let codes = request.files.iter().map(|file| {
        measure(file, &request).unwrap_or_else(|error| {
            eprintln!("{error}");
            COULD_NOT_MEASURE
        })
    });
    Ok(codes.max().unwrap_or(0))
}

fn main() -> ExitCode {
    ExitCode::from(run().unwrap_or_else(|error| {
        eprintln!("{error}\n\n{HELP}");
        WRONG_OPTIONS
    }))
}
