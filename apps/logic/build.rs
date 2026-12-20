// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: it writes this plugin's own endpoint catalogue. `wbs_plugin::endpoints!()` reads it.
//!
//! Why: each plugin declares its own endpoints, so that the host and NMOS (Networked Media Open Specifications) IS-12 can list them at run time.

/// Writes the endpoint catalogue. Why: Cargo runs it before it builds the crate.
fn main() {
    wbs_plugin_build::endpoints();
}
