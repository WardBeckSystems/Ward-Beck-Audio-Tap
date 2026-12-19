// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The process plan: which plugin crate runs in which process, and the worker processes. build.rs writes it from
//! host/racks.toml. Also the names of the processes (`ward-beck-<name>`) and their PID slots (444000 + n).
//!
//! Why a separate file: the plan is data, decided beside Cargo.toml. The other files only ask it.

/// One process of the plan. Why: the supervisor starts one child for each.
#[derive(Clone, Copy, Debug)]
pub struct Proc {
    /// The name: `ward-beck-<name>` in a process list ("router", "is04", "turret-3").
    pub name: &'static str,
    /// Its plugin crates. A worker process has the one crate of its worker.
    pub crates: &'static [&'static str],
    /// For a worker process: the worker kind of its crate and its number ("stn", 3). None: a plugin process.
    pub worker: Option<(&'static str, u32)>,
}

include!(concat!(env!("OUT_DIR"), "/racks_plan.rs"));

/// The first PID that the processes take: the supervisor's slot. Process n of the plan (from 1) takes PID_BASE + n.
/// Why: user, 2026-12-13: "can we start all the processes with 444" (CM444 COMPUTER).
pub const PID_BASE: u32 = 444_000;

/// Gives the process of `name`. Why: each part of the host finds a process by its name.
pub fn find(name: &str) -> Option<&'static Proc> {
    PLAN.iter().find(|p| p.name == name)
}

/// Gives the plugin process of the plugin crate `krate` (the first process when no line names it; build.rs already
/// put each plugged crate in a process). Why: `racks::plugs` decides the plug-in from it.
pub fn rack_of(krate: &str) -> &'static str {
    PLAN.iter().find(|p| p.worker.is_none() && p.crates.contains(&krate)).map(|p| p.name).unwrap_or(PLAN[0].name)
}

/// Gives the names of the processes, in the start order. Why: the supervisor starts one child for each.
pub fn racks() -> Vec<&'static str> {
    PLAN.iter().filter(|p| !p.crates.is_empty()).map(|p| p.name).collect()
}

/// Gives the names of the processes that serve routes (no worker processes). Why: the supervisor asks only these for
/// a route, the hop of a flow and the parameters; a worker has no plugin.
pub fn serving() -> Vec<&'static str> {
    PLAN.iter().filter(|p| !p.crates.is_empty() && p.worker.is_none()).map(|p| p.name).collect()
}

/// Gives the crates of `rack`. Why: GET /api/processes lists them.
pub fn crates_of(rack: &str) -> &'static [&'static str] {
    find(rack).map(|p| p.crates).unwrap_or(&[])
}

/// Gives the worker of `rack` (kind, number), if it is a worker process. Why: plug_all and the plugin ask it.
pub fn worker_of(rack: &str) -> Option<(&'static str, u32)> {
    find(rack).and_then(|p| p.worker)
}

/// Gives each worker of the plan that runs in its own process: "<crate>:<kind>:<n>". Why: the plugin's own process
/// then does not run these workers itself (wbs_plugin::process::worker_elsewhere).
pub fn split_workers() -> Vec<String> {
    PLAN.iter().filter_map(|p| p.worker.map(|(k, n)| format!("{}:{k}:{n}", p.crates.first().copied().unwrap_or("")))).collect()
}

/// Tells if `rack` holds the parameter registry, its change log and the plugin catalogue. Why: see racks.toml.
pub fn is_master(rack: &str) -> bool {
    rack == MASTER
}

/// Gives the PID slot of `rack`: its place in the plan, from 1 (the supervisor is 0). Why: PID_BASE + slot is its PID.
pub fn slot(rack: &str) -> Option<u32> {
    PLAN.iter().position(|p| p.name == rack).map(|i| i as u32 + 1)
}

/// Gives the PID that the process in `slot` aims at in the generation `gen` of the processes: 444000 + 200 × (gen mod
/// 5) + slot. Generation 0 is the first start; each rolling upgrade is the next (roll.rs).
/// Why: during a rolling upgrade the old process still holds its PID while its new one starts, so the new one takes
/// the same slot in the next two hundred: every PID stays 444nnn (user, 2026-12-13: "start all the processes with 444").
pub fn pid_for(slot: u32, gen: u32) -> u32 {
    PID_BASE + 200 * (gen % 5) + slot
}

/// Tells if this Tap aims its processes at the PIDs 444nnn: the Tap on the house port 8467 does, a Tap on another
/// WBS_PORT does not (the kernel picks its PIDs). WBS_PID_AIM=1 or 0 says it outright.
///
/// Why: the slots are one set for the whole machine. A second split Tap beside the live one (the Self-Test on :18467,
/// a racks test) aimed at the same 444nnn PIDs, so the two took each other's slots and a log or a person read a test
/// Tap's process as the live Tap's (Ward-Beck-Audio-Tap#65).
pub fn aims_pids() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("WBS_PID_AIM").map(|v| v.trim().to_string()).as_deref() {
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
    *ON.get_or_init(|| std::env::var("WBS_LAZY_RACKS").map_or(true, |v| v.trim() != "0")) && LAZY.contains(&rack)
}

/// Gives the worker process that runs the worker `kind` number `n` of the crate `krate`. Why: a plugin asks the
/// supervisor to start its worker by crate, kind and number (wbs_plugin::process::wake_worker); the supervisor knows
/// processes by name.
pub fn worker_rack(krate: &str, kind: &str, n: u32) -> Option<&'static str> {
    PLAN.iter().find(|p| p.worker == Some((kind, n)) && p.crates.first() == Some(&krate)).map(|p| p.name)
}

/// Gives the file name of the process `name`: `ward-beck-<name>`. Why: the hard link that a child runs from and its
/// argv[0] carry it; a system monitor shows it (user, 2026-12-13: "Ward-beck=thing-that-is-doing-things").
pub fn exe_name(name: &str) -> String {
    format!("ward-beck-{name}")
}

/// Gives the process name (comm, max. 15 bytes on Linux) of `name`: `ward-beck-<name>` when it fits, else
/// `wb-<name>` (cut to 15). Why: ps, top and the tests count the processes by it; the long form is the file name.
pub fn comm_name(name: &str) -> String {
    let long = exe_name(name);
    if long.len() <= 15 {
        return long;
    }
    let mut n = format!("wb-{name}");
    while n.len() > 15 {
        n.pop();
    }
    n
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
        for p in PLAN {
            assert!(names.insert(p.name), "{} is twice in the plan", p.name);
            if p.worker.is_some() {
                assert_eq!(p.crates.len(), 1, "worker {} has one crate", p.name);
                continue;
            }
            for c in p.crates {
                assert!(seen.insert(*c), "{c} is in two processes");
            }
        }
        assert!(serving().contains(&MASTER), "master {MASTER} is not a plugin process");
        assert!(racks().len() >= 40, "the plan has {} processes", racks().len());
    }

    /// The names fit: the file name is `ward-beck-<name>`, comm is at most 15 bytes and unique. Why: a process list
    /// must tell each process apart (user, 2026-12-13: "all names").
    #[test]
    fn names_fit_and_are_unique() {
        assert_eq!(comm_name("is04"), "ward-beck-is04");
        assert_eq!(comm_name("turret-3"), "wb-turret-3");
        assert_eq!(exe_name("turret-3"), "ward-beck-turret-3");
        let mut seen = std::collections::BTreeSet::new();
        for p in PLAN {
            let c = comm_name(p.name);
            assert!(c.len() <= 15, "{c}");
            assert!(seen.insert(c.clone()), "comm {c} twice");
        }
    }

    /// The PID slots: the order of the plan, from 1, so each process has its own 444nnn. Why: a restarted process
    /// takes the same PID again.
    #[test]
    fn pid_slots() {
        assert_eq!(slot(PLAN[0].name), Some(1));
        assert_eq!(slot(PLAN[PLAN.len() - 1].name), Some(PLAN.len() as u32));
        assert!(PID_BASE + PLAN.len() as u32 <= 444_999);
        // Each generation in its own two hundred, every PID 444nnn, and a slot never runs into the next two hundred.
        assert!(PLAN.len() < 200);
        assert_eq!(pid_for(1, 0), 444_001);
        assert_eq!(pid_for(3, 1), 444_203);
        assert_eq!(pid_for(PLAN.len() as u32, 4), 444_800 + PLAN.len() as u32);
        assert_eq!(pid_for(5, 5), pid_for(5, 0));
        assert!(stops_first("engine"), "the engine holds the rings: it stops first");
    }

    /// The intercom endpoints start on their first want (racks.toml `lazy`); only worker processes are lazy, and a
    /// worker is found by its crate, kind and number. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn lazy_workers() {
        for n in ["turret-1", "turret-8", "panel-3", "line-8"] {
            assert!(LAZY.contains(&n), "{n} is lazy");
        }
        for r in LAZY {
            assert!(worker_of(r).is_some(), "{r}: only a worker process can be lazy");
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
