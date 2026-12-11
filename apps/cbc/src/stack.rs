// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CBC test stack's POWER (user, 2026-12-11: "i cant run them"): the four applications are containers
//! (docker-compose.mxl-demo.yml); POST /api/cbc/stack {"power": true} runs start-mxl-demo.sh (the MXL domain, then
//! `docker compose up -d`, pulling the images the first time), {"power": false} runs `docker compose down`.
//! Each runs on its own thread; GET /api/cbc/status carries `stack`: {state, log (its last lines), dir}.
//! The compose file is looked for in $WBS_TAP_REPO, then the source tree this TAP was built from.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};

const COMPOSE: &str = "docker-compose.mxl-demo.yml";
const LOG_LINES: usize = 40;

struct Stack { state: &'static str, log: Vec<String> }

fn st() -> MutexGuard<'static, Stack> {
    static S: OnceLock<Mutex<Stack>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Stack { state: "idle", log: Vec::new() })).lock().unwrap_or_else(|e| e.into_inner())
}

/// the folder holding docker-compose.mxl-demo.yml and start-mxl-demo.sh
fn dir() -> Option<PathBuf> {
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::env::var_os("WBS_TAP_REPO").map(PathBuf::from).into_iter().chain([built])
        .find(|d| d.join(COMPOSE).is_file()).and_then(|d| d.canonicalize().ok())
}

/// GET: what POWER last did, and where the stack lives
pub fn state() -> Value {
    let s = st();
    json!({"state": s.state, "log": s.log, "dir": dir().map(|d| d.display().to_string())})
}

fn say(line: String) {
    let mut s = st();
    s.log.push(line);
    let n = s.log.len();
    if n > LOG_LINES { s.log.drain(..n - LOG_LINES); }
}

/// POST {"power": bool}: start or stop the stack (one at a time)
pub fn power(on: bool) -> Result<Value, String> {
    let d = dir().ok_or_else(|| format!("{COMPOSE} not found (set WBS_TAP_REPO to the Ward-Beck-Audio-Tap folder)"))?;
    {
        let mut s = st();
        if matches!(s.state, "starting" | "stopping") { return Err(format!("already {}", s.state)); }
        s.state = if on { "starting" } else { "stopping" };
        s.log.clear();
    }
    std::thread::spawn(move || {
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
                // stderr on its own thread (docker's progress), stdout here
                let err = child.stderr.take().map(|e| std::thread::spawn(move || BufReader::new(e).lines().map_while(Result::ok).for_each(say)));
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
