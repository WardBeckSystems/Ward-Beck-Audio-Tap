// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap is built with the Stream Deck USB (Universal Serial Bus) driver (feature `device` of wbs-streamdeck, Stream-Deck.WBSps.ca#1).
//!
//! Why: without it, PUSH TO STREAM DECK only says "built without the Stream Deck driver".

/// Checks that GET /api/streamdeck says `"device_driver": true`. Why: the host's Cargo.toml must keep the feature on.
#[test]
fn streamdeck_driver_is_built_in() {
    assert_eq!(wbs_streamdeck::status()["device_driver"], serde_json::Value::Bool(true));
}
