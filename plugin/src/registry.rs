// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The registry: the list of plugged-in plugins, and the calls that send each request or start-up step to them.
//!
//! Why a separate file: the contract (lib.rs) says what a plugin is. This file holds the plugins and routes to them.
//! The host (main.rs, http.rs, sockets.rs) and each `plug()` use it, through the re-exports in lib.rs.

use crate::{params, process, undo, Device, Egress, Plugin, RouteResult};
use std::sync::{OnceLock, RwLock};

/// Gives the list of plugged-in plugins. The parameter registry (/api/params) and its change log are first.
/// Why: all route and start functions walk this list.
fn registry() -> &'static RwLock<Vec<&'static dyn Plugin>> {
    static REGISTRY: OnceLock<RwLock<Vec<&'static dyn Plugin>>> = OnceLock::new();
    // The routes of the parameter registry (/api/params) and of its change log (/api/params/history, /undo) are first.
    REGISTRY.get_or_init(|| RwLock::new(vec![&params::ParameterService as &'static dyn Plugin, &undo::Undo as &'static dyn Plugin]))
}

/// Takes the registry's own routes (the parameter registry and its change log) out of this process.
///
/// Why: in a Tap of one process per rack, one rack holds the registry, its reader thread and its change log
/// (docs/PROCESSES.md). The other racks call it there, so their copies must not answer or read.
pub fn drop_builtins() {
    registry().write().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|plugin| !matches!(plugin.name(), "params" | "rewindle"));
}

/// Plugs in an application. Why: the `plug()` of each plugin calls it. The host calls each `plug()` (build.rs).
pub fn register(plugin: &'static dyn Plugin) {
    registry().write().unwrap_or_else(|poisoned| poisoned.into_inner()).push(plugin);
}

/// Gives each plugged-in application, in the order of registration. Why: the host lists and starts them.
pub fn plugins() -> Vec<&'static dyn Plugin> {
    registry().read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// Starts the background work of each plugin, in order. Why: main.rs calls it after the port answers.
pub fn start_all() {
    for plugin in plugins() {
        plugin.start();
        wbs_log::info("plugin", &format!("{} ready", plugin.name()));
    }
}

/// Gives the answer of the first plugin that owns GET `path`, else of the process that owns it (process.rs).
/// Why: the host has no API (Application Programming Interface) routes of its own, and in a Tap of one process per rack the owner can be in another rack.
pub fn route_get(path: &str, query: &str) -> Option<RouteResult> {
    plugins().into_iter().find_map(|plugin| plugin.get(path, query)).or_else(|| process::remote(&process::Call::Get { path, query }))
}

/// Gives the answer of the first plugin that owns POST `path`. Then it marks the parameters of `path` as changed.
/// Why: the host has no API routes of its own, and the parameter registry must read a changed value at once.
pub fn route_post(path: &str, body: &str) -> Option<RouteResult> {
    let result = plugins().into_iter().find_map(|plugin| plugin.post(path, body)).or_else(|| process::remote(&process::Call::Post { path, body }));
    // The registry reads again, at once, the parameters that this path sets.
    if result.is_some() {
        params::touched(path);
    }
    result
}

/// Prints the start-up text of each plugin, before the port opens. Why: the banner of the diagnostics.
pub fn boot_all() {
    for plugin in plugins() {
        plugin.boot();
    }
}

/// Runs the self-test of each plugin, in order, for `--check`. Gives the lines to print, or the first failure
/// (plugin name, cause). Why: the self-test of main.rs checks each plugin without names in the host.
pub fn check_all() -> Result<Vec<String>, (String, String)> {
    let mut lines = Vec::new();
    for plugin in plugins() {
        match plugin.check() {
            Ok(line) if line.is_empty() => {}
            Ok(line) => lines.push(line),
            Err(failure) => return Err((plugin.name().to_string(), failure)),
        }
    }
    Ok(lines)
}

/// Tells if POST `path` is a report that a plugin keeps out of the log. Why: the lamp tallies must not fill the log.
pub fn quiet_post(path: &str, body: &str) -> bool {
    plugins().into_iter().any(|plugin| plugin.quiet_post(path, body))
}

/// Gives each plugin, its endpoints and its devices: GET /api/plugins. With `only`: that plugin alone.
/// Why: the XTM (Ward-Beck XTM console) and the protocol plugins list them. The circuit board of a module (XTM #165) asks for its own plugin:
/// then no other plugin makes its devices.
pub fn catalogue(only: Option<&str>) -> serde_json::Value {
    serde_json::Value::Array(
        plugins()
            .into_iter()
            .filter(|plugin| only.is_none_or(|name| name == plugin.name()))
            .map(|plugin| {
                serde_json::json!({
                    "name": plugin.name(),
                    "endpoints": plugin.endpoints().iter().map(|endpoint| serde_json::json!({"path": endpoint.path, "get": endpoint.get, "post": endpoint.post})).collect::<Vec<_>>(),
                    "devices": plugin.devices().iter().map(Device::json).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// Gives the egress source of the first plugin that owns `path` (/api/egress/…, a WebSocket on which the host sends).
/// Why: sockets.rs in the host serves the egress WebSocket from it.
pub fn route_egress(path: &str, query: &str) -> Option<Result<Box<dyn Egress>, String>> {
    plugins().into_iter().find_map(|plugin| plugin.egress(path, query))
}

/// Gives the answer of the first plugin that owns the binary POST `path` (/api/ingest/…), else of the process that
/// owns it. Why: the audio of a page goes to the plugin that owns it.
pub fn route_post_bytes(path: &str, body: &[u8]) -> Option<RouteResult> {
    plugins().into_iter().find_map(|plugin| plugin.post_bytes(path, body)).or_else(|| process::remote(&process::Call::PostBytes { path, body }))
}
