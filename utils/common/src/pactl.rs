// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! pactl and the other audio-graph commands: 2.5 s timeout, (code, stdout, stderr).
//!
//! Why a separate file: the audio-graph commands are one job, with a dry run. The patchbay, the hardware grid and
//! the other audio applications use them.

use crate::dry_run;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Runs an audio-graph command with a 2.5 s timeout. Gives (code, stdout, stderr), trimmed. It logs a failure.
/// Why: pactl can hang when PipeWire is busy. The Tap must not wait on it.
pub fn run_cmd(args: &[&str]) -> (i32, String, String) {
    let Some((prog, rest)) = args.split_first() else { return (-1, String::new(), "empty command".into()) };
    let mut child = match Command::new(prog)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            wbs_log::command_failed(args, -1, &e.to_string());
            return (-1, String::new(), e.to_string());
        }
    };
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let ro = crate::spawn_named("pactl-out", move || {
        let mut b = Vec::new();
        if let Some(s) = so.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let re = crate::spawn_named("pactl-err", move || {
        let mut b = Vec::new();
        if let Some(s) = se.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let start = Instant::now();
    let timeout = Duration::from_millis(2500);
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let o = ro.join().unwrap_or_default();
                let e = re.join().unwrap_or_default();
                let (code, err) = (st.code().unwrap_or(-1), String::from_utf8_lossy(&e).trim().to_string());
                if code != 0 {
                    wbs_log::command_failed(args, code, &err);
                }
                return (code, String::from_utf8_lossy(&o).trim().to_string(), err);
            }
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return (-1, String::new(), format!("Command '{:?}' timed out after 2.5 seconds", args));
            }
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(e) => return (-1, String::new(), e.to_string()),
        }
    }
}

/// Runs a command that changes the live audio graph, as run_cmd. Under WBS_DRY_RUN it only prints the command.
/// Why: a test Tap must not change the audio of the machine.
pub fn run_mut(args: &[&str]) -> (i32, String, String) {
    if dry_run() {
        println!("[DRY RUN] {}", args.join(" "));
        return (-1, String::new(), "dry run".into());
    }
    run_cmd(args)
}
