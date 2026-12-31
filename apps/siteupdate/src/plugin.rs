// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the site self-update to the Tap host: /api/site/update.
//!
//! - GET /api/site/update: {available, current, latest, tag, notes_url, channel, state, error, checked, skip,
//!   rollback}. The XTM (Ward-Beck XTM console) (src/app/site-update.ts) shows its prompt when `available`.
//! - POST /api/site/update {do: "now" | "later" | "never" | "ask" | "rollback" | "check"} or {channel: "latest" |
//!   "nightly"}, from this machine only (host http.rs refuses any other address). Nothing updates without "now".
//!
//! Why a separate file: the host contract (wbs_plugin) is one job. The host calls `plug` when it starts.

use serde_json::{Map, Value};
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

use crate::choice::{self, Channel, Choice};
use crate::status;

/// The site self-update as a host plugin. Why: the host registers one value for each plugin.
struct SiteUpdate;

impl Plugin for SiteUpdate {
    /// Gives the routes that the build step found, without its POST.
    ///
    /// Why not `wbs_plugin::endpoints!()` alone: the control protocols (Ember+, IS-12, ST 2138) offer each POST of the
    /// catalogue as a command. A page or a controller that sends it there would pass by the confirmation on the Tap
    /// (host/src/confirm.rs).
    fn endpoints(&self) -> Vec<wbs_plugin::Endpoint> {
        const ROWS: &[(&str, &str, bool, bool)] = include!(concat!(env!("OUT_DIR"), "/wbs_endpoints.rs"));
        let rows: Vec<(&str, bool, bool)> = ROWS.iter().map(|(_, path, get, post)| (*path, *get, *post && !["/api/site/update"].contains(path))).collect();
        wbs_plugin::Endpoint::of(&rows)
    }
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "siteupdate"
    }
    /// Answers GET /api/site/update. Why: the page asks once at load and then each hour.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/site/update" => Some(Ok(json_reply(&status::json()))),
            _ => None,
        }
    }
    /// Answers POST /api/site/update. Why: the buttons of the prompt.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/site/update" => Some(loads_object(body).and_then(|fields| act(&fields)).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
}

/// Saves a changed choice and gives the state. Why: later, never, ask and channel all end so.
fn saved(choice: Choice) -> Result<Value, String> {
    choice::save(choice)?;
    Ok(status::json())
}

/// Does what the body asks: {do} or {channel}. Why: one POST for the buttons and the setting.
fn act(fields: &Map<String, Value>) -> Result<Value, String> {
    let choice = choice::load();
    if let Some(channel_name) = fields.get("channel").and_then(Value::as_str) {
        let channel = Channel::parse(channel_name).ok_or("channel is latest or nightly")?;
        let answer = saved(Choice { channel, ..choice })?;
        wbs_common::spawn_named("siteupdate-check", status::check);
        return Ok(answer);
    }
    match fields.get("do").and_then(Value::as_str).unwrap_or_default() {
        "now" => status::update_now(),
        "later" => saved(choice.later(choice::now())),
        "never" => saved(Choice { never: true, ..choice }),
        "ask" => saved(Choice { never: false, later_until: 0.0, ..choice }),
        "rollback" => status::rollback(),
        "check" => {
            status::check();
            Ok(status::json())
        }
        _ => Err("do is now, later, never, ask, rollback or check".into()),
    }
}

/// Plugs /api/site/update into the host and starts the daily check. Why: the host calls each crate's `plug` when it
/// starts.
pub fn plug() {
    wbs_plugin::register(&SiteUpdate);
    status::start();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held route is in the catalogue (the supervisor finds its process with it) and is no command of a protocol.
    #[test]
    fn no_protocol_offers_a_held_route() {
        let endpoint = SiteUpdate.endpoints().into_iter().find(|endpoint| endpoint.path == "/api/site/update").unwrap();
        assert!(endpoint.get && !endpoint.post);
    }
}
