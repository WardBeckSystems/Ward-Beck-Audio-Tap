// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site self-update (Tap #16, docs/INSTALL-PROFILES.md item 20): the Tap with benefits looks for a newer XTM (Ward-Beck XTM console)
//! site in its release once a day, and swaps it in only when the user says OK on the page.
//!
//! User, 2026-12-10: "JUST UPDATE ITSELF WITH THE USERS ok".
//!
//! Files:
//! - lib.rs: the crate root (this file).
//! - version.rs: the compare of two XTM versions.
//! - release.rs: the release on GitHub: its assets and the site version it carries.
//! - choice.rs: the user's choice (never, later, the channel) kept in `tap.json` `site_update`.
//! - swap.rs: download, checksum, unpack and the swap of `site/` (and the rollback).
//! - signature.rs: the Ed25519 signature of `site.zip` and the public key built into the Tap.
//! - status.rs: the live state and the daily check.
//! - plugin.rs: the host plugin and the routes.

// The host plugin: the routes and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod choice;
mod release;
mod signature;
mod status;
mod swap;
mod version;
