// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The build step: it makes this plugin's own endpoint catalogue.
//!
//! Why: `wbs_plugin::endpoints!()` in plugin.rs reads the catalogue, so that each plugin lists its own API (Application Programming Interface).

fn main() {
    wbs_plugin_build::endpoints();
}
