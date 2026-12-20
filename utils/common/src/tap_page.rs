// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which Tap page the host has: "xtm" (the XTM (Ward-Beck XTM console)'s one-file rack, WBS_TAP_PAGE at build time) or "built-in"
//! (host/web/tap.html). The host sets it one time at start; /api/status and /api/diagnostics show it.
//!
//! Why a separate file: the host knows the page (host/build.rs), but the status routes are in plugins, and a plugin
//! never reads the host. This crate is the one place that both use (Tap #14).

use std::sync::OnceLock;

static SOURCE: OnceLock<&'static str> = OnceLock::new();

/// Records the source of the page. Only the first call counts.
///
/// Why: main.rs calls it before the plugins start, with the value that host/build.rs gave.
pub fn set(source: &'static str) {
    let _ = SOURCE.set(source);
}

/// Gives the source of the page: "xtm" or "built-in" (also "built-in" when the host did not set it, as in a test).
///
/// Why: the status routes tell which page a binary serves at /tap, without a fetch of the page.
pub fn source() -> &'static str {
    SOURCE.get().copied().unwrap_or("built-in")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_set_wins() {
        set("xtm");
        set("built-in");
        assert_eq!(source(), "xtm");
    }
}
