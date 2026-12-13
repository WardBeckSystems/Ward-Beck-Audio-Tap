// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the site self-update to the Tap host: /api/site/update.
//!
//! - GET /api/site/update: {available, current, latest, tag, notes_url, channel, state, error, checked, skip,
//!   rollback}. The XTM (src/app/site-update.ts) shows its prompt when `available`.
//! - POST /api/site/update {do: "now" | "later" | "never" | "ask" | "rollback" | "check"} or {channel: "latest" |
//!   "nightly"}, from this machine only (host http.rs refuses any other address). Nothing updates without "now".
//!
//! Why a separate file: the host contract (wbs_plugin) is one job. The host calls `plug` when it starts.

use serde_json::{Map, Value};
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

use crate::choice::{self, Channel, Choice};
use crate::status;

/// The site self-update as a host plugin. Why: the host registers one value for each plugin.
struct SiteUpdate;

impl Plugin for SiteUpdate {
    wbs_plugin::endpoints!();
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
            "/api/site/update" => Some(loads_obj(body).and_then(|d| act(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Saves a changed choice and gives the state. Why: later, never, ask and channel all end so.
fn saved(c: Choice) -> Result<Value, String> {
    choice::save(c)?;
    Ok(status::json())
}

/// Does what the body asks: {do} or {channel}. Why: one POST for the buttons and the setting.
fn act(d: &Map<String, Value>) -> Result<Value, String> {
    let c = choice::load();
    if let Some(ch) = d.get("channel").and_then(Value::as_str) {
        let channel = Channel::parse(ch).ok_or("channel is latest or nightly")?;
        let v = saved(Choice { channel, ..c })?;
        wbs_common::spawn_named("siteupdate-check", status::check);
        return Ok(v);
    }
    match d.get("do").and_then(Value::as_str).unwrap_or_default() {
        "now" => status::update_now(),
        "later" => saved(c.later(choice::now())),
        "never" => saved(Choice { never: true, ..c }),
        "ask" => saved(Choice { never: false, later_until: 0.0, ..c }),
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
