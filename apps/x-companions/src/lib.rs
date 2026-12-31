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

/// Writes the two JavaScript files and starts the manager.
fn start() -> Result<Manager, String> {
    let folder = data_folder();
    let code = folder.join("code");
    std::fs::create_dir_all(&code).map_err(|error| error.to_string())?;
    std::fs::write(code.join("manager.mjs"), MANAGER).map_err(|error| error.to_string())?;
    std::fs::write(code.join("wrapper.mjs"), WRAPPER).map_err(|error| error.to_string())?;
    let mut child = Command::new(node_program())
        .arg(code.join("manager.mjs"))
        .arg(&folder)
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

/// Does one request of the page and gives the manager's reply.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let mut slot = MANAGER_PROCESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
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
