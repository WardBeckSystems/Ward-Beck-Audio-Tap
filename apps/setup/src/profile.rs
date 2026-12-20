// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The install profile: POST /api/profile switches the profile (`wbs_common::profile`) and the test mode.
//!
//! Why a separate file: the switch of the profile is one job, apart from the state files. plugin.rs calls
//! `set_profile`.

use serde_json::{json, Map, Value};
use wbs_common::profile;
use wbs_plugin::{json_reply, RouteResult};

/// Applies POST /api/profile {profile?, test_mode?}: the change applies now and goes into tap.json. When the bind
/// address or the firewall must follow the change, the answer has restart_needed: true. An unknown profile gives 400.
///
/// Why: the install profile and the test mode must change with no new install (docs/INSTALL-PROFILES.md).
pub(crate) fn set_profile(body: &Map<String, Value>) -> RouteResult {
    let mut restart_needed = false;
    if let Some(requested) = body.get("profile") {
        let Some(profile_choice) = requested.as_str().and_then(profile::Profile::parse) else {
            return Ok(wbs_plugin::reply::json_error(400, "profile: listen, local, full or lab"));
        };
        restart_needed = profile::set(profile_choice)?;
    }
    if let Some(requested) = body.get("test_mode") {
        let Some(test_mode) = requested.as_bool() else {
            return Ok(wbs_plugin::reply::json_error(400, "test_mode: true or false"));
        };
        profile::set_test_mode(test_mode)?;
    }
    let mut out = profile::json();
    out["restart_needed"] = json!(restart_needed);
    Ok(json_reply(&out))
}
