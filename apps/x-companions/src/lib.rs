// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! COMPANIONS: the Tap's side of the plugin importer and wrapper (node/manager.mjs).
//!
//! Why: the plugins are JavaScript, so Node runs them. This crate keeps one Node process, passes each request of the
//! XTM (Ward-Beck XTM console) to it as one line of JSON (JavaScript Object Notation) and gives back its reply.

use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod plugin;
pub use plugin::plug;

const MANAGER: &str = include_str!("../node/manager.mjs");
const WRAPPER: &str = include_str!("../node/wrapper.mjs");
const GUARD: &str = include_str!("../node/guard.mjs");
/// The variable that tells the manager, and through it the guard of each plugin, which ports this Tap serves.
const REFUSED_PORTS: &str = "WBS_COMPANIONS_REFUSED_PORTS";
/// The first port after each base of the panel ports, and how many panels each has (host/src/panels.rs, which has a
/// test that these are its ports).
const PANEL_BASES: [u16; 2] = [7880, 7890];
const PANELS_OF_A_BASE: u16 = 8;
/// An import downloads a plugin and, the first time, the wrapper package.
const LONGEST_REQUEST: Duration = Duration::from_secs(120);

/// The Node process and its two pipes.
struct Manager {
    child: Child,
    input: ChildStdin,
    replies: Receiver<String>,
    number: u64,
}

static MANAGER_PROCESS: Mutex<Option<Manager>> = Mutex::new(None);

/// The folder of the imported plugins: WBS_COMPANIONS_DIR, else beside the Tap's other data.
fn data_folder() -> PathBuf {
    std::env::var_os("WBS_COMPANIONS_DIR").map(PathBuf::from).unwrap_or_else(|| {
        let own = wbs_log::test_folder(); // a test never uses the folder of the user
        own.unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/ward-beck-audio-tap")).join("companions")
    })
}

/// The Node to run: WBS_NODE, else the newest of nvm (Node Version Manager), else `node` of the path.
fn node_program() -> PathBuf {
    if let Some(program) = std::env::var_os("WBS_NODE") {
        return program.into();
    }
    let versions = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".nvm/versions/node");
    let newest = std::fs::read_dir(versions).into_iter().flatten().flatten().max_by_key(|entry| {
        let name = entry.file_name().to_string_lossy().trim_start_matches('v').to_string();
        name.split('.').map(|part| part.parse().unwrap_or(0)).collect::<Vec<u64>>()
    });
    newest.map_or_else(|| "node".into(), |entry| entry.path().join("bin/node"))
}

/// Gives the ports that this Tap serves its API (Application Programming Interface) on: the Tap port and each panel
/// port.
///
/// Why: a plugin may not call them (node/guard.mjs). A plugin sends what a page typed in its settings, from this
/// computer and with no Origin, and so would pass by the confirmation on the Tap (host/src/confirm.rs).
pub fn refused_ports() -> Vec<u16> {
    let panels = PANEL_BASES.iter().flat_map(|base| (1..=PANELS_OF_A_BASE).map(move |number| base + number));
    std::iter::once(wbs_common::port()).chain(panels).collect()
}

/// Gives `refused_ports` as the comma list of the variable.
fn refused_ports_text() -> String {
    refused_ports().iter().map(u16::to_string).collect::<Vec<String>>().join(",")
}

/// Writes the three JavaScript files and starts the manager.
fn start() -> Result<Manager, String> {
    let folder = data_folder();
    let code = folder.join("code");
    std::fs::create_dir_all(&code).map_err(|error| error.to_string())?;
    std::fs::write(code.join("manager.mjs"), MANAGER).map_err(|error| error.to_string())?;
    std::fs::write(code.join("wrapper.mjs"), WRAPPER).map_err(|error| error.to_string())?;
    std::fs::write(code.join("guard.mjs"), GUARD).map_err(|error| error.to_string())?;
    let mut child = Command::new(node_program())
        .arg(code.join("manager.mjs"))
        .arg(&folder)
        .env(REFUSED_PORTS, refused_ports_text())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "NODE IS NOT INSTALLED".to_string())?;
    let input = child.stdin.take().ok_or("no pipe to Node")?;
    let output = child.stdout.take().ok_or("no pipe from Node")?;
    let (sender, replies) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Ok(Manager { child, input, replies, number: 0 })
}

/// The words of the refusal while another request is being done (503 on the route, plugin.rs).
pub const BUSY: &str = "BUSY: THE PLUGIN MANAGER DOES ANOTHER REQUEST";

/// Does one request of the page and gives the manager's reply. While another request is being done it gives `BUSY` at
/// once.
///
/// Why not wait: the manager does one request at a time, and an import can take `LONGEST_REQUEST`; each page that
/// polled then held a request thread of the Tap for that long (WardBeckSystems/WBSps.ca-Site-building-tools#41).
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let mut slot = match MANAGER_PROCESS.try_lock() {
        Ok(slot) => slot,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return Err(BUSY.to_string()),
    };
    if slot.as_mut().is_none_or(|manager| !matches!(manager.child.try_wait(), Ok(None))) {
        match start() {
            Ok(manager) => *slot = Some(manager),
            Err(error) => return Ok(json!({"error": error, "imported": [], "instances": []})),
        }
    }
    let manager = slot.as_mut().ok_or("no manager")?;
    manager.number += 1;
    let mut line = request.clone();
    line.insert("number".into(), json!(manager.number));
    writeln!(manager.input, "{}", Value::Object(line)).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + LONGEST_REQUEST;
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        let text = manager.replies.recv_timeout(wait).map_err(|_| "the plugin manager did not answer".to_string())?;
        let reply: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        if reply["number"].as_u64() == Some(manager.number) {
            return Ok(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The manager is told the Tap port and the 16 panel ports, and the guard that Node loads is the one of this build.
    #[test]
    fn the_guard_gets_the_ports_of_this_tap() {
        let ports = refused_ports();
        assert_eq!(ports[0], wbs_common::port());
        assert_eq!(ports[1..], [7881, 7882, 7883, 7884, 7885, 7886, 7887, 7888, 7891, 7892, 7893, 7894, 7895, 7896, 7897, 7898]);
        assert_eq!(refused_ports_text().split(',').count(), 17);
        assert!(GUARD.contains(REFUSED_PORTS) && MANAGER.contains(REFUSED_PORTS) && MANAGER.contains("guard.mjs"));
    }

    /// A second request does not wait for the first: it is told that the manager is busy, at once.
    #[test]
    fn a_second_request_is_told_busy() {
        let first = MANAGER_PROCESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let start = Instant::now();
        let second = post(&Map::new());
        assert_eq!(second, Err(BUSY.to_string()));
        assert!(start.elapsed() < Duration::from_secs(5), "it waited {:?}", start.elapsed());
        let route = wbs_plugin::Plugin::post(&plugin::CompanionsPlugin, "/api/companions", "{}");
        assert!(matches!(route, Some(Ok(wbs_plugin::Reply::Json(503, _)))), "the route answers 503");
        drop(first);
    }
}
