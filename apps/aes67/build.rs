// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: it writes the endpoint catalogue of this plugin.
//!
//! Why: `wbs_plugin::endpoints!()` reads the catalogue, so that the plugin declares its own endpoints.

/// Writes the endpoint catalogue. Why: cargo runs this before it builds the crate.
fn main() {
    wbs_plugin_build::endpoints();
}
