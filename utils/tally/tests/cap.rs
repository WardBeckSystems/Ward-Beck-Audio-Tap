/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
//! The limit of the tally store: how many tallies it holds, and the one warning when it is full.
//!
//! Why a separate test file: this test fills the one store of its process, so it must not share a process with the
//! other tests. It runs itself once more as a child, to read what the child writes to its standard error.

use serde_json::json;

/// The most tallies of one Tap (TALLIES_MAXIMUM in src/lib.rs).
const MAXIMUM: usize = 32000;
/// The environment variable that tells the child to fill the store.
const CHILD: &str = "WBS_TALLY_CAP_CHILD";

#[test]
fn a_full_store_refuses_new_tallies_and_warns_once() {
    if std::env::var_os(CHILD).is_some() {
        for number in 0..MAXIMUM {
            assert!(wbs_tally::set(&format!("cap/{number}"), "", "", json!(true), "xtm"), "tally {number} is taken");
        }
        assert!(!wbs_tally::set("cap/over", "", "", json!(true), "xtm"));
        assert!(!wbs_tally::set("cap/over-again", "", "", json!(true), "xtm"));
        assert_eq!(wbs_tally::value("cap/over"), None);
        assert!(wbs_tally::set("cap/0", "", "", json!(false), "xtm"), "a tally that is held still changes");
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_full_store_refuses_new_tallies_and_warns_once", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{errors}");
    assert_eq!(errors.matches("the store is full").count(), 1, "{errors}");
    assert!(errors.contains("first refused: cap/over\n"), "{errors}");
}
