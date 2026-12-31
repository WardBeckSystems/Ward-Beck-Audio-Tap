// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the imports to the Tap host: /api/import and the parts of an upload.
//!
//! Why the parts have a path under /api/ingest/: the host gives the body there as it is. Everywhere else it reads it as text.

use crate::desk::Desk;
use std::sync::OnceLock;
use uuid::Uuid;
use wbs_plugin::reply::{json_error, loads_object, query_value, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The path of the parts. Why a text of its own: so it is in the list of endpoints, and a Tap in many processes sends each
/// part here at once. Else it asks the BROWSER rack first, which has /api/ingest.
const PARTS: &str = "/api/ingest/import";

struct ImportPlugin;

fn desk() -> &'static Desk {
    static DESK: OnceLock<Desk> = OnceLock::new();
    DESK.get_or_init(Desk::from_environment)
}

/// Gives the answer, or 400 with the reason.
fn answer(result: Result<serde_json::Value, String>) -> RouteResult {
    Ok(result.map_or_else(|why| json_error(400, &why), |value| json_reply(&value)))
}

/// Gives the upload and the offset of `<upload>/<offset>`.
fn part_of(rest: &str) -> Option<(Uuid, u64)> {
    let (identifier, offset) = rest.split_once('/')?;
    Some((Uuid::parse_str(identifier).ok()?, offset.parse().ok()?))
}

impl Plugin for ImportPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "import"
    }

    fn start(&self) {
        wbs_plugin::spawn_named("import-copy", || desk().work());
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        if path != "/api/import" {
            return None;
        }
        if let Some(words) = query_value(query, "find") {
            return Some(Ok(json_reply(&desk().find(&words))));
        }
        if query_value(query, "quarantine").is_some() {
            return Some(Ok(json_reply(&desk().quarantine())));
        }
        let Some(identifier) = query_value(query, "uuid") else { return Some(Ok(json_reply(&desk().status()))) };
        let record = Uuid::parse_str(identifier.trim()).ok().and_then(|identifier| desk().record(&identifier));
        Some(Ok(record.map_or_else(|| json_error(404, "no such asset"), |record| Reply::Json(200, serde_json::to_vec(&record).unwrap_or_default()))))
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/import").then(|| answer(loads_object(body).and_then(|fields| desk().post(&fields))))
    }

    fn post_bytes(&self, path: &str, body: &[u8]) -> Option<RouteResult> {
        let rest = path.strip_prefix(PARTS)?.strip_prefix('/')?;
        let Some((identifier, offset)) = part_of(rest) else { return Some(Ok(json_error(400, "the path ends in <upload>/<offset>"))) };
        Some(answer(desk().add_part(&identifier, offset, body)))
    }
}

/// Plugs the imports into the host.
pub fn plug() {
    wbs_plugin::register(&ImportPlugin);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_an_upload_have_their_own_endpoint() {
        let endpoints = ImportPlugin.endpoints();
        assert!(endpoints.iter().any(|endpoint| endpoint.path == PARTS && endpoint.post && !endpoint.get), "{endpoints:?}");
        assert!(endpoints.iter().any(|endpoint| endpoint.path == "/api/import" && endpoint.post && endpoint.get));
        assert_eq!(part_of("019b7000-0000-7000-8000-000000000001/42").map(|part| part.1), Some(42));
        assert!(part_of("../42").is_none() && part_of("019b7000-0000-7000-8000-000000000001/-1").is_none());
        assert!(ImportPlugin.post_bytes("/api/ingest/browser-tab", b"").is_none(), "the part of another plugin");
        let Some(Ok(Reply::Json(status, _))) = ImportPlugin.post_bytes("/api/ingest/import/x", b"") else { panic!() };
        assert_eq!(status, 400);
    }
}
