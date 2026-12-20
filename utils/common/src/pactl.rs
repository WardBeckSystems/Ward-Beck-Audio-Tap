// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! pactl and the other audio-graph commands: 2.5 seconds timeout, (code, stdout, stderr).
//!
//! Why a separate file: the audio-graph commands are one job, with a dry run. The patchbay, the hardware grid and
//! the other audio applications use them.

use crate::dry_run;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Runs an audio-graph command with a 2.5 seconds timeout. Gives (code, stdout, stderr), trimmed. It logs a failure.
/// Why: pactl can hang when PipeWire is busy. The Tap must not wait on it.
pub fn run_cmd(arguments: &[&str]) -> (i32, String, String) {
    let Some((program, rest)) = arguments.split_first() else { return (-1, String::new(), "empty command".into()) };
    let mut child = match Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(spawned) => spawned,
        Err(spawn_error) => {
            wbs_log::command_failed(arguments, -1, &spawn_error.to_string());
            return (-1, String::new(), spawn_error.to_string());
        }
    };
    let mut standard_output = child.stdout.take();
    let mut standard_error = child.stderr.take();
    let output_reader = crate::spawn_named("pactl-out", move || {
        let mut bytes = Vec::new();
        if let Some(stream) = standard_output.as_mut() {
            let _ = stream.read_to_end(&mut bytes);
        }
        bytes
    });
    let error_reader = crate::spawn_named("pactl-err", move || {
        let mut bytes = Vec::new();
        if let Some(stream) = standard_error.as_mut() {
            let _ = stream.read_to_end(&mut bytes);
        }
        bytes
    });
    let start = Instant::now();
    let timeout = Duration::from_millis(2500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = output_reader.join().unwrap_or_default();
                let error_bytes = error_reader.join().unwrap_or_default();
                let (code, error_text) = (status.code().unwrap_or(-1), String::from_utf8_lossy(&error_bytes).trim().to_string());
                if code != 0 {
                    wbs_log::command_failed(arguments, code, &error_text);
                }
                return (code, String::from_utf8_lossy(&output).trim().to_string(), error_text);
            }
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return (-1, String::new(), format!("Command '{:?}' timed out after 2.5 seconds", arguments));
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(wait_error) => return (-1, String::new(), wait_error.to_string()),
        }
    }
}

/// Runs a command that changes the live audio graph, as run_cmd. Under WBS_DRY_RUN it only prints the command.
/// Why: a test Tap must not change the audio of the machine.
pub fn run_mutating(arguments: &[&str]) -> (i32, String, String) {
    if dry_run() {
        println!("[DRY RUN] {}", arguments.join(" "));
        return (-1, String::new(), "dry run".into());
    }
    run_cmd(arguments)
}
