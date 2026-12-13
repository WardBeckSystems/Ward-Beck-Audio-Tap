// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! POWER of the CBC test stack. The user, 2026-12-11: "i cant run them".
//!
//! - The four applications are containers (docker-compose.mxl-demo.yml).
//! - POST /api/cbc/stack {"power": true}: the Tap makes the MXL domain and puts the clip in place (domain.rs), then
//!   runs start-mxl-demo.sh, which runs `docker compose up -d` for each application. The first time, docker pulls
//!   the images.
//! - POST /api/cbc/stack {"power": false} runs `docker compose down`. It also holds the lab supervision
//!   (supervise.rs) until the next POWER on: the file `cbc-stack.stopped` beside tap.json.
//! - Each command runs on its own thread. GET /api/cbc/status gives `stack`: {state, log (the last lines), dir, fix,
//!   supervised, stopped_by_user, restarts}.
//! - The Tap looks for the compose file in $WBS_TAP_REPO, then in `lab/` beside the binary, then in the data folder's
//!   `lab/` (where install.sh puts the package's `lab/`), then in the source tree that this Tap was built from.
//! - The images are linux/amd64, and the stack needs /dev/shm: POWER on refuses another machine, with the reason
//!   (`fix`).
//!
//! Why a separate file: the start and stop of the containers is one job, apart from the HTTP proxy. plugin.rs calls
//! `power` and `state`; supervise.rs calls `start`.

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
pub fn dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("lab")));
    let cands = std::env::var_os("WBS_TAP_REPO").map(PathBuf::from).into_iter()
        .chain(exe)
        .chain([wbs_common::site::data_dir().join("lab"), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")]);
    pick(cands)
}

/// Gives the first folder that holds the compose file, canonical. Why: dir() and the test of the order use it.
fn pick(cands: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|d| d.join(COMPOSE).is_file()).and_then(|d| d.canonicalize().ok())
}

/// Gives the reason why this machine cannot run the stack, or None: the images are linux/amd64 and the MXL domain is
/// in /dev/shm. Why: POWER on refuses with the reason, and the page shows it as `fix`.
pub fn refusal(linux: bool, arch: &str) -> Option<String> {
    if !linux {
        Some("the CBC stack needs Linux (Docker host network, /dev/shm MXL)".into())
    } else if arch != "x86_64" {
        Some(format!("the CBC images are linux/amd64 and this machine is {arch}: run the stack on an x86_64 Linux box"))
    } else {
        None
    }
}

/// Gives refusal() for this machine. Why: power(), state() and the supervision ask it.
pub fn refused() -> Option<String> {
    refusal(cfg!(target_os = "linux"), std::env::consts::ARCH)
}

/// Gives the file that holds the user's POWER off (beside tap.json). Why: the hold must stay after a restart.
fn stopped_file() -> PathBuf {
    wbs_common::profile::config_path().with_file_name("cbc-stack.stopped")
}

/// Tells if the user powered the stack off (and did not power it on again). Why: the supervision must not fight it.
pub fn stopped_by_user() -> bool {
    stopped_file().is_file()
}

/// Gives what POWER did last, the log, the folder of the stack, the reason it cannot run, and the supervision.
/// Why: GET /api/cbc/status gives it as `stack`.
pub fn state() -> Value {
    let mut v = {
        let s = st();
        json!({"state": s.state, "log": s.log})
    };
    v["dir"] = json!(dir().map(|d| d.display().to_string()));
    v["fix"] = json!(refused());
    let user = stopped_by_user();
    v["stopped_by_user"] = json!(user);
    v["supervised"] = json!(wbs_common::profile::gates().docker_extras && !user && refused().is_none());
    v["restarts"] = json!(crate::supervise::restarts());
    v
}

/// Tells if a POWER command runs now. Why: the supervision waits for it.
pub fn busy() -> bool {
    matches!(st().state, "starting" | "stopping")
}

/// Adds one line to the log and keeps the last 40 lines. Why: the page shows the output of docker.
fn say(line: String) {
    let mut s = st();
    s.log.push(line);
    let n = s.log.len();
    if n > LOG_LINES { s.log.drain(..n - LOG_LINES); }
}

/// POWER from the user (POST {"power": bool}): start() and, for off, the hold of the supervision (on clears it).
///
/// Why: the user must start the CBC applications from the page, and the lab supervision must not fight a POWER off.
pub fn power(on: bool) -> Result<Value, String> {
    let v = start(on)?;
    let f = stopped_file();
    let r = if on { std::fs::remove_file(&f).or(Ok(())) } else { f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&f, "")) };
    if let Err(e) = r {
        wbs_log::warn("cbc", &format!("{}: {e}", f.display()));
    }
    Ok(v)
}

/// Starts or stops the stack on a new thread. Only one command runs at a time; a second command gives `Err`. On
/// refuses a machine that cannot run the stack (refused()).
///
/// Why: power() and the supervision start the stack. After the command, the generator poll runs again.
pub fn start(on: bool) -> Result<Value, String> {
    if let (true, Some(why)) = (on, refused()) {
        return Err(why);
    }
    let d = dir().ok_or_else(|| format!("{COMPOSE} not found (set WBS_TAP_REPO to the Ward-Beck-Audio-Tap folder)"))?;
    {
        let mut s = st();
        if matches!(s.state, "starting" | "stopping") { return Err(format!("already {}", s.state)); }
        s.state = if on { "starting" } else { "stopping" };
        s.log.clear();
    }
    wbs_common::spawn_named("cbc-stack", move || {
        if on {
            if let Err(e) = crate::domain::make(&d, std::path::Path::new("/dev/shm")) {
                say(format!("MXL domain: {e}"));
            }
            crate::domain::clip(&d, &say);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_takes_the_first_folder_with_the_compose_file() {
        let t = std::env::temp_dir().join(format!("wbs-cbc-dir-{}", std::process::id()));
        let (repo, lab, data) = (t.join("repo"), t.join("bin/lab"), t.join("data/lab"));
        for d in [&lab, &data] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join(COMPOSE), "").unwrap();
        }
        std::fs::create_dir_all(&repo).unwrap();
        // WBS_TAP_REPO with no compose file is passed over; lab/ beside the binary comes before the data folder.
        assert_eq!(pick([repo.clone(), lab.clone(), data.clone()]), lab.canonicalize().ok());
        std::fs::write(repo.join(COMPOSE), "").unwrap();
        assert_eq!(pick([repo.clone(), lab.clone(), data.clone()]), repo.canonicalize().ok());
        assert_eq!(pick([t.join("none"), data.clone()]), data.canonicalize().ok());
        assert_eq!(pick([t.join("none")]), None);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn stack_needs_x86_64_linux() {
        assert_eq!(refusal(true, "x86_64"), None);
        assert!(refusal(true, "aarch64").is_some_and(|r| r.contains("linux/amd64") && r.contains("aarch64")));
        assert!(refusal(false, "x86_64").is_some_and(|r| r.contains("needs Linux")));
    }
}
