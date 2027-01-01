// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap's own routes, called in the process (wbs_plugin::route_get / route_post).
//!
//! Why a separate file: LOGIC reads and writes the Tap only through these two calls. They are the same routes that
//! the console's keys call. events.rs reads with `get`; blocks.rs writes with `post`.

use serde_json::Value;
use wbs_plugin::Reply;

/// Gives the JSON (JavaScript Object Notation) body of a route's reply when the status is 200. Why: `get` needs only a good JSON answer.
fn reply_json(route_result: Option<wbs_plugin::RouteResult>) -> Option<Value> {
    match route_result? {
        Ok(Reply::Json(200, body)) => serde_json::from_slice(&body).ok(),
        _ => None,
    }
}

/// Calls GET `path`?`query` in the process and gives its JSON, or None.
///
/// Why: the events read the tallies, the IS-12 devices and the API (Application Programming Interface) values with it, with no HTTP (HyperText Transfer Protocol).
pub(crate) fn get(path: &str, query: &str) -> Option<Value> {
    reply_json(wbs_plugin::route_get(path, query))
}

/// The routes that change the install or bring in code. A hosted page can write a LOGIC program, so a program that
/// called them would pass by the confirmation on the Tap (host/src/confirm.rs).
const NOT_FOR_A_PROGRAM: [&str; 4] = ["/api/profile", "/api/site/update", "/api/companions", "/api/settings"];

/// Calls POST `path` with `body` in the process. A missing route or a status of 400 or more gives an error.
///
/// The change log (REWINDLE) tags what it changes "logic".
///
/// Why: an ARMED program writes with it (tallies, any /api path, IS-12 set). The error goes into the LOGIC log.
pub(crate) fn post(path: &str, body: &Value) -> Result<(), String> {
    check_path(path)?;
    post_named("logic".into(), path, body)
}

/// Calls POST `path` with `body` as the program `program`: the client is `logic:<program identifier>`.
///
/// Why: a monitor module takes a solo request only from a program, and must know which one (XTM (Ward-Beck XTM
/// console) issue 452). The change log then also names the program.
pub(crate) fn post_as(program: &str, path: &str, body: &Value) -> Result<(), String> {
    check_path(path)?;
    post_named(format!("logic:{}", wbs_rackio::listen::one_line(program)), path, body)
}

/// Tells if a program may call `path`.
fn check_path(path: &str) -> Result<(), String> {
    // Only a plain route path. Why: a split Tap drops a query and the spaces around a header value on the way to the
    // other process, so "/api/companions?x" would pass the list below and still reach /api/companions.
    if path.contains(|character: char| matches!(character, '?' | '#') || character.is_whitespace() || character.is_control()) {
        return Err(format!("{path:?}: not a route path (no query, spaces or control characters)"));
    }
    if NOT_FOR_A_PROGRAM.contains(&path) {
        return Err(format!("{path}: a LOGIC program may not call this route"));
    }
    Ok(())
}

/// Does a POST with the client name `client`. A missing route or a status of 400 or more gives an error.
fn post_named(client: String, path: &str, body: &Value) -> Result<(), String> {
    match wbs_plugin::rewindle::as_client(wbs_plugin::rewindle::Who::named(client), || wbs_plugin::route_post(path, &body.to_string())) {
        None => Err(format!("no route {path}")),
        Some(Err(error)) => Err(error),
        Some(Ok(Reply::Json(code, body))) if code >= 400 => Err(format!("{code} {}", String::from_utf8_lossy(&body))),
        Some(Ok(Reply::Empty(code))) if code >= 400 => Err(format!("{code}")),
        Some(Ok(_)) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_does_not_change_the_install() {
        // Named here, not read from the list: a route that leaves the list must fail this test.
        for path in ["/api/profile", "/api/site/update", "/api/companions", "/api/settings"] {
            assert!(post(path, &Value::Null).is_err_and(|why| why.contains("may not")), "{path}");
            for disguised in [format!("{path}?x"), format!("{path}#x"), format!("{path} "), format!(" {path}"), format!("{path}\r\nx: y")] {
                assert!(post(&disguised, &Value::Null).is_err_and(|why| why.contains("not a route path")), "{disguised:?}");
            }
        }
    }
}
