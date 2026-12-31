// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the snapshots to the Tap host: /api/snapshot and the parameters that fire them.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the snapshots. The host calls `plug`
//! when it starts.

use wbs_plugin::params::{self, Parameter};
use wbs_plugin::reply::{loads_object, query_integer, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The snapshots as a host plugin. Why: the host registers one value for each plugin.
struct SnapshotPlugin;

impl Plugin for SnapshotPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "snapshot"
    }

    /// Answers GET /api/snapshot[?number=n].
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/snapshot" => Some(query_integer(query, "number", 0).map(|number| match number {
                0 => json_reply(&crate::status()),
                _ => crate::detail(number.max(0) as u64).map_or_else(|| Reply::Json(404, br#"{"error": "no such snapshot"}"#.to_vec()), |snapshot| json_reply(&snapshot)),
            })),
            _ => None,
        }
    }

    /// Answers POST /api/snapshot.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/snapshot" => Some(loads_object(body).and_then(|fields| crate::post(&fields)).map(|status| json_reply(&status))),
            _ => None,
        }
    }
}

/// Plugs the snapshots into the host and declares the parameters that fire them.
/// Why: LOGIC and the control protocols fire a cue as they set any parameter.
pub fn plug() {
    wbs_plugin::register(&SnapshotPlugin);
    let number = |path: &str, label: &str, pointer: &str, body: &str| {
        Parameter::number("snapshot", path, label, 1.0, 999.0, "", 1.0).read("/api/snapshot", pointer).write("/api/snapshot", body).on_air()
    };
    params::declare(vec![
        Parameter::action("snapshot", "snapshot/go", "SNAPSHOT · CUE GO").write("/api/snapshot", r#"{"action": "go"}"#).on_air(),
        Parameter::action("snapshot", "snapshot/back", "SNAPSHOT · CUE BACK").write("/api/snapshot", r#"{"action": "back"}"#).on_air(),
        number("snapshot/cue", "SNAPSHOT · CUE NUMBER", "/cue", r#"{"action": "cue", "cue": $v}"#),
        number("snapshot/recall", "SNAPSHOT · RECALL NUMBER", "/recall/number", r#"{"action": "recall", "number": $v}"#),
    ]);
}
