// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: writes the endpoint catalogue of the three plugins (x-encoder, x-monitor-out, x-record).
//!
//! Why: `wbs_plugin::endpoints!()` in each plugin file reads the catalogue, so that the host can list the API (Application Programming Interface).

/// Writes the endpoint catalogue. Why: Cargo runs it before each build of the crate.
fn main() {
    wbs_plugin_build::endpoints();
}
