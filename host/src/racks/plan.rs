// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The process plan: which plugin crate runs in which process, and the worker processes. build.rs writes it from
//! host/racks.toml. Also the names of the processes (`ward-beck-<name>`) and their process id slots (444000 + the
//! place in the plan).
//!
//! Why a separate file: the plan is data, decided beside Cargo.toml. The other files only ask it.

/// One process of the plan. Why: the supervisor starts one child for each.
#[derive(Clone, Copy, Debug)]
pub struct PlannedProcess {
    /// The name: `ward-beck-<name>` in a process list ("router", "is04", "turret-3").
    pub name: &'static str,
    /// Its plugin crates. A worker process has the one crate of its worker.
    pub crates: &'static [&'static str],
    /// For a worker process: the worker kind of its crate and its number ("stn", 3). None: a plugin process.
    pub worker: Option<(&'static str, u32)>,
}

include!(concat!(env!("OUT_DIR"), "/racks_plan.rs"));

/// The first process id that the processes take: the supervisor's slot. Process number `place` of the plan (from 1)
/// takes PROCESS_ID_BASE + place.
/// Why: user, 2026-12-13: "can we start all the processes with 444" (CM444 COMPUTER).
pub const PROCESS_ID_BASE: u32 = 444_000;

/// Gives the process of `name`. Why: each part of the host finds a process by its name.
pub fn find(name: &str) -> Option<&'static PlannedProcess> {
    PLAN.iter().find(|process| process.name == name)
}

/// Gives the plugin process of the plugin crate `crate_name` (the first process when no line names it; build.rs already
/// put each plugged crate in a process). Why: `racks::plugs` decides the plug-in from it.
pub fn rack_of(crate_name: &str) -> &'static str {
    PLAN.iter().find(|process| process.worker.is_none() && process.crates.contains(&crate_name)).map(|process| process.name).unwrap_or(PLAN[0].name)
}

/// Tells if this Tap carries `process` (the install choice, wbs_common::modules). A worker process goes with the
/// process of its plugin. Why: a module that was left out has no process (Ward-Beck-Audio-Tap#84).
pub fn chosen(process: &PlannedProcess) -> bool {
    let name = match process.worker {
        Some(_) => rack_of(process.crates.first().copied().unwrap_or("")),
        None => process.name,
    };
    wbs_common::modules::current().runs(name)
}

/// Gives the names of the processes that run, in the start order. Why: the supervisor starts one child for each.
pub fn racks() -> Vec<&'static str> {
    PLAN.iter().filter(|process| !process.crates.is_empty() && chosen(process)).map(|process| process.name).collect()
}

/// Gives the names of the processes that serve routes (no worker processes). Why: the supervisor asks only these for
/// a route, the hop of a flow and the parameters; a worker has no plugin.
pub fn serving() -> Vec<&'static str> {
    PLAN.iter().filter(|process| !process.crates.is_empty() && process.worker.is_none() && chosen(process)).map(|process| process.name).collect()
}

/// Gives the crates of `rack`. Why: GET /api/processes lists them.
pub fn crates_of(rack: &str) -> &'static [&'static str] {
    find(rack).map(|process| process.crates).unwrap_or(&[])
}

/// Gives the worker of `rack` (kind, number), if it is a worker process. Why: plug_all and the plugin ask it.
pub fn worker_of(rack: &str) -> Option<(&'static str, u32)> {
    find(rack).and_then(|process| process.worker)
}

/// Gives each worker of the plan that runs in its own process: "<crate>:<kind>:<number>". Why: the plugin's own process
/// then does not run these workers itself (wbs_plugin::process::worker_elsewhere).
pub fn split_workers() -> Vec<String> {
    PLAN.iter().filter_map(|process| process.worker.map(|(kind, number)| format!("{}:{kind}:{number}", process.crates.first().copied().unwrap_or("")))).collect()
}

/// Tells if `rack` holds the parameter registry, its change log and the plugin catalogue. Why: see racks.toml.
pub fn is_master(rack: &str) -> bool {
    rack == MASTER
}

/// Gives the process id slot of `rack`: its place in the plan, from 1 (the supervisor is 0). Why: PROCESS_ID_BASE +
/// slot is its process id.
pub fn slot(rack: &str) -> Option<u32> {
    PLAN.iter().position(|process| process.name == rack).map(|position| position as u32 + 1)
}

/// Gives the process id that the process in `slot` aims at in the generation `generation` of the processes: 444000 +
/// 200 × (generation modulo 5) + slot. Generation 0 is the first start; each rolling upgrade is the next (roll.rs).
/// Why: during a rolling upgrade the old process still holds its process id while its new one starts, so the new one
/// takes the same slot in the next two hundred: every process id stays 444nnn (user, 2026-12-13: "start all the
/// processes with 444").
pub fn process_id_for(slot: u32, generation: u32) -> u32 {
    PROCESS_ID_BASE + 200 * (generation % 5) + slot
}

/// Tells if this Tap aims its processes at the process ids 444nnn: the Tap on the house port 8467 does, a Tap on
/// another WBS_PORT does not (the kernel picks its process ids). WBS_PID_AIM=1 or 0 says it outright.
///
/// Why: the slots are one set for the whole machine. A second split Tap beside the live one (the Self-Test on :18467,
/// a racks test) aimed at the same 444nnn process ids, so the two took each other's slots and a log or a person read a test
/// Tap's process as the live Tap's (Ward-Beck-Audio-Tap#65).
pub fn aims_process_ids() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("WBS_PID_AIM").map(|setting| setting.trim().to_string()).as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => wbs_common::port() == 8467,
    })
}

/// Tells if a rolling upgrade stops `rack` before its new process starts (racks.toml `stop_first`). Why: roll.rs.
pub fn stops_first(rack: &str) -> bool {
    STOP_FIRST.contains(&rack)
}

/// Tells if `rack` starts on its first want, not at boot (racks.toml `lazy`, a worker process), unless
/// WBS_LAZY_RACKS=0. Why: a worker with nothing routed to it needs no process (Ward-Beck-Audio-Tap#38).
pub fn is_lazy(rack: &str) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("WBS_LAZY_RACKS").map_or(true, |setting| setting.trim() != "0")) && LAZY.contains(&rack)
}

/// Gives the worker process that runs the worker `kind` number `number` of the crate `crate_name`. Why: a plugin asks the
/// supervisor to start its worker by crate, kind and number (wbs_plugin::process::wake_worker); the supervisor knows
/// processes by name.
pub fn worker_rack(crate_name: &str, kind: &str, number: u32) -> Option<&'static str> {
    PLAN.iter().find(|process| process.worker == Some((kind, number)) && process.crates.first() == Some(&crate_name)).map(|process| process.name)
}

/// Gives the file name of the process `name`: `ward-beck-<name>`. Why: the hard link that a child runs from and its
/// first argument value carry it; a system monitor shows it (user, 2026-12-13: "Ward-beck=thing-that-is-doing-things").
pub fn executable_name(name: &str) -> String {
    format!("ward-beck-{name}")
}

/// Gives the process name (the command name, at most 15 bytes on Linux) of `name`: `ward-beck-<name>` when it fits, else
/// `wb-<name>` (cut to 15). Why: ps, top and the tests count the processes by it; the long form is the file name.
pub fn command_name(name: &str) -> String {
    let long = executable_name(name);
    if long.len() <= 15 {
        return long;
    }
    let mut short = format!("wb-{name}");
    while short.len() > 15 {
        short.pop();
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each plugged crate is in exactly one plugin process, each name is once in the plan, and the master is a plugin
    /// process. Why: a crate in two processes would run two times.
    #[test]
    fn each_crate_in_one_process() {
        let mut seen = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        for process in PLAN {
            assert!(names.insert(process.name), "{} is twice in the plan", process.name);
            if process.worker.is_some() {
                assert_eq!(process.crates.len(), 1, "worker {} has one crate", process.name);
                continue;
            }
            for crate_name in process.crates {
                assert!(seen.insert(*crate_name), "{crate_name} is in two processes");
            }
        }
        assert!(serving().contains(&MASTER), "master {MASTER} is not a plugin process");
        assert!(racks().len() >= 40, "the plan has {} processes", racks().len());
    }

    /// Each plugin process has a row in the install catalogue, and each row names a process of the plan. Why: a
    /// process with no row could not be chosen, and would be left out of every chosen set (Ward-Beck-Audio-Tap#84).
    #[test]
    fn catalogue_matches_the_plan() {
        let rows = wbs_common::modules::table();
        for process in PLAN.iter().filter(|process| process.worker.is_none()) {
            assert!(rows.iter().any(|row| row.process == process.name), "linux/tap-modules.tsv has no row for {}", process.name);
        }
        for row in rows.iter().filter(|row| row.process != "-") {
            assert!(PLAN.iter().any(|process| process.name == row.process && process.worker.is_none()), "no process {}", row.process);
        }
    }

    /// The names fit: the file name is `ward-beck-<name>`, the command name is at most 15 bytes and unique. Why: a process list
    /// must tell each process apart (user, 2026-12-13: "all names").
    #[test]
    fn names_fit_and_are_unique() {
        assert_eq!(command_name("is04"), "ward-beck-is04");
        assert_eq!(command_name("turret-3"), "wb-turret-3");
        assert_eq!(executable_name("turret-3"), "ward-beck-turret-3");
        let mut seen = std::collections::BTreeSet::new();
        for process in PLAN {
            let short = command_name(process.name);
            assert!(short.len() <= 15, "{short}");
            assert!(seen.insert(short.clone()), "comm {short} twice");
        }
    }

    /// The process id slots: the order of the plan, from 1, so each process has its own 444nnn. Why: a restarted
    /// process takes the same process id again.
    #[test]
    fn process_id_slots() {
        assert_eq!(slot(PLAN[0].name), Some(1));
        assert_eq!(slot(PLAN[PLAN.len() - 1].name), Some(PLAN.len() as u32));
        assert!(PROCESS_ID_BASE + PLAN.len() as u32 <= 444_999);
        // Each generation in its own two hundred, every process id 444nnn, and a slot never runs into the next two
        // hundred.
        assert!(PLAN.len() < 200);
        assert_eq!(process_id_for(1, 0), 444_001);
        assert_eq!(process_id_for(3, 1), 444_203);
        assert_eq!(process_id_for(PLAN.len() as u32, 4), 444_800 + PLAN.len() as u32);
        assert_eq!(process_id_for(5, 5), process_id_for(5, 0));
        assert!(stops_first("engine"), "the engine holds the rings: it stops first");
    }

    /// The intercom endpoints start on their first want (racks.toml `lazy`); only worker processes are lazy, and a
    /// worker is found by its crate, kind and number. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn lazy_workers() {
        for name in ["turret-1", "turret-8", "panel-3", "line-8"] {
            assert!(LAZY.contains(&name), "{name} is lazy");
        }
        for rack in LAZY {
            assert!(worker_of(rack).is_some(), "{rack}: only a worker process can be lazy");
        }
        assert!(!LAZY.contains(&"coms") && !LAZY.contains(&MASTER) && !LAZY.contains(&"engine"));
        assert_eq!(worker_rack("wbs-coms", "stn", 3), Some("turret-3"));
        assert_eq!(worker_rack("wbs-c303", "stn", 3), Some("cc-turret-3"));
        assert_eq!(worker_rack("wbs-coms", "pnl", 8), Some("panel-8"));
        assert_eq!(worker_rack("wbs-coms", "stn", 9), None);
        assert_eq!(worker_rack("wbs-faders", "stn", 1), None);
        assert!(!racks().contains(&"lazy"), "`lazy` is not a process");
    }
}
