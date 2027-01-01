// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One rack process: its set-up around the plug-in, its private port, and its /__rack/ routes for the supervisor
//! and the other racks.
//!
//! Why a separate file: the rack's own side of the split is one job (remote.rs is its view of the other racks).
//!
//! - Before the plug-in (`prepare`): the rack's name and hooks for wbs_plugin, the registry's own routes only in
//!   the master rack, the shared log tail, the life line (the end of stdin = the supervisor is gone: stop).
//! - After the plug-in (`after_plug`): a finder for the MXL (Media eXchange Layer) flows of other processes and stand-ins for the services
//!   of other racks (only where no plugin of this rack filled the slot); in the master rack, the sync of the other
//!   racks' plugins and parameters.
//! - `serve`: a private 127.0.0.1 port (only with the shared secret, http.rs), then `WBS-RACK-READY <port>` on
//!   stdout for the supervisor.

use std::io::Read;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{plan, proxy, remote, shared_memory, UNROUTED};
use crate::server::{self, Connection, Next, Request};
use wbs_plugin::{services, Reply, RouteResult};

/// Gives the process name (the command name) of the process `rack`: `ward-beck-<name>`, or `wb-<name>` when that does
/// not fit the 15 bytes Linux keeps (plan::command_name). Why: ps, top and the system monitors show which process it is;
/// tests/thread_names.rs counts by it.
pub fn process_name(rack: &str) -> String {
    plan::command_name(rack)
}

/// Names the calling thread (the main thread: the process) with `process_name` (prctl PR_SET_NAME). Threads started
/// after it without a name of their own inherit it. Why: the first argument value (supervisor.rs) names the command; an
/// execute call resets the command name to the file name, so the child sets it itself, first thing.
pub fn name_process(rack: &str) {
    #[cfg(target_os = "linux")]
    {
        if let Ok(name) = std::ffi::CString::new(process_name(rack)) {
            // SAFETY: PR_SET_NAME reads a NUL-terminated string of at most 16 bytes; `name` lives across the call.
            unsafe {
                libc::prctl(libc::PR_SET_NAME, name.as_ptr() as libc::c_ulong, 0, 0, 0);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = rack;
}

/// Sets up the rack `rack` before its plugins plug in. Why: see the file comment.
pub fn prepare(rack: &str) {
    wbs_plugin::process::set_rack(rack);
    // SIGHUP asks the supervisor for a rolling upgrade (roll.rs); a child that gets it too (a signal to the whole
    // service) goes on.
    #[cfg(unix)]
    // SAFETY: SIG_IGN for SIGHUP, before any thread of ours runs.
    unsafe {
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    wbs_plugin::process::set_split_workers(plan::split_workers());
    if let Some((kind, number)) = plan::worker_of(rack) {
        wbs_plugin::process::set_worker(kind, number);
    }
    if !plan::is_master(rack) {
        wbs_plugin::drop_builtins();
    }
    wbs_plugin::process::provide_remote(remote::route);
    wbs_plugin::process::provide_remote_hop(remote::hop);
    wbs_plugin::process::provide_wake(remote::wake);
    wbs_plugin::process::provide_sleep(remote::sleep);
    wbs_mxl::provide_remote_birth(remote::birth);
    super::tally::install(rack);
    super::params::install(rack);
    // /api/log and the diagnostics show the lines of all racks (they all write the one file).
    wbs_log::follow_file();
    // The life line: the supervisor holds our stdin; its end means that the supervisor is gone (each operating system).
    wbs_common::spawn_named("rack-lifeline", || {
        let mut sink = [0u8; 256];
        let mut stdin = std::io::stdin();
        while matches!(stdin.read(&mut sink), Ok(byte_count) if byte_count > 0) {}
        LIFE_LINE_ENDED.store(true, Ordering::Release);
        mute_stdout();
        wbs_log::information("processes", "the supervisor is gone: stop");
        stop();
    });
}

/// True when the life line of this rack has ended. Why: see `only_taken_over`.
static LIFE_LINE_ENDED: AtomicBool = AtomicBool::new(false);

/// Tells if a SIGTERM (the stop signal) of the process `sender` is no stop: the supervisor ran itself again in place, it
/// lives, and it still holds the life line of this rack.
///
/// Why: Linux sends the parent-death signal when the THREAD that is the parent ends. A rack that an earlier image of the
/// supervisor started belongs to the main thread of the present image, and that thread ends at the next execute call.
/// Thus the second roll or change of the install choice stopped every rack that the first one had kept. A stop that is
/// meant always ends the life line too (supervisor.rs `term`), within the second that this function waits.
#[cfg(unix)]
pub fn only_taken_over(sender: i32) -> bool {
    // SAFETY: getppid has no side effects.
    if super::rack().is_none() || unsafe { libc::getppid() } != sender {
        return false;
    }
    let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while std::time::Instant::now() < end {
        if LIFE_LINE_ENDED.load(Ordering::Acquire) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // SAFETY: as above. A supervisor that died in this second is no parent any more.
    unsafe { libc::getppid() == sender }
}

/// Tells if the supervisor that started this rack is gone (Unix: the parent changed; elsewhere: never known here,
/// the life line tells). Why: a print to the supervisor's pipe after its end fails.
pub fn orphaned() -> bool {
    #[cfg(unix)]
    {
        let parent: Option<i32> = std::env::var("WBS_RACK_PARENT").ok().and_then(|text| text.parse().ok());
        // SAFETY: getppid has no side effects.
        parent.is_some_and(|parent_id| unsafe { libc::getppid() } != parent_id)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Points stdout at the null device (Unix). Why: stdout is the supervisor's pipe; after the supervisor's end each
/// println! of the stop (the patchbay's teardown) would panic on the broken pipe and leave the rack running.
pub fn mute_stdout() {
    #[cfg(unix)]
    // SAFETY: open and dup2 on our own file descriptors; file descriptor 1 is replaced as a whole.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
        if null >= 0 {
            libc::dup2(null, 1);
            libc::close(null);
        }
    }
}

/// Stops this rack: the shutdown flag, the patchbay's teardown (only the engine rack has a real one; a panic in it
/// does not stop the exit), the wait for the exit holds, exit 0. Why: the life line and the signal handler (main.rs) end the rack the same way.
pub fn stop() -> ! {
    if orphaned() {
        mute_stdout();
    }
    wbs_common::shutdown_flag().store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = std::panic::catch_unwind(|| services::patchbay().abandon_ship());
    crate::http::quit(0)
}

/// The services that this process's own plugins provide (`after_plug`). Why: the catalogue tells the supervisor.
static OWN_SERVICES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();

/// Finishes the set-up after the plug-in. Why: see the file comment.
pub fn after_plug(rack: &str) {
    shared_memory::provide_home();
    // The services of this process's own plugins, before the stand-ins fill the empty slots: the catalogue gives only
    // these, so the supervisor sends a service's calls to the process that runs it, not to a stand-in (a stand-in
    // calls the supervisor again: a loop until the timeout).
    let _ = OWN_SERVICES.set(services::provided());
    proxy::install();
    // The stand-ins of the other processes' plugins (and in the master, their parameters). A worker has no plugin.
    if plan::worker_of(rack).is_none() {
        wbs_common::spawn_named("racks-sync", remote::master_sync);
    }
}

/// Binds the private port, tells the supervisor, starts the plugins and serves until the rack stops.
/// Why: main.rs calls it last in a rack process.
pub fn serve(rack: &str) {
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(bound) => bound,
        Err(bind_error) => {
            eprintln!("[{rack}] OSError: {bind_error}");
            std::process::exit(1);
        }
    };
    let port = listener.local_addr().map(|address| address.port()).unwrap_or(0);
    wbs_common::spawn_named("start-all", wbs_plugin::start_all);
    // The ready line is the only stdout line that the supervisor reads; print it in one write.
    println!("WBS-RACK-READY {port}");
    crate::http::serve(listener);
}

/// Gives the answer of this rack's own plugins (never a stand-in, never another rack) to GET `path`.
/// Why: a rack answers the supervisor with what it owns; the supervisor asks the next rack after UNROUTED.
pub fn local_get(path: &str, query: &str) -> Option<RouteResult> {
    remote::locals().into_iter().find_map(|plugin| plugin.get(path, query))
}

/// Gives the answer of this rack's own plugins to POST `path`, and marks its parameters as changed.
/// Why: see `local_get`; the registry must read a changed value at once (as wbs_plugin::route_post does).
pub fn local_post(path: &str, body: &str) -> Option<RouteResult> {
    let result = remote::locals().into_iter().find_map(|plugin| plugin.post(path, body));
    if result.is_some() {
        wbs_plugin::params::touched(path);
    }
    result
}

/// Gives the answer of this rack's own plugins to a binary POST. Why: the audio of a page (/api/ingest/…).
pub fn local_post_bytes(path: &str, body: &[u8]) -> Option<RouteResult> {
    remote::locals().into_iter().find_map(|plugin| plugin.post_bytes(path, body))
}

/// Gives the reply for a route that none of this rack's plugins owns: 404 with UNROUTED. Why: see `local_get`.
pub fn unrouted() -> Reply {
    Reply::Raw(404, vec![(UNROUTED.into(), "1".into())], Vec::new())
}

/// Writes a route result to the supervisor: the reply, or 500 with X-WBS-Error (one line) for a failed route.
/// Why: a stand-in or a hook of another rack gets back the same Ok / Err as the plugin gave.
fn write_result(connection: &mut Connection, request: &Request, result: Option<RouteResult>) -> Next {
    let (status, headers, body) = match result {
        None => crate::http::reply_parts(unrouted()),
        Some(Ok(reply)) => crate::http::reply_parts(reply),
        Some(Err(route_error)) => (500, vec![("X-WBS-Error".to_string(), route_error.replace(['\r', '\n'], " ").chars().take(400).collect())], Vec::new()),
    };
    if server::respond(connection, request.http11, request.keep_alive(), status, &headers, &body) {
        Next::Keep
    } else {
        Next::Close
    }
}

/// Writes a JSON (JavaScript Object Notation) answer. Why: most /__rack/ routes answer JSON.
fn json(connection: &mut Connection, request: &Request, value: &serde_json::Value) -> Next {
    write_result(connection, request, Some(Ok(wbs_plugin::json_reply(value))))
}

/// Sets the profile and TEST MODE of this process from the body of a POST /api/profile that another rack saved.
/// Why: in one process the profile was one state for all plugins; the supervisor sends each rack the change.
pub fn apply_profile(body: &[u8]) {
    let saved: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    if let Some(profile) = saved["profile"].as_str().and_then(wbs_common::profile::Profile::parse) {
        if profile != wbs_common::profile::current() {
            wbs_common::profile::set_unsaved(profile);
        }
    }
    if let Some(test_mode) = saved["test_mode"].as_bool() {
        if test_mode != wbs_common::profile::test_mode() {
            wbs_common::profile::set_test_mode_unsaved(test_mode);
        }
    }
}

/// Serves /__rack/… of this rack (http.rs checked the shared secret).
///
/// - GET  /__rack/catalogue          `{rack, pid, plugins: [{name, endpoints}], services}`
/// - GET  /__rack/devices?plugin=    the devices of one plugin
/// - GET  /__rack/sockets            the open sockets of this process (GET /api/ports)
/// - GET  /__rack/sends              what this process sent by each network adapter (GET /api/ports)
/// - POST /__rack/call               a route of one plugin (X-WBS-Plugin) or of any plugin of the rack, with
///   X-WBS-Method GET|POST|BYTES, X-WBS-Target, X-WBS-Client, X-WBS-Within (the command that the call is a part of)
/// - GET  /__rack/params?from=       `{count, params}`: the declared parameters from index `from`
/// - GET  /__rack/hop?flow=          the hop of a flow of this rack, or null
/// - GET  /__rack/birth?flow=        {born}: this process writes the flow and gave it its ring now
/// - POST /__rack/svc                a call of a service of this rack (`{svc, m, a}` → `{r}`)
/// - GET  /__rack/pulse?want=&checkin=  the demand pulse → {held}
/// - POST /__rack/touched            {path, client}: a POST in another rack (the master's change log)
/// - POST /__rack/profile            the new profile / TEST MODE
///
/// Why: the supervisor and the other racks reach this rack's plugins, services and state through these.
pub fn internal(connection: &mut Connection, request: Request, path: &str, query: &str) -> Next {
    let query_value = |key: &str| wbs_plugin::reply::query_value(query, key).unwrap_or_default();
    let header = |name: &str| request.header(name).unwrap_or("").to_string();
    match path {
        "/__rack/sockets" => json(connection, &request, &crate::ports_api::own_json(super::rack().unwrap_or("one"))),
        "/__rack/sends" => json(connection, &request, &wbs_net::sends_json()),
        "/__rack/catalogue" => {
            let plugins: Vec<serde_json::Value> = remote::locals()
                .iter()
                .map(|plugin| serde_json::json!({"name": plugin.name(), "endpoints": plugin.endpoints().iter().map(|endpoint| serde_json::json!({"path": endpoint.path, "get": endpoint.get, "post": endpoint.post})).collect::<Vec<_>>()}))
                .collect();
            json(connection, &request, &serde_json::json!({"rack": super::rack(), "pid": std::process::id(), "plugins": plugins, "services": OWN_SERVICES.get().cloned().unwrap_or_default(), "version": env!("CARGO_PKG_VERSION"), "binary": super::binary_id()}))
        }
        "/__rack/devices" => {
            let name = query_value("plugin");
            let devices: Vec<serde_json::Value> = remote::locals().into_iter().find(|plugin| plugin.name() == name).map(|plugin| plugin.devices().iter().map(wbs_plugin::Device::json).collect()).unwrap_or_default();
            json(connection, &request, &serde_json::Value::Array(devices))
        }
        "/__rack/call" => {
            let (plugin, method, target, client) = (header("X-WBS-Plugin"), header("X-WBS-Method"), header("X-WBS-Target"), header("X-WBS-Client"));
            let (target_path, target_query) = target.split_once('?').unwrap_or((target.as_str(), ""));
            let who = wbs_plugin::rewindle::Who::named(if client.is_empty() { "tap".to_string() } else { client });
            let body = request.body.clone();
            let run = || {
                let text = || String::from_utf8_lossy(&body).into_owned();
                if plugin.is_empty() {
                    match method.as_str() {
                        "GET" => local_get(target_path, target_query),
                        "POST" => local_post(target_path, &text()),
                        "BYTES" => local_post_bytes(target_path, &body),
                        _ => None,
                    }
                } else {
                    let one = remote::locals().into_iter().find(|local| local.name() == plugin);
                    let result = one.and_then(|local| match method.as_str() {
                        "GET" => local.get(target_path, target_query),
                        "POST" => local.post(target_path, &text()),
                        "BYTES" => local.post_bytes(target_path, &body),
                        _ => None,
                    });
                    if result.is_some() && method == "POST" {
                        wbs_plugin::params::touched(target_path);
                    }
                    result
                }
            };
            // The process that made the call wrote the command into the journal.
            let result = wbs_plugin::rewindle::as_client(who, || wbs_plugin::command::within(&header(remote::WITHIN), run));
            write_result(connection, &request, result)
        }
        "/__rack/params" => {
            let (count, list) = wbs_plugin::params::declared_from(query_value("from").parse().unwrap_or(0));
            json(connection, &request, &serde_json::json!({"count": count, "params": list}))
        }
        "/__rack/hop" => json(connection, &request, &wbs_plugin::path::local_hop(&query_value("flow")).map(|hop| hop.json()).unwrap_or(serde_json::Value::Null)),
        "/__rack/birth" => json(connection, &request, &serde_json::json!({"born": wbs_mxl::birth_local(&query_value("flow"))})),
        "/__rack/svc" => json(connection, &request, &proxy::dispatch(&request.body)),
        "/__rack/pulse" => {
            if query_value("want") == "1" {
                wbs_common::demand::want();
            }
            if query_value("checkin") == "1" {
                services::patchbay().client_checkin();
            }
            json(connection, &request, &serde_json::json!({"held": wbs_common::demand::held_by()}))
        }
        "/__rack/touched" => {
            let touched: serde_json::Value = serde_json::from_slice(&request.body).unwrap_or_default();
            if let Some(touched_path) = touched["path"].as_str() {
                let who = wbs_plugin::rewindle::Who::named(touched["client"].as_str().unwrap_or("tap"));
                wbs_plugin::rewindle::as_client(who, || wbs_plugin::params::touched(touched_path));
            }
            write_result(connection, &request, Some(Ok(Reply::Empty(204))))
        }
        "/__rack/profile" => {
            apply_profile(&request.body);
            write_result(connection, &request, Some(Ok(Reply::Empty(204))))
        }
        _ => write_result(connection, &request, None),
    }
}
