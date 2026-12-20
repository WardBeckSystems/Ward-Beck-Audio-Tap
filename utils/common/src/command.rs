// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The child-process helpers: run a command with a timeout, and find a program on PATH.
//!
//! Why a separate file: to run commands is one job. Many applications use it through the re-exports in lib.rs.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs a command and gives its stdout (lossy UTF-8) if it exits in `timeout`. None on a spawn failure or a timeout.
/// It discards stderr and ignores the exit status (as Python subprocess.run(...).stdout).
///
/// Why: the probes of the Tap (pactl, ip, aplay …) must not hang the caller.
pub fn run_cmd(arguments: &[&str], timeout: Duration) -> Option<String> {
    run_cmd_full(arguments, timeout).map(|(out, _code)| out)
}

/// Runs a command as run_cmd, and also gives the exit code (-1 if a signal stopped it).
/// Why: some callers must know if the command failed.
pub fn run_cmd_full(arguments: &[&str], timeout: Duration) -> Option<(String, i32)> {
    let (program, rest) = arguments.split_first()?;
    let mut child = match Command::new(program)
        .args(rest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(spawned) => spawned,
        Err(spawn_error) => {
            wbs_log::command_failed(arguments, -1, &spawn_error.to_string());
            return None;
        }
    };
    let mut stdout = child.stdout.take()?;
    let reader = crate::spawn_named("cmd-out", move || {
        let mut output = Vec::new();
        let _ = stdout.read_to_end(&mut output);
        output
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = reader.join().unwrap_or_default();
                return Some((String::from_utf8_lossy(&output).into_owned(), status.code().unwrap_or(-1)));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    wbs_log::command_failed(arguments, -2, &format!("timed out after {:.1} s", timeout.as_secs_f64()));
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return None,
        }
    }
}

/// Tells if `program` is on PATH (Python: shutil.which). Why: the Tap uses an optional tool only when it is installed.
pub fn which(program: &str) -> bool {
    let executable = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH")
        .map(|search_path| std::env::split_paths(&search_path).any(|folder| folder.join(program).is_file() || folder.join(&executable).is_file()))
        .unwrap_or(false)
}
