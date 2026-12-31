// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! POWER of the CBC (Canadian Broadcasting Corporation) test stack. The user, 2026-12-11: "i cant run them".
//!
//! - The four applications are containers (docker-compose.mxl-demo.yml).
//! - POST /api/cbc/stack {"power": true}: the Tap makes the MXL (Media eXchange Layer) domain and puts the clip in place (domain.rs), then
//!   runs start-mxl-demo.sh, which runs `docker compose up -d` for each application. The first time, docker pulls
//!   the images.
//! - POST /api/cbc/stack {"power": false} runs `docker compose down`. It also holds the lab supervision
//!   (supervise.rs) until the next POWER on: the file `cbc-stack.stopped` beside tap.json.
//! - Each command runs on its own thread. GET /api/cbc/status gives `stack`: {state, log (the last lines), the stack folder, fix,
//!   supervised, stopped_by_user, restarts}.
//! - The Tap looks for the compose file in $WBS_TAP_REPO, then in `lab/` beside the binary, then in the data folder's
//!   `lab/` (where install.sh puts the package's `lab/`), then in the source tree that this Tap was built from.
//! - The images are linux/amd64, and the stack needs /dev/shm: POWER on refuses another machine, with the reason
//!   (`fix`).
//!
//! Why a separate file: the start and stop of the containers is one job, apart from the HTTP (HyperText Transfer Protocol) proxy. plugin.rs calls
//! `power` and `state`; supervise.rs calls `start`.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The compose file of the stack. Why: `stack_folder` finds the stack folder by this file.
const COMPOSE: &str = "docker-compose.mxl-demo.yml";
/// The number of log lines to keep. Why: the page shows only the last lines.
const LOG_LINES: usize = 40;

/// The POWER state ("idle", "starting", "stopping", "up", "down", "error") and the command log.
/// Why: the status shows what POWER did last.
struct Stack { state: &'static str, log: Vec<String> }

/// Locks the POWER state. Why: the command thread writes it and the routes read it.
fn power_state() -> MutexGuard<'static, Stack> {
    static POWER_STATE: OnceLock<Mutex<Stack>> = OnceLock::new();
    POWER_STATE.get_or_init(|| Mutex::new(Stack { state: "idle", log: Vec::new() })).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the folder that holds docker-compose.mxl-demo.yml and start-mxl-demo.sh.
/// Why: the commands must run in that folder.
pub fn stack_folder() -> Option<PathBuf> {
    let beside_binary = std::env::current_exe().ok().and_then(|executable| executable.parent().map(|parent| parent.join("lab")));
    let candidates = std::env::var_os("WBS_TAP_REPO").map(PathBuf::from).into_iter()
        .chain(beside_binary)
        .chain([wbs_common::site::data_folder().join("lab"), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")]);
    pick(candidates)
}

/// Gives the first folder that holds the compose file, canonical. Why: stack_folder() and the test of the order use it.
fn pick(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|folder| folder.join(COMPOSE).is_file()).and_then(|folder| folder.canonicalize().ok())
}

/// Gives the reason why this machine cannot run the stack, or None: the images are linux/amd64 and the MXL domain is
/// in /dev/shm. Why: POWER on refuses with the reason, and the page shows it as `fix`.
pub fn refusal(linux: bool, architecture: &str) -> Option<String> {
    if !linux {
        Some("the CBC stack needs Linux (Docker host network, /dev/shm MXL)".into())
    } else if architecture != "x86_64" {
        Some(format!("the CBC images are linux/amd64 and this machine is {architecture}: run the stack on an x86_64 Linux box"))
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
    wbs_common::profile::configuration_path().with_file_name("cbc-stack.stopped")
}

/// Tells if the user powered the stack off (and did not power it on again). Why: the supervision must not fight it.
pub fn stopped_by_user() -> bool {
    stopped_file().is_file()
}

/// Gives what POWER did last, the log, the folder of the stack, the reason it cannot run, and the supervision.
/// Why: GET /api/cbc/status gives it as `stack`.
pub fn state() -> Value {
    let mut status = {
        let power = power_state();
        json!({"state": power.state, "log": power.log})
    };
    status["dir"] = json!(stack_folder().map(|folder| folder.display().to_string()));
    status["fix"] = json!(refused());
    let user = stopped_by_user();
    status["stopped_by_user"] = json!(user);
    status["supervised"] = json!(wbs_common::profile::gates().docker_extras && !user && refused().is_none());
    status["restarts"] = json!(crate::supervise::restarts());
    status
}

/// Tells if a POWER command runs now. Why: the supervision waits for it.
pub fn busy() -> bool {
    matches!(power_state().state, "starting" | "stopping")
}

/// Adds one line to the log and keeps the last 40 lines. Why: the page shows the output of docker.
fn say(line: String) {
    let mut power = power_state();
    power.log.push(line);
    let line_count = power.log.len();
    if line_count > LOG_LINES { power.log.drain(..line_count - LOG_LINES); }
}

/// POWER from the user (POST {"power": true or false}): start() and, for off, the hold of the supervision (on clears it).
///
/// Why: the user must start the CBC applications from the page, and the lab supervision must not fight a POWER off.
pub fn power(on: bool) -> Result<Value, String> {
    let status = start(on)?;
    let path = stopped_file();
    let outcome = if on { std::fs::remove_file(&path).or(Ok(())) } else { path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, "")) };
    if let Err(error) = outcome {
        wbs_log::warn("cbc", &format!("{}: {error}", path.display()));
    }
    Ok(status)
}

/// Starts or stops the stack on a new thread. Only one command runs at a time; a second command gives `Err`. On
/// refuses a machine that cannot run the stack (refused()).
///
/// Why: power() and the supervision start the stack. After the command, the generator poll runs again.
pub fn start(on: bool) -> Result<Value, String> {
    if let (true, Some(why)) = (on, refused()) {
        return Err(why);
    }
    let folder = stack_folder().ok_or_else(|| format!("{COMPOSE} not found (set WBS_TAP_REPO to the Ward-Beck-Audio-Tap folder)"))?;
    {
        let mut power = power_state();
        if matches!(power.state, "starting" | "stopping") { return Err(format!("already {}", power.state)); }
        power.state = if on { "starting" } else { "stopping" };
        power.log.clear();
    }
    wbs_common::spawn_named("cbc-stack", move || {
        if on {
            if let Err(error) = crate::domain::make(&folder, std::path::Path::new("/dev/shm")) {
                say(format!("MXL domain: {error}"));
            }
            crate::domain::clip(&folder, &say);
        }
        let mut command = if on {
            let mut command = Command::new("bash");
            command.arg(folder.join("start-mxl-demo.sh"));
            command
        } else {
            let mut command = Command::new("docker");
            command.args(["compose", "-f", COMPOSE, "down"]);
            command
        };
        command.current_dir(&folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let end = match command.spawn() {
            Err(error) => { say(format!("could not run: {error}")); "error" }
            Ok(mut child) => {
                // Read the standard error (the progress of docker) on its own thread, and the standard output on this thread.
                let error_reader = child.stderr.take().map(|error| wbs_common::spawn_named("cbc-stderr", move || BufReader::new(error).lines().map_while(Result::ok).for_each(say)));
                if let Some(output) = child.stdout.take() { BufReader::new(output).lines().map_while(Result::ok).for_each(say); }
                if let Some(error_thread) = error_reader { let _ = error_thread.join(); }
                match child.wait() {
                    Ok(exit_status) if exit_status.success() => if on { "up" } else { "down" },
                    Ok(exit_status) => { say(format!("exited {exit_status}")); "error" }
                    Err(error) => { say(format!("{error}")); "error" }
                }
            }
        };
        power_state().state = end;
        crate::poll_cbc_generator();
    });
    Ok(state())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_folder_takes_the_first_folder_with_the_compose_file() {
        let scratch = std::env::temp_dir().join(format!("wbs-cbc-dir-{}", std::process::id()));
        let (repository, lab, data) = (scratch.join("repo"), scratch.join("bin/lab"), scratch.join("data/lab"));
        for folder in [&lab, &data] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(COMPOSE), "").unwrap();
        }
        std::fs::create_dir_all(&repository).unwrap();
        // WBS_TAP_REPO with no compose file is passed over; lab/ beside the binary comes before the data folder.
        assert_eq!(pick([repository.clone(), lab.clone(), data.clone()]), lab.canonicalize().ok());
        std::fs::write(repository.join(COMPOSE), "").unwrap();
        assert_eq!(pick([repository.clone(), lab.clone(), data.clone()]), repository.canonicalize().ok());
        assert_eq!(pick([scratch.join("none"), data.clone()]), data.canonicalize().ok());
        assert_eq!(pick([scratch.join("none")]), None);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn stack_needs_an_intel_compatible_linux_machine() {
        assert_eq!(refusal(true, "x86_64"), None);
        assert!(refusal(true, "aarch64").is_some_and(|reason| reason.contains("linux/amd64") && reason.contains("aarch64")));
        assert!(refusal(false, "x86_64").is_some_and(|reason| reason.contains("needs Linux")));
    }
}
