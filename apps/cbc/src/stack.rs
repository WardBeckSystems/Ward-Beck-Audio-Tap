// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! POWER of the CBC test stack. The user, 2026-12-11: "i cant run them".
//!
//! - The four applications are containers (docker-compose.mxl-demo.yml).
//! - POST /api/cbc/stack {"power": true} runs start-mxl-demo.sh. The script makes the MXL domain, then runs
//!   `docker compose up -d`. The first time, docker pulls the images.
//! - POST /api/cbc/stack {"power": false} runs `docker compose down`.
//! - Each command runs on its own thread. GET /api/cbc/status gives `stack`: {state, log (the last lines), dir}.
//! - The Tap looks for the compose file in $WBS_TAP_REPO, then in the source tree that this Tap was built from.
//!
//! Why a separate file: the start and stop of the containers is one job, apart from the HTTP proxy. plugin.rs calls
//! `power` and `state`.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The compose file of the stack. Why: `dir` finds the stack folder by this file.
const COMPOSE: &str = "docker-compose.mxl-demo.yml";
/// The number of log lines to keep. Why: the page shows only the last lines.
const LOG_LINES: usize = 40;

/// The POWER state ("idle", "starting", "stopping", "up", "down", "error") and the command log.
/// Why: the status shows what POWER did last.
struct Stack { state: &'static str, log: Vec<String> }

/// Locks the POWER state. Why: the command thread writes it and the routes read it.
fn st() -> MutexGuard<'static, Stack> {
    static S: OnceLock<Mutex<Stack>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Stack { state: "idle", log: Vec::new() })).lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the folder that holds docker-compose.mxl-demo.yml and start-mxl-demo.sh.
/// Why: the commands must run in that folder.
fn dir() -> Option<PathBuf> {
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::env::var_os("WBS_TAP_REPO").map(PathBuf::from).into_iter().chain([built])
        .find(|d| d.join(COMPOSE).is_file()).and_then(|d| d.canonicalize().ok())
}

/// Gives what POWER did last, the log and the folder of the stack. Why: GET /api/cbc/status gives it as `stack`.
pub fn state() -> Value {
    let s = st();
    json!({"state": s.state, "log": s.log, "dir": dir().map(|d| d.display().to_string())})
}

/// Adds one line to the log and keeps the last 40 lines. Why: the page shows the output of docker.
fn say(line: String) {
    let mut s = st();
    s.log.push(line);
    let n = s.log.len();
    if n > LOG_LINES { s.log.drain(..n - LOG_LINES); }
}

/// Starts or stops the stack on a new thread, for POST {"power": bool}. Only one command runs at a time; a second
/// command gives `Err`.
///
/// Why: the user must start the CBC applications from the page. After the command, the generator poll runs again.
pub fn power(on: bool) -> Result<Value, String> {
    let d = dir().ok_or_else(|| format!("{COMPOSE} not found (set WBS_TAP_REPO to the Ward-Beck-Audio-Tap folder)"))?;
    {
        let mut s = st();
        if matches!(s.state, "starting" | "stopping") { return Err(format!("already {}", s.state)); }
        s.state = if on { "starting" } else { "stopping" };
        s.log.clear();
    }
    wbs_common::spawn_named("cbc-stack", move || {
        let mut cmd = if on {
            let mut c = Command::new("bash");
            c.arg(d.join("start-mxl-demo.sh"));
            c
        } else {
            let mut c = Command::new("docker");
            c.args(["compose", "-f", COMPOSE, "down"]);
            c
        };
        cmd.current_dir(&d).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let end = match cmd.spawn() {
            Err(e) => { say(format!("could not run: {e}")); "error" }
            Ok(mut child) => {
                // Read stderr (the progress of docker) on its own thread, and stdout on this thread.
                let err = child.stderr.take().map(|e| wbs_common::spawn_named("cbc-stderr", move || BufReader::new(e).lines().map_while(Result::ok).for_each(say)));
                if let Some(o) = child.stdout.take() { BufReader::new(o).lines().map_while(Result::ok).for_each(say); }
                if let Some(t) = err { let _ = t.join(); }
                match child.wait() {
                    Ok(x) if x.success() => if on { "up" } else { "down" },
                    Ok(x) => { say(format!("exited {x}")); "error" }
                    Err(e) => { say(format!("{e}")); "error" }
                }
            }
        };
        st().state = end;
        crate::poll_cbc_generator();
    });
    Ok(state())
}
