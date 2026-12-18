// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One process per rack (docs/PROCESSES.md): the mode of this process, the rack plan and the shared names.
//!
//! Why: user, 2026-12-13: "i want to make sure the ward beck audio tap is multiple process IDs now", one process per
//! rack, so that a crash or an overload stays in its rack. The binary is the same in each process:
//!
//! - `WBS_PROCESSES=one`: the whole Tap in this process, as before (the tests, --check, --abandon, the fallback).
//! - `WBS_PROCESSES=racks`: this process is the **supervisor**. It owns the port, starts one child
//!   of the same binary for each rack (`--rack <name>`), restarts a child that stops, and forwards each request to
//!   the rack that owns it (supervisor.rs, forward.rs).
//! - `--rack <name>`: this process is one **rack**. It plugs only the plugins of its rack and listens on a private
//!   127.0.0.1 port that only the supervisor uses (child.rs).
//!
//! Files: plan.rs (the plan from host/racks.toml), client.rs (HTTP between the processes), supervisor.rs (the
//! children), table.rs (who owns which route), forward.rs (the supervisor's routes), child.rs (the rack's routes),
//! remote.rs (the hooks and stand-in plugins of a rack), proxy.rs (the services of another rack), shm.rs (MXL flows
//! of other processes), procstat.rs (CPU and memory of each process).

pub mod child;
pub mod client;
pub mod forward;
pub mod plan;
pub mod procstat;
pub mod proxy;
pub mod remote;
pub mod shm;
pub mod supervisor;
pub mod params;
pub mod roll;
pub mod table;
pub mod tally;

use std::sync::OnceLock;

/// The mode of this process. Why: main.rs, http.rs and plug_all decide from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The whole Tap in this process.
    One,
    /// The supervisor of the rack processes: the port, the children, the forwarding.
    Supervisor,
    /// One rack (its name).
    Rack(String),
}

/// The mode, set one time by `init`. Why: a test or a tool that does not call init gets One.
static MODE: OnceLock<Mode> = OnceLock::new();

/// The header that carries the shared secret of the processes. Why: only the supervisor and the racks talk on the
/// private ports and on /__rack/ of the port.
pub const TOKEN: &str = "X-WBS-Rack-Token";
/// The header with the address of the page that the supervisor forwards for. Why: the rack logs and checks the page,
/// not 127.0.0.1.
pub const REMOTE: &str = "X-WBS-Remote";
/// The header that a rack puts on an answer when none of its plugins owns the route. Why: the supervisor then asks
/// the next rack, as the registry asks the next plugin in one process.
pub const UNROUTED: &str = "X-WBS-Unrouted";

/// Decides the mode from the arguments and WBS_PROCESSES, and keeps it. A second call gives the first answer.
///
/// - `--rack <name>`: a rack (the supervisor starts it so).
/// - `--check` / `--test` / `--self-test` / `--abandon` / `--teardown` / `--stop`: one process (they need all
///   plugins at once and exit).
/// - `WBS_PROCESSES=one|racks`, else racks on Linux and one on Windows and macOS.
///
/// Why racks on Linux: user, 2026-12-13, chose "One process now" until rings on demand across racks were built, and
/// racks to become the Linux default once it drops no more audio than one. In 3 matched runs of the audio matrix it
/// met that rule (Ward-Beck-Audio-Tap#35, docs/PROCESSES.md §1: median dropouts a minute 2 against 4, router 0 and 0).
/// Windows and macOS stay one: racks is not tested there yet.
///
/// Why: main.rs calls it first, because plug_all asks `plugs` for each plugin.
pub fn init(args: &[String]) -> Mode {
    MODE.get_or_init(|| {
        if let Some(i) = args.iter().position(|a| a == "--rack") {
            if let Some(name) = args.get(i + 1) {
                return Mode::Rack(name.clone());
            }
        }
        let once = ["--check", "--test", "--self-test", "--abandon", "--teardown", "--stop"];
        if args.iter().any(|a| once.contains(&a.as_str())) {
            return Mode::One;
        }
        match std::env::var("WBS_PROCESSES").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
            "one" | "1" | "single" => Mode::One,
            "racks" | "rack" => Mode::Supervisor,
            _ if cfg!(target_os = "linux") => Mode::Supervisor,
            _ => Mode::One,
        }
    })
    .clone()
}

/// Gives the mode (One before `init`). Why: each part of the host asks it.
pub fn mode() -> &'static Mode {
    static ONE: Mode = Mode::One;
    MODE.get().unwrap_or(&ONE)
}

/// Tells if this process is the supervisor. Why: http.rs forwards then.
pub fn is_supervisor() -> bool {
    *mode() == Mode::Supervisor
}

/// Gives the rack of this process, if it is a rack. Why: http.rs and child.rs answer as the rack then.
pub fn rack() -> Option<&'static str> {
    match mode() {
        Mode::Rack(n) => Some(n.as_str()),
        _ => None,
    }
}

/// Tells if the plugin crate `krate` plugs in in this process: all in one process, none in the supervisor, the
/// crates of its process in a plugin process, the crate of its worker in a worker process (the plugin then starts
/// only that worker, wbs_plugin::process::worker). Why: plug_all (made by build.rs) asks it for each plugin.
pub fn plugs(krate: &str) -> bool {
    match mode() {
        Mode::One => true,
        Mode::Supervisor => false,
        Mode::Rack(r) => match plan::worker_of(r) {
            Some(_) => plan::crates_of(r).contains(&krate),
            None => plan::rack_of(krate) == r,
        },
    }
}

/// Gives the shared secret of the processes: made by the supervisor, given to each rack in WBS_RACK_TOKEN.
///
/// Why: a page or another program on this machine must not reach a rack past the guard of the supervisor. The secret
/// is 128 random bits from the OS-seeded hasher of std (no extra crate, the same on each OS).
pub fn token() -> &'static str {
    static T: OnceLock<String> = OnceLock::new();
    T.get_or_init(|| {
        if let Ok(t) = std::env::var("WBS_RACK_TOKEN") {
            if !t.is_empty() {
                return t;
            }
        }
        use std::hash::{BuildHasher, Hasher};
        let part = |salt: u64| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(salt ^ std::process::id() as u64);
            h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
            h.finish()
        };
        format!("{:016x}{:016x}", part(1), part(2))
    })
}

/// Tells if the request carries the shared secret. Why: the racks and /__rack/ of the supervisor accept only these.
pub fn trusted(rq: &crate::server::Req) -> bool {
    rq.header(TOKEN).is_some_and(|t| t == token())
}

/// Gives `s` percent-encoded for a query value (all but A-Z a-z 0-9 - _ . ~). Why: a flow id goes in /__rack/hop?flow=.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Gives the file of this process's binary as a number (its inode on Unix, else 0). Why: a rolling upgrade (roll.rs)
/// tells the old binary from the new one by it, and /api/processes shows it for each process.
pub fn binary_id() -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self/exe").or_else(|_| std::env::current_exe().and_then(std::fs::metadata)).map(|m| m.ino()).unwrap_or(0)
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Gives `(bytes, mtime)` of the binary file with inode `ino`: this process's file, else the installed one (a bucket
/// started from it). None when neither is that inode (an old binary, removed by an install).
///
/// Why: GET /api/processes shows which build each bucket runs; the inode alone told a person nothing (Tap #61).
pub fn binary_file(ino: u64) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mine = std::fs::metadata("/proc/self/exe").ok();
        let installed = supervisor::binary().and_then(|b| std::fs::metadata(b).ok());
        mine.into_iter().chain(installed).find(|m| m.ino() == ino && ino != 0).map(|m| (m.len(), m.mtime().max(0) as u64))
    }
    #[cfg(not(unix))]
    {
        let _ = ino;
        None
    }
}
