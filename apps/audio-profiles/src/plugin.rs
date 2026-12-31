// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the background measurements to the Tap host: /api/audio-profiles.

use crate::keeper::{Keeper, BETWEEN_LOOKS};
use crate::pause::{Processors, Watch};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;
use uuid::Uuid;
use wbs_plugin::reply::{json_error, loads_object, query_value};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The measurements as a host plugin. Why: the host registers one value for each plugin.
struct AudioProfilesPlugin;

/// A request that is not done: the status, and why.
type Refused = (u16, String);

/// Gives the one keeper of this program. Its queue is beside the log.
pub(crate) fn keeper() -> &'static Keeper {
    static KEEPER: OnceLock<Keeper> = OnceLock::new();
    KEEPER.get_or_init(|| {
        let log = wbs_log::log_path();
        Keeper::new(&log.with_file_name("audio-profile-queue.json"), &wbs_audio_profile::profile_folder(&log), SystemTime::now())
    })
}

/// The body of a POST. A wrong name is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Measure { uuid: Option<Uuid>, path: Option<PathBuf> },
    MeasureOld {},
    Stop {},
}

fn not_known() -> Refused {
    (404, "this recording is in no folder of SPROCKETS and in no store of IMPORT, or the first look is not done yet: a minute after the start".into())
}

/// Answers GET /api/audio-profiles.
fn read(query: &str) -> Result<Value, Refused> {
    if let Some(text) = query_value(query, "uuid") {
        let asset = Uuid::parse_str(text.trim()).map_err(|_| (400, "uuid is the UUID (Universally Unique Identifier) of a recording".to_string()))?;
        return keeper().queue().files_of(asset).ok_or_else(not_known);
    }
    let queue = keeper().queue();
    Ok(if query_value(query, "list").is_some() { queue.lists() } else { queue.status() })
}

/// Does POST /api/audio-profiles.
fn act(fields: Map<String, Value>) -> Result<Value, Refused> {
    let answer = match serde_json::from_value(Value::Object(fields)).map_err(|error| (400, error.to_string()))? {
        Request::Measure { uuid: Some(asset), path: None } => keeper().queue().ask_for(|recording| recording.asset == Some(asset)).ok_or_else(not_known)?,
        Request::Measure { uuid: None, path: Some(path) } => keeper().queue().ask_for(|recording| recording.path == path).ok_or_else(not_known)?,
        Request::Measure { .. } => return Err((400, "measure needs a uuid or a path, and not both".into())),
        Request::MeasureOld {} => keeper().queue().ask_for_old(),
        Request::Stop {} => keeper().queue().stop(),
    };
    keeper().wake();
    Ok(answer)
}

fn reply(result: Result<Value, Refused>) -> RouteResult {
    Ok(result.map_or_else(|(status, reason)| json_error(status, &reason), |value| json_reply(&value)))
}

impl Plugin for AudioProfilesPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "audio-profiles"
    }

    /// Starts the one thread. A dry run (the tests of the host) has none: it would read the recordings of the user.
    fn start(&self) {
        if !wbs_common::dry_run() {
            wbs_common::spawn_named("audio-profiles", || keeper().run(BETWEEN_LOOKS, Watch::new(Processors::now)));
        }
    }

    /// Answers GET /api/audio-profiles.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/audio-profiles" => Some(reply(read(query))),
            _ => None,
        }
    }

    /// Answers POST /api/audio-profiles.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/audio-profiles" => Some(reply(loads_object(body).map_err(|reason| (400, reason)).and_then(act))),
            _ => None,
        }
    }
}

/// Plugs the measurements into the host.
pub fn plug() {
    wbs_plugin::register(&AudioProfilesPlugin);
}
