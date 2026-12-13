// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The process of the plugins: the whole Tap in one process, or one rack of a Tap that runs one process per rack
//! (Ward-Beck-Audio-Tap docs/PROCESSES.md).
//!
//! Why: a plugin of one rack sometimes asks a plugin of another rack (LOGIC sets a fader, the IS-12 node reads each
//! module, the AES67 SDP walks the signal path back through the racks). In one process the registry answers at once.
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
pub fn provide_remote(f: RemoteRoute) {
    let _ = REMOTE.set(f);
}

/// Gives the signal-path hook (one time, by the host of a rack process). Why: see `RemoteHop`.
pub fn provide_remote_hop(f: RemoteHop) {
    let _ = REMOTE_HOP.set(f);
}

/// Sends `call` through the route hook. None without a hook (one process) or when no process owns the route.
/// Why: registry.rs calls it after its own plugins.
pub(crate) fn remote(call: &Call) -> Option<RouteResult> {
    let f = REMOTE.get()?;
    f(call, &crate::rewindle::client().name)
}

/// Asks the signal-path hook for the hop of `flow`. None without a hook. Why: path::hop calls it after its lookups.
pub(crate) fn remote_hop(flow: &str) -> Option<Hop> {
    REMOTE_HOP.get().and_then(|f| f(flow))
}
