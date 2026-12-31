// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the as-run log to the Tap host: /api/as-run.

use serde_json::Value;
use wbs_asset_ledger::{Error, Result};
use wbs_plugin::reply::{json_error, loads_object};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The as-run log as a host plugin. Why: the host registers one value for each plugin.
struct AsRunPlugin;

/// Gives the answer, or the failure with the status that tells the caller what to do.
fn reply(result: Result<Value>) -> RouteResult {
    Ok(match result {
        Ok(value) => json_reply(&value),
        Err(error) => {
            let status = match error {
                Error::Refused(_) => 400,
                Error::Busy(_) => 409,
                Error::Storage(_) => 503,
            };
            json_error(status, &error.to_string())
        }
    })
}

impl Plugin for AsRunPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "as-run"
    }

    /// Answers GET /api/as-run.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/as-run" => Some(reply(crate::read(query))),
            _ => None,
        }
    }

    /// Answers POST /api/as-run.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/as-run" => Some(match loads_object(body) {
                Ok(fields) => reply(crate::post(fields)),
                Err(reason) => Ok(json_error(400, &reason)),
            }),
            _ => None,
        }
    }
}

/// Plugs the as-run log into the host.
pub fn plug() {
    wbs_plugin::register(&AsRunPlugin);
}
