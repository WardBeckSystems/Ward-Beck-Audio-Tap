// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap's own routes, called in the process (wbs_plugin::route_get / route_post).
//!
//! Why a separate file: LOGIC reads and writes the Tap only through these two calls. They are the same routes that
//! the console's keys call. events.rs reads with `get`; blocks.rs writes with `post`.

use serde_json::Value;
use wbs_plugin::Reply;

/// Gives the JSON body of a route's reply when the status is 200. Why: `get` needs only a good JSON answer.
fn reply_json(r: Option<wbs_plugin::RouteResult>) -> Option<Value> {
    match r? {
        Ok(Reply::Json(200, b)) => serde_json::from_slice(&b).ok(),
        _ => None,
    }
}

/// Calls GET `path`?`query` in the process and gives its JSON, or None.
///
/// Why: the events read the tallies, the IS-12 devices and the API values with it, with no HTTP.
pub(crate) fn get(path: &str, query: &str) -> Option<Value> {
    reply_json(wbs_plugin::route_get(path, query))
}

/// Calls POST `path` with `body` in the process. A missing route or a status of 400 or more gives an error.
///
/// The change log (REWINDLE) tags what it changes "logic".
///
/// Why: an ARMED program writes with it (tallies, any /api path, IS-12 set). The error goes into the LOGIC log.
pub(crate) fn post(path: &str, body: &Value) -> Result<(), String> {
    match wbs_plugin::rewindle::as_client(wbs_plugin::rewindle::Who::named("logic"), || wbs_plugin::route_post(path, &body.to_string())) {
        None => Err(format!("no route {path}")),
        Some(Err(e)) => Err(e),
        Some(Ok(Reply::Json(c, b))) if c >= 400 => Err(format!("{c} {}", String::from_utf8_lossy(&b))),
        Some(Ok(Reply::Empty(c))) if c >= 400 => Err(format!("{c}")),
        Some(Ok(_)) => Ok(()),
    }
}
