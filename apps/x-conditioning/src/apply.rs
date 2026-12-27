// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! APPLY: restarting the two functions so that they take the settings they read only at their start.
//!
//! Why: DELAY and SIMD (Single Instruction Multiple Data) of the colour corrector, and TARGET RATE and DELAY of the
//! frame rate converter, are read at start. The installer owns the two containers (XTM.WBSps.ca#200), so the Tap does
//! not drive Docker itself: it runs the program the installer names in `WBS_CONDITIONING_APPLY`
//! (linux/conditioning/apply.sh), with the function to restart as its argument and the corrector's start settings in
//! its environment. The converter keeps its own settings file, so it needs none.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The longest a restart may take.
const LIMIT: Duration = Duration::from_secs(90);

/// One restart to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// "color-corrector" or "frame-rate-converter": the program's argument
    pub function: &'static str,
    /// the environment it starts the function with
    pub environment: Vec<(&'static str, String)>,
}

/// The installer's program, when there is one.
pub fn program() -> Option<PathBuf> {
    std::env::var_os("WBS_CONDITIONING_APPLY").map(PathBuf::from).filter(|path| path.is_file())
}

/// Runs `job` with `program` and waits for it. The error is its last line of standard error, or its exit status.
pub fn run(program: &std::path::Path, job: &Job) -> Result<(), String> {
    let mut command = Command::new(program);
    command.arg(job.function).envs(job.environment.iter().map(|(name, value)| (*name, value.as_str()))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| format!("APPLY {}: {error}", job.function))?;
    // standard error is read on its own thread, so a talkative program never fills the pipe and stops
    let mut pipe = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = pipe.as_mut() {
            let _ = std::io::Read::read_to_string(pipe, &mut text);
        }
        text
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("APPLY {}: no answer in {} s", job.function, LIMIT.as_secs()));
            }
            Err(error) => return Err(format!("APPLY {}: {error}", job.function)),
        }
    };
    if status.success() {
        return Ok(());
    }
    let text = reader.join().unwrap_or_default();
    let last = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("").trim();
    Err(format!("APPLY {}: {}", job.function, if last.is_empty() { status.to_string() } else { last.to_string() }))
}
