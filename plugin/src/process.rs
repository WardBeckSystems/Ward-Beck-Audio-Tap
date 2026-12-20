// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The process of the plugins: the whole Tap in one process, or one rack of a Tap that runs one process per rack
//! (Ward-Beck-Audio-Tap docs/PROCESSES.md).
//!
//! Why: a plugin of one rack sometimes asks a plugin of another rack (LOGIC sets a fader, the IS-12 node reads each
//! module, the AES67 SDP (Session Description Protocol) walks the signal path back through the racks). In one process the registry answers at once.
//! In a rack process the owner is in another process. The host gives the hooks here, and the registry (registry.rs)
//! and the signal path (path.rs) ask them when no plugin of this process answers. A plugin does not change: it calls
//! `route_get`, `route_post` and `path::hop` as before.
//!
//! Why a separate file: the hooks of the process are one job. The contract (lib.rs) stays the same for a plugin.

use crate::path::Hop;
use crate::RouteResult;
use std::sync::OnceLock;

/// One call that a plugin makes to a route that no plugin of this process owns. Why: the host forwards it as it is.
pub enum Call<'a> {
    /// GET `path` with its raw `query`
    Get { path: &'a str, query: &'a str },
    /// POST `path` with a text body
    Post { path: &'a str, body: &'a str },
    /// POST `path` with a binary body (/api/ingest/…)
    PostBytes { path: &'a str, body: &'a [u8] },
}

/// The hook that sends a call to the process that owns its route. `client` is the change log's client of the call
/// (rewindle::client), so that the owner logs the change as made by the same client. None: no process owns it.
pub type RemoteRoute = fn(call: &Call, client: &str) -> Option<RouteResult>;
/// The hook that gives the hop of a flow that a plugin of another process makes. Why: path::hop asks it last.
pub type RemoteHop = fn(flow: &str) -> Option<Hop>;

/// The rack of this process (None: the whole Tap in one process). Why: set one time by the host, before the plug-in.
static RACK: OnceLock<String> = OnceLock::new();
/// The route hook of the host. Empty in one process. Why: the registry asks it when no plugin answers.
static REMOTE: OnceLock<RemoteRoute> = OnceLock::new();
/// The signal-path hook of the host. Empty in one process. Why: path::hop asks it when no lookup answers.
static REMOTE_HOP: OnceLock<RemoteHop> = OnceLock::new();

/// Tells the plugins that this process is the rack `name`. A second call does nothing.
/// Why: the host calls it before the plug-in, so a plugin can name its process in its log and status.
pub fn set_rack(name: &str) {
    let _ = RACK.set(name.to_string());
}

/// Gives the rack of this process, or None when the whole Tap is one process. Why: status pages and logs show it.
pub fn rack() -> Option<&'static str> {
    RACK.get().map(String::as_str)
}

/// Gives the route hook (one time, by the host of a rack process). Why: see `RemoteRoute`.
pub fn provide_remote(hook: RemoteRoute) {
    let _ = REMOTE.set(hook);
}

/// Gives the signal-path hook (one time, by the host of a rack process). Why: see `RemoteHop`.
pub fn provide_remote_hop(hook: RemoteHop) {
    let _ = REMOTE_HOP.set(hook);
}

/// Sends `call` through the route hook. None without a hook (one process) or when no process owns the route.
/// Why: registry.rs calls it after its own plugins.
pub(crate) fn remote(call: &Call) -> Option<RouteResult> {
    let hook = REMOTE.get()?;
    hook(call, &crate::rewindle::client().name)
}

/// Asks the signal-path hook for the hop of `flow`. None without a hook. Why: path::hop calls it after its lookups.
pub(crate) fn remote_hop(flow: &str) -> Option<Hop> {
    REMOTE_HOP.get().and_then(|hook| hook(flow))
}

/// The worker of this process: (kind, number), when the process runs one worker of a plugin. Why: set one time by the
/// host before the plug-in; the plugin's `plug()` then starts only that worker.
static WORKER: OnceLock<(String, u32)> = OnceLock::new();
/// The workers that run in their own processes: "<crate>:<kind>:<number>". Empty in one process. Why: the plugin's own
/// process then does not run them itself.
static SPLIT: OnceLock<Vec<String>> = OnceLock::new();

/// Tells the plugins that this process runs the worker `kind` number `number` of its one plugin crate. A second call does
/// nothing. Why: the host of a worker process calls it before the plug-in (Ward-Beck-Audio-Tap docs/PROCESSES.md).
pub fn set_worker(kind: &str, number: u32) {
    let _ = WORKER.set((kind.to_string(), number));
}

/// Gives the worker of this process (kind, number), or None in a plugin process or in one process.
///
/// Why: a plugin with workers (COMS: one process for each turret, panel and line) checks it first in `plug()`. In a
/// worker process it starts only that worker: no routes, no parameters, no engine (the plugin's own process has them).
pub fn worker() -> Option<(&'static str, u32)> {
    WORKER.get().map(|(kind, number)| (kind.as_str(), *number))
}

/// Gives the list of the workers that run in their own processes ("<crate>:<kind>:<number>"). A second call does nothing.
/// Why: the host calls it in each process of a split Tap, from its plan.
pub fn set_split_workers(list: Vec<String>) {
    let _ = SPLIT.set(list);
}

/// Tells if the worker `kind` number `number` of the crate `crate_name` runs in its own process. False in one process.
///
/// Why: the plugin's own process starts each of its workers as a thread, except the ones that a worker process runs,
/// so that each worker runs one time.
pub fn worker_elsewhere(crate_name: &str, kind: &str, number: u32) -> bool {
    let key = format!("{crate_name}:{kind}:{number}");
    SPLIT.get().is_some_and(|list| list.contains(&key))
}

/// The hook that asks the supervisor to start the worker process of the worker `kind` number `number` of the crate
/// `crate_name`. Gives true when that process runs now (or starts). Why: the host of a split Tap gives it.
pub type WakeWorker = fn(crate_name: &str, kind: &str, number: u32) -> bool;
/// The wake hook of the host (empty in one process). Why: `wake_worker` calls it.
static WAKE: OnceLock<WakeWorker> = OnceLock::new();

/// Gives the wake hook (one time, by the host of a rack process). Why: see `WakeWorker`.
pub fn provide_wake(hook: WakeWorker) {
    let _ = WAKE.set(hook);
}

/// Asks for the worker `kind` number `number` of the crate `crate_name` to run: in a split Tap a worker process can start on
/// its first want (host/racks.toml `lazy`), and this is that want. Gives true when it runs (or starts) now; false
/// without the hook (one process: the plugin runs its workers itself) or when the supervisor cannot start it. Blocks
/// for one call to the supervisor: call it from a thread of the plugin, never from an audio loop.
///
/// Why: Ward-Beck-Audio-Tap#38: a worker with nothing routed to it (an intercom endpoint) costs a process and a
/// loop. Its plugin knows when it gets something to do, and wakes it then.
pub fn wake_worker(crate_name: &str, kind: &str, number: u32) -> bool {
    WAKE.get().is_some_and(|hook| hook(crate_name, kind, number))
}

/// The sleep hook of the host (empty in one process). Why: `sleep_worker` calls it.
static SLEEP: OnceLock<WakeWorker> = OnceLock::new();

/// Gives the sleep hook (one time, by the host of a rack process). Why: see `sleep_worker`.
pub fn provide_sleep(hook: WakeWorker) {
    let _ = SLEEP.set(hook);
}

/// Tells the supervisor that nothing wants the worker `kind` number `number` of the crate `crate_name` any more: its lazy process
/// stops until the next `wake_worker`. Gives true when the supervisor took it; false without the hook, or while a
/// rolling upgrade runs (ask again). Blocks for one call to the supervisor, as `wake_worker`.
///
/// Why: Ward-Beck-Audio-Tap#38: an intercom endpoint that was unrouted kept its process for good.
pub fn sleep_worker(crate_name: &str, kind: &str, number: u32) -> bool {
    SLEEP.get().is_some_and(|hook| hook(crate_name, kind, number))
}

