// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Who holds the clients of the sound server: GET /api/sound?clients=1. The user: "the client limit is 36/256 but why,
//! it should be explaining that this needs 36 because of…".
//!
//! - Each connection to the socket of the sound server is one client. `ss -xp` (the socket list of Linux) gives the
//!   process at the other end of each connection, and /proc gives what that process is.
//! - Each client gets an owner: this Tap, a program that a stopped Tap left running, another Tap, another program, or
//!   unknown (the process is not one that this user can read).
//! - Only the program name, its task, the sound device, the part of the Tap and the process identifier are given. No
//!   user name, no folder, no command line and no environment value leaves this file.
//!
//! Why the answer is a query of its own: GET /api/sound with no query stays as it was. The protocol nodes read each
//! GET with no query, and their ports are open to the network, so the list of programs is not in that answer.
//!
//! Why a separate file: the fill level is one number, and who holds it is a job of its own.

use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Whose client it is, in the order that the answer lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// A program that this Tap runs now.
    ThisTap,
    /// A program that a Tap started and did not stop: that Tap, or the part of it that started the program, is gone.
    LeftOver,
    /// A program that another running Tap runs.
    OtherTap,
    /// A program that is no part of a Tap.
    OtherProgram,
    /// The process at the other end cannot be read.
    Unknown,
}

impl Owner {
    /// Gives the name of the owner in the answer. Why: the XTM (Ward-Beck XTM console) words each group by it.
    fn name(self) -> &'static str {
        match self {
            Owner::ThisTap => "this_tap",
            Owner::LeftOver => "left_over",
            Owner::OtherTap => "other_tap",
            Owner::OtherProgram => "other_program",
            Owner::Unknown => "unknown",
        }
    }
}

/// What /proc says about one process. Why: `classify` decides from it, and the tests make their own.
#[derive(Clone, Debug, Default)]
pub struct Process {
    pub name: String,
    pub parent: u32,
    pub arguments: Vec<String>,
    /// The names of the environment variables of a Tap that the process has (never their values).
    pub tap_variables: Vec<String>,
    /// True for a program that a test copy of the Tap started (WBS_DRY_RUN=1).
    pub test: bool,
}

/// One client of the sound server.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Client {
    pub owner: Owner,
    pub program: String,
    /// "records", "plays", "watches" or "" (the program does not say).
    pub task: &'static str,
    /// The sound device that the program records or plays, else "".
    pub device: String,
    /// The part of the Tap that runs the program (its process name), else "".
    pub part: String,
    pub test: bool,
}

/// The environment variables that show that a Tap started a program. Why: a left over program has no Tap above it.
const TAP_VARIABLES: [&str; 5] = ["WBS_RACK_PARENT", "WBS_TAP_BINARY", "WBS_NO_BROWSER", "WBS_CONFIG", "WBS_PORT"];

/// Tells if the process name is a Tap or a part of one (`ward-beck-<part>`, `wb-<part>`, `tap-<rack>`).
/// Why: a program under one of these belongs to a Tap.
fn is_tap(name: &str) -> bool {
    ["ward-beck", "wb-", "tap-"].iter().any(|start| name.starts_with(start))
}

/// Gives, for each client connection of the socket at `socket_path`, the process identifier at the other end (None when
/// `ss` cannot name it). `listing` is the output of `ss -xpH`.
///
/// Why: a row of the server side gives the inode of its peer; the row with that inode names the process.
pub fn client_processes(listing: &str, socket_path: &str) -> Vec<Option<u32>> {
    // Fields: kind, state, receive queue, send queue, local path, local inode, peer path, peer inode, users.
    let rows: Vec<Vec<&str>> = listing.lines().map(|line| line.split_whitespace().collect()).filter(|fields: &Vec<&str>| fields.len() >= 8).collect();
    let owners: BTreeMap<&str, u32> = rows
        .iter()
        .filter_map(|fields| {
            let users = fields.get(8)?;
            let digits: String = users.split("pid=").nth(1)?.chars().take_while(char::is_ascii_digit).collect();
            Some((fields[5], digits.parse().ok()?))
        })
        .collect();
    rows.iter().filter(|fields| fields[1] == "ESTAB" && fields[4] == socket_path).map(|fields| owners.get(fields[7]).copied()).collect()
}

/// Gives the task and the sound device of a program from its arguments.
/// Why: "why is this client there" is answered by what the program was started to do.
fn task_of(program: &str, arguments: &[String]) -> (&'static str, String) {
    let device = arguments.iter().find_map(|argument| argument.strip_prefix("--device=")).unwrap_or("").to_string();
    let has = |word: &str| arguments.iter().any(|argument| argument == word);
    let task = if has("subscribe") {
        "watches"
    } else if has("--playback") || program.ends_with("play") {
        "plays"
    } else if has("--record") || program.ends_with("rec") || program.ends_with("record") {
        "records"
    } else {
        ""
    };
    (task, device)
}

/// Gives the client of the process `process_id`. `tap_root` is this Tap's first process (its supervisor, or the one
/// process of an unsplit Tap). `look` reads a process.
///
/// Why: the groups of the answer come from it. The rules, in order: a program under this Tap is this Tap's; a program
/// with the settings of a Tap and no parent left is left over; a program under another Tap is that Tap's; else it is
/// another program.
pub fn classify(process_id: Option<u32>, tap_root: u32, look: &dyn Fn(u32) -> Option<Process>) -> Client {
    let unknown = Client { owner: Owner::Unknown, program: String::new(), task: "", device: String::new(), part: String::new(), test: false };
    let Some(process_id) = process_id else { return unknown };
    let Some(process) = look(process_id) else { return unknown };
    let (task, device) = task_of(&process.name, &process.arguments);
    let parent_name = look(process.parent).map(|parent| parent.name).unwrap_or_default();
    // The processes above this one, up to the first process of the machine.
    let mut above: Vec<(u32, String)> = Vec::new();
    let mut next = process.parent;
    while next > 1 && above.len() < 32 {
        let Some(ancestor) = look(next) else { break };
        above.push((next, ancestor.name));
        next = ancestor.parent;
    }
    let orphaned = process.parent <= 1 || parent_name == "systemd";
    let under_this_tap = process_id == tap_root || above.iter().any(|(ancestor, _)| *ancestor == tap_root);
    let owner = if under_this_tap {
        Owner::ThisTap
    } else if orphaned && !process.tap_variables.is_empty() {
        Owner::LeftOver
    } else if above.iter().any(|(_, name)| is_tap(name)) || is_tap(&process.name) {
        Owner::OtherTap
    } else {
        Owner::OtherProgram
    };
    let part = if matches!(owner, Owner::ThisTap | Owner::OtherTap) && is_tap(&parent_name) { parent_name } else { String::new() };
    // Another program keeps its name only: what it plays or records is its own business.
    let (task, device) = if owner == Owner::OtherProgram { ("", String::new()) } else { (task, device) };
    Client { owner, program: process.name, task, device, part, test: process.test && owner != Owner::OtherProgram }
}

/// Gives the groups of equal clients, this Tap's first, each with its count. A left over program and a program of
/// another Tap also give their process identifiers. Why: the command that stops them needs them.
pub fn groups(clients: &[(Option<u32>, Client)]) -> Vec<Value> {
    let mut grouped: BTreeMap<&Client, (usize, Vec<u32>)> = BTreeMap::new();
    for (process_id, client) in clients {
        let entry = grouped.entry(client).or_default();
        entry.0 += 1;
        if matches!(client.owner, Owner::LeftOver | Owner::OtherTap) {
            entry.1.extend(*process_id);
        }
    }
    grouped
        .into_iter()
        .map(|(client, (count, process_ids))| {
            json!({"owner": client.owner.name(), "program": client.program, "task": client.task, "device": client.device, "part": client.part, "test": client.test, "count": count, "pids": process_ids})
        })
        .collect()
}

/// Reads one process from /proc. Why: `classify` needs its name, parent, arguments and the names of its Tap settings.
#[cfg(target_os = "linux")]
fn read_process(process_id: u32) -> Option<Process> {
    let status_line = std::fs::read_to_string(format!("/proc/{process_id}/stat")).ok()?;
    // The format is "process-identifier (command-name) state parent-process-identifier …".
    let open = status_line.find('(')?;
    let close = status_line.rfind(')')?;
    let parent = status_line.get(close + 1..)?.split_whitespace().nth(1)?.parse().ok()?;
    let split = |bytes: Vec<u8>| -> Vec<String> { bytes.split(|byte| *byte == 0).filter(|part| !part.is_empty()).map(|part| String::from_utf8_lossy(part).into_owned()).collect() };
    let environment = split(std::fs::read(format!("/proc/{process_id}/environ")).unwrap_or_default());
    let tap_variables = TAP_VARIABLES.iter().filter(|name| environment.iter().any(|value| value.strip_prefix(**name).is_some_and(|rest| rest.starts_with('=')))).map(|name| name.to_string()).collect();
    Some(Process {
        name: status_line[open + 1..close].to_string(),
        parent,
        arguments: split(std::fs::read(format!("/proc/{process_id}/cmdline")).unwrap_or_default()),
        tap_variables,
        test: environment.iter().any(|value| value == "WBS_DRY_RUN=1"),
    })
}

/// Gives the first process of this Tap: the supervisor of a split Tap, else this process.
#[cfg(target_os = "linux")]
fn tap_root() -> u32 {
    std::env::var("WBS_RACK_PARENT").ok().and_then(|value| value.parse().ok()).unwrap_or_else(std::process::id)
}

/// Gives each client of the sound server with its process identifier, or None when the socket list cannot be read.
#[cfg(target_os = "linux")]
pub fn read_clients(socket_path: &str) -> Option<Vec<(Option<u32>, Client)>> {
    let listing = wbs_common::run_command(&["ss", "-xpH"], std::time::Duration::from_secs(3))?;
    let root = tap_root();
    Some(client_processes(&listing, socket_path).into_iter().map(|process_id| (process_id, classify(process_id, root, &read_process))).collect())
}
/// Gives nothing on other operating systems. Why: the list is of the sound server of Linux.
#[cfg(not(target_os = "linux"))]
pub fn read_clients(_socket_path: &str) -> Option<Vec<(Option<u32>, Client)>> {
    None
}

/// The unit tests of the list.
#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a process for a test.
    fn process(name: &str, parent: u32, arguments: &[&str], tap_variables: &[&str]) -> Process {
        Process { name: name.into(), parent, arguments: arguments.iter().map(|word| word.to_string()).collect(), tap_variables: tap_variables.iter().map(|word| word.to_string()).collect(), test: false }
    }

    /// The process table of the tests: Tap 100 with its part 101, the user's service manager 5, another Tap 300.
    fn look(process_id: u32) -> Option<Process> {
        Some(match process_id {
            5 => process("systemd", 1, &[], &[]),
            100 => process("ward-beck-audio", 5, &[], &[]),
            101 => process("wb-engine", 100, &[], &[]),
            102 => process("parec", 101, &["parec", "--device=wbs_input_bus.monitor"], &["WBS_RACK_PARENT"]),
            200 => process("pactl", 5, &["pactl", "subscribe"], &["WBS_RACK_PARENT"]),
            300 => process("ward-beck-audio", 5, &[], &[]),
            301 => process("pacat", 300, &["pacat", "--playback", "--device=speakers"], &["WBS_PORT"]),
            400 => process("chrome", 5, &["chrome", "--user-data-dir=/home/somebody"], &[]),
            _ => return None,
        })
    }

    /// Checks that each client gets its owner, task and device, and that another program gives its name only.
    #[test]
    fn each_client_gets_its_owner() {
        let client = |process_id| classify(Some(process_id), 100, &look);
        assert_eq!((client(102).owner, client(102).task, client(102).device.as_str(), client(102).part.as_str()), (Owner::ThisTap, "records", "wbs_input_bus.monitor", "wb-engine"));
        assert_eq!((client(200).owner, client(200).task), (Owner::LeftOver, "watches"));
        assert_eq!((client(301).owner, client(301).task), (Owner::OtherTap, "plays"));
        assert_eq!((client(400).owner, client(400).program.as_str(), client(400).device.as_str()), (Owner::OtherProgram, "chrome", ""));
        assert_eq!(classify(None, 100, &look).owner, Owner::Unknown);
        assert_eq!(classify(Some(999), 100, &look).owner, Owner::Unknown);
    }

    /// Checks the groups: equal clients count together, and only Tap leftovers and other Taps give process identifiers.
    #[test]
    fn equal_clients_are_one_group() {
        let clients: Vec<(Option<u32>, Client)> = [200, 200, 102, 400].iter().map(|process_id| (Some(*process_id), classify(Some(*process_id), 100, &look))).collect();
        let grouped = groups(&clients);
        assert_eq!(grouped.iter().map(|group| (group["owner"].as_str().unwrap().to_string(), group["count"].as_u64().unwrap())).collect::<Vec<_>>(), [("this_tap".to_string(), 1), ("left_over".into(), 2), ("other_program".into(), 1)]);
        assert_eq!(grouped[1]["pids"], json!([200, 200]));
        assert_eq!(grouped[2]["pids"], json!([]));
        assert!(!serde_json::to_string(&grouped).unwrap().contains("somebody"));
    }

    /// Checks the parse of the socket list: the server rows of the socket, each with the process of its peer.
    #[test]
    fn the_peer_names_the_process() {
        let listing = "u_str ESTAB 0 0 /run/user/1000/pulse/native 10 * 20 users:((\"pipewire-pulse\",pid=7,fd=1))\n\
                       u_str ESTAB 0 0 * 20 * 10 users:((\"parec\",pid=102,fd=3))\n\
                       u_str ESTAB 0 0 /run/user/1000/pulse/native 11 * 21 users:((\"pipewire-pulse\",pid=7,fd=2))\n\
                       u_str ESTAB 0 0 /run/user/1000/other 12 * 20\n";
        assert_eq!(client_processes(listing, "/run/user/1000/pulse/native"), [Some(102), None]);
    }

    /// Prints the clients of this machine's sound server. It reads only. Run it by hand:
    /// `cargo test -p wbs-diagnostics -- --ignored --nocapture the_clients_of_this_machine`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "reads the sound server of this machine"]
    fn the_clients_of_this_machine() {
        let folder = std::env::var("XDG_RUNTIME_DIR").expect("a runtime folder");
        let clients = read_clients(&format!("{folder}/pulse/native")).expect("the socket list");
        println!("{} clients\n{}", clients.len(), serde_json::to_string_pretty(&groups(&clients)).unwrap());
    }
}
