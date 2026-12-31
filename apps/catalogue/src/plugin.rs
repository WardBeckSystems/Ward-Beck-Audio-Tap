// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the asset catalogue to the Tap host: /api/catalogue and /api/catalogue/stacks.

use serde_json::Value;
use wbs_asset_catalogue::{Error, Result};
use wbs_plugin::reply::{json_error, loads_object, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The catalogue as a host plugin. Why: the host registers one value for each plugin.
struct CataloguePlugin;

/// Gives a failure with the status that tells the caller what to do.
fn failure(error: &Error) -> Reply {
    let status = match error {
        Error::Refused(_) => 400,
        Error::NotFound(_) => 404,
        Error::Conflict(_) => 409,
        Error::Busy | Error::Damaged(_) | Error::Newer(_) | Error::Storage(_) => 503,
    };
    json_error(status, &error.to_string())
}

fn reply(result: Result<Value>) -> RouteResult {
    Ok(result.map_or_else(|error| failure(&error), |value| json_reply(&value)))
}

impl Plugin for CataloguePlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "catalogue"
    }

    /// Starts the thread of the write-back queue.
    fn start(&self) {
        wbs_common::spawn_named("catalogue-queue", crate::queue::run);
    }

    /// Answers GET /api/catalogue, GET /api/catalogue/stacks and GET /api/catalogue/ebucore.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/catalogue" => Some(reply(crate::read(query))),
            "/api/catalogue/stacks" => Some(reply(crate::stacks::read(query))),
            "/api/catalogue/ebucore" => Some(Ok(match crate::ebucore(query) {
                Ok(document) => Reply::Raw(200, vec![("Content-Type".into(), "application/xml; charset=utf-8".into())], document.into_bytes()),
                Err(error) => failure(&error),
            })),
            _ => None,
        }
    }

    /// Answers POST /api/catalogue and POST /api/catalogue/stacks.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/catalogue" => Some(match loads_object(body) {
                Ok(fields) => reply(crate::post(fields)),
                Err(reason) => Ok(json_error(400, &reason)),
            }),
            "/api/catalogue/stacks" => Some(match loads_object(body) {
                Ok(fields) => reply(crate::stacks::post(fields)),
                Err(reason) => Ok(json_error(400, &reason)),
            }),
            _ => None,
        }
    }

    /// Keeps the bodies out of the log: they can have names and rights. The catalogue logs the action and the UUID
    /// (Universally Unique Identifier) itself.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        ["/api/catalogue", "/api/catalogue/stacks"].contains(&path)
    }
}

/// Plugs the catalogue into the host.
pub fn plug() {
    wbs_plugin::register(&CataloguePlugin);
}
