// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Setup: /api/settings (the saved state of each app, read and restored in one request) and /api/profile (the
//! install profile).
//!
//! User request, 2026-12-07: the .WBS console file "needs rack settings... ins and outs... the routes".
//!
//! Files:
//! - lib.rs: the crate root (this file).
//! - settings.rs: the state files.
//! - profile.rs: the switch of the install profile.
//! - plugin.rs: the host plugin and the routes.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;
pub use settings::BEFORE_RESTART;

mod consoles;
mod profile;
mod secrets;
mod settings;

