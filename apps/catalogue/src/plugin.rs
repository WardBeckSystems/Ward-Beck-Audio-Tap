// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the asset catalogue to the Tap host: /api/catalogue and the routes below it.

use crate::listener::Task;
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

    /// Starts the threads: the write-back queue, the look at the held files, the moves between the storage tiers, and the one
    /// reading of the classification schemes.
    fn start(&self) {
        wbs_common::spawn_named("catalogue-queue", crate::queue::run);
        wbs_common::spawn_named("catalogue-holds", crate::holds::run);
        wbs_common::spawn_named("catalogue-tiers", crate::tiers::run);
        wbs_common::spawn_named("catalogue-terms", crate::terms::run);
    }

    /// Answers GET /api/catalogue and the routes below it.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/catalogue" => Some(reply(crate::read(query))),
            "/api/catalogue/stacks" => Some(reply(crate::stacks::read(query))),
            "/api/catalogue/takes" => Some(reply(crate::takes::read(query))),
            "/api/catalogue/categories" => Some(reply(crate::takes::categories(query))),
            "/api/catalogue/unregistered" => Some(reply(crate::unregistered::read(query))),
            "/api/catalogue/music" => Some(reply(crate::listener::read(query))),
            "/api/catalogue/tiers" => Some(reply(crate::tiers::read(query))),
            "/api/catalogue/alike" => Some(reply(crate::listener::alike(query))),
            "/api/catalogue/notes" => Some(reply(crate::notes::read(query))),
            "/api/catalogue/adm" => Some(reply(crate::audio_definition_model::read(query))),
            "/api/catalogue/terms" => Some(reply(crate::terms::read(query))),
            "/api/catalogue/ebucore" => Some(Ok(match crate::ebucore(query) {
                Ok(document) => Reply::Raw(200, vec![("Content-Type".into(), "application/xml; charset=utf-8".into())], document.into_bytes()),
                Err(error) => failure(&error),
            })),
            _ => None,
        }
    }

    /// Answers POST /api/catalogue and the routes below it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        let act = match path {
            "/api/catalogue" => crate::post,
            "/api/catalogue/stacks" => crate::stacks::post,
            "/api/catalogue/notes" => crate::notes::post,
            "/api/catalogue/adm" => crate::audio_definition_model::post,
            "/api/catalogue/categories" => crate::takes::change_categories,
            "/api/catalogue/tiers" => crate::tiers::post,
            "/api/catalogue/unregistered" => crate::unregistered::register,
            "/api/catalogue/music" => |fields| crate::listener::act(Task::Music, fields),
            "/api/catalogue/alike" => |fields| crate::listener::act(Task::Likeness, fields),
            _ => return None,
        };
        Some(match loads_object(body) {
            Ok(fields) => reply(act(fields)),
            Err(reason) => Ok(json_error(400, &reason)),
        })
    }

    /// Keeps the bodies out of the log: they can have names and rights. The catalogue logs the action and the UUID
    /// (Universally Unique Identifier) itself.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        ["/api/catalogue", "/api/catalogue/stacks", "/api/catalogue/notes", "/api/catalogue/categories", "/api/catalogue/adm"].contains(&path)
    }
}

/// Plugs the catalogue into the host.
pub fn plug() {
    wbs_plugin::register(&CataloguePlugin);
}
