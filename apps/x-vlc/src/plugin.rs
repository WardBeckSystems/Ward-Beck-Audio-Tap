// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of VLC (VideoLAN Client) REMOTE for the Tap host: POST /api/vlc.
//!
//! Why: a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds its route through the trait.
struct VlcPlugin;

impl Plugin for VlcPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "xvlc"
    }
    /// GET says only that this Tap has the relay. Why: the page asks before it says that a newer Tap is needed.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/vlc").then(|| Ok(json_reply(&serde_json::json!({"relay": true}))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/vlc").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
    /// The host does not log these requests. Why: each one carries the password of VLC, and the page polls.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        path == "/api/vlc"
    }
}

/// Registers the plugin. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&VlcPlugin);
}
