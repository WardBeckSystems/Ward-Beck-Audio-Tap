// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every place in the sources of the Tap and its modules that deletes, renames or links files
//! (WardBeckSystems/WBSps.ca-Site-building-tools#153): nothing under a legal hold can be deleted by any of them.
//!
//! The test fails when a source file that is not in the list begins to do so. Then: does it touch a file of a recording that is there
//! already? Ask `wbs_hold_gate::may_go` just before, and add the file as `Asks`. If not, add it with the reason.
//!
//! It reads text and not meaning: a program that is started, or a write into an open file, is not found. The list of the writers of audio
//! files is docs/AUDIO-FILE-WRITERS.md.

use std::path::{Path, PathBuf};
use Touches::{Asks, ItsOwn, NoRecording};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Touches {
    /// A file of a recording that is there already. It asks first.
    Asks,
    /// Only what the same work has just made and not finished, or its own note beside it.
    ItsOwn,
    /// Nothing that belongs to a recording.
    NoRecording,
}

const PLACES: &[(&str, Touches, &str)] = &[
    ("utils/asset-catalogue/src/write_back.rs", Asks, "an export is replaced: `check_write`, in the transaction of the rename"),
    ("utils/asset-catalogue/src/sidecar.rs", Asks, "the sidecar that this catalogue wrote before is replaced: `check_hold`, in the transaction of the rename"),
    ("utils/audio-proxies/src/cache.rs", Asks, "the cache: expiry.rs and work.rs ask the `Guard` before each call"),
    ("utils/ingest/src/release.rs", Asks, "a file leaves the quarantine: the `Guard` of the `Hooks`"),
    ("utils/storage-tiers/src/removal.rs", Asks, "the old copy, after a checked one is in a storage tier: the `Guard` of the `Mover` for each file, and the catalogue in the transaction of the removal"),
    ("utils/storage-tiers/src/shelf.rs", ItsOwn, "its own unfinished copies in `.wbs-moving` and its own mark; the renames never go over a file or a folder"),
    ("modules/SUB MODULE - MOS.WBSps.ca/rust/src/transfer.rs", ItsOwn, "its own unfinished transfer; a name that is taken gets a number"),
    ("modules/SUB MODULE - Sprockets.WBSps.ca/rust/src/derive.rs", ItsOwn, "an export or a repair that failed"),
    ("modules/SUB MODULE - Sprockets.WBSps.ca/rust/src/flac_copy.rs", ItsOwn, "a copy that failed"),
    ("modules/SUB MODULE - Sprockets.WBSps.ca/rust/src/mix_follow.rs", ItsOwn, "the sidecar of the take that it writes now"),
    ("utils/audio-definition-model/src/linked_file.rs", ItsOwn, "a new file that failed"),
    ("utils/audio-profile/src/store.rs", ItsOwn, "a measurement by the checksum of the audio, replaced by one of the same audio"),
    ("utils/ingest/src/copy.rs", ItsOwn, "its own unfinished copy; the rename never goes over a file"),
    ("utils/ingest/src/store.rs", ItsOwn, "its own work folder `.wbs-import`"),
    ("utils/delivery-package/src/depot.rs", ItsOwn, "its own unfinished package; the rename never goes over a folder"),
    ("SUB MODULE - core/utils/asset-address/src/references.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("SUB MODULE - core/utils/common/src/guard.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("SUB MODULE - core/utils/common/src/profile.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("SUB MODULE - core/utils/log/src/lib.rs", NoRecording, "the log of the Tap, with a size limit"),
    ("SUB MODULE - core/utils/log/src/test_program.rs", NoRecording, "the folders of test programs that ended"),
    ("SUB MODULE - core/utils/mxl/src/files.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("SUB MODULE - core/utils/mxl/src/sweep.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("SUB MODULE - core/utils/sdp/src/files.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/aes67/src/remembered.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/catalogue/src/unregistered.rs", ItsOwn, "its own unfinished record `<name>.json` beside a file with no UUID; the rename never goes over a file"),
    ("utils/asset-catalogue/src/migrations.rs", NoRecording, "its own older copies of the database, made before a migration: the newest three stay"),
    ("apps/import/src/watch.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/as-run/src/settings.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/catalogue/src/takes.rs", NoRecording, "the imported list of sound categories"),
    ("apps/audio-profiles/src/queue.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/cbc/src/domain.rs", NoRecording, "a fetched test stream and its flows"),
    ("apps/cbc/src/stack.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/ledger/src/settings.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/mxl/src/testsignals.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("apps/racks/src/video.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("apps/receivers/src/remembered.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/setup/src/consoles.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/shows/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed; a list that cannot be read is kept as `.damaged`"),
    ("apps/siteupdate/src/status.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/siteupdate/src/swap.rs", NoRecording, "the files of the web site"),
    ("apps/snapshot/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("apps/spectrolith/worker/src/out.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("apps/x-camera-follow/src/log.rs", NoRecording, "a log with a size limit"),
    ("apps/x-conditioning/src/pipeline.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("apps/x-player/src/output/unix.rs", NoRecording, "the socket of a player"),
    ("host/src/racks/supervisor.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - ANC.WBSps.ca/rust/speech/src/model.rs", NoRecording, "a fetched speech model"),
    ("modules/SUB MODULE - ANC.WBSps.ca/rust/src/chat.rs", NoRecording, "a log with an age limit"),
    ("modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/rust/src/host.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - COMS.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - COMS.WBSps.ca/rust/src/own_process.rs", NoRecording, "tests only: the folder of one test"),
    ("modules/SUB MODULE - Faders.WBSps.ca/rust/src/own_process.rs", NoRecording, "tests only: the folder of one test"),
    ("modules/SUB MODULE - Faders.WBSps.ca/rust/src/listen.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - Codec-Link.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - NDI.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - NMOS-BCP-008.WBSps.ca/rust/src/dead.rs", NoRecording, "live signals in shared memory (MXL (Media eXchange Layer) flows and rings)"),
    ("modules/SUB MODULE - NMOS-IS-04.WBSps.ca/rust/src/toolkit.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - NMOS-IS-07.WBSps.ca/rust/src/receipt_route.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - NMOS-IS-07.WBSps.ca/rust/src/published.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - SNMP.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - Stream-Deck.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("modules/SUB MODULE - Touch-Panel-Builder.WBSps.ca/rust/src/store.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("utils/asset-ledger/src/state.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
    ("utils/music-analysis/src/test_sounds.rs", NoRecording, "the folder of its own tests"),
    ("utils/sacn/src/claim.rs", NoRecording, "settings or state of the program: written beside, then renamed"),
];

/// What deletes, moves or replaces, in the sources.
const CALLS: [&str; 6] = ["remove_file", "remove_dir", "unlink", "fs::rename", "hard_link", "rename_new("];
const NOT_LOOKED_IN: [&str; 7] = ["target", "node_modules", ".git", "web", "tests", "examples", "benches"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() && !path.is_symlink() {
            if !NOT_LOOKED_IN.contains(&name.as_str()) {
                sources(&path, found);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && !["build.rs", "test.rs"].contains(&name.as_str()) {
            found.push(path);
        }
    }
}

/// Tells whether the text has such a call outside its comments and its modules of tests.
fn has_call(text: &str) -> bool {
    let starts_tests = |lines: &[&str]| lines[0].starts_with("#[cfg(") && lines[0].contains("test") && lines[1..].iter().take(3).any(|line| line.contains("mod ") && line.ends_with("tests {"));
    let lines: Vec<&str> = text.lines().collect();
    let mut is_test = false;
    for (place, line) in lines.iter().enumerate() {
        is_test = (is_test && *line != "}") || starts_tests(&lines[place..]);
        if !is_test && !line.trim_start().starts_with("//") && CALLS.iter().any(|call| line.contains(call)) {
            return true;
        }
    }
    false
}

#[test]
fn every_place_that_deletes_is_known() {
    let root = root();
    let mut found = Vec::new();
    ["apps", "utils", "host/src", "modules", "SUB MODULE - core"].iter().for_each(|folder| sources(&root.join(folder), &mut found));
    let deleting: Vec<String> = found.iter().filter(|path| has_call(&std::fs::read_to_string(path).unwrap_or_default())).map(|path| path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
    let new: Vec<_> = deleting.iter().filter(|path| !PLACES.iter().any(|place| place.0 == **path)).collect();
    assert!(new.is_empty(), "these files delete or rename and are not in the list of this test (its first lines say what to do): {new:#?}");
    // A module that is not checked out here has nothing to look at.
    let gone: Vec<_> = PLACES.iter().filter(|place| root.join(place.0).exists() && !deleting.iter().any(|path| path == place.0)).map(|place| place.0).collect();
    assert!(gone.is_empty(), "these do not delete any more, take them out of the list: {gone:#?}");
    assert!(PLACES.iter().all(|place| !place.2.is_empty()));
}

/// The places that touch a recording: the words of the question are in the sources beside them.
#[test]
fn every_place_that_touches_a_recording_asks() {
    let asks = [
        ("utils/asset-catalogue/src/write_back.rs", "holds::check_write(transaction, &job.asset)", 2),
        ("utils/asset-catalogue/src/sidecar.rs", "check_hold(transaction, &job.asset)", 1),
        ("utils/ingest/src/release.rs", "guard.may_move(", 1),
        ("utils/audio-proxies/src/work.rs", "may_go(self.guard", 2),
        ("utils/audio-proxies/src/expiry.rs", "(self.0.guard)(", 1),
        ("utils/audio-proxies/src/lib.rs", "expiry::may_go(&self.0.guard", 1),
        ("utils/storage-tiers/src/removal.rs", "(self.guard)(", 1),
        ("utils/storage-tiers/src/removal.rs", "self.store.take_away(", 1),
        ("apps/catalogue/src/tiers.rs", "wbs_hold_gate::may_go(", 1),
        ("apps/import/src/desk.rs", "wbs_hold_gate::may_go(", 1),
        ("apps/proxies/src/lib.rs", "wbs_hold_gate::which_may_go(", 1),
    ];
    for (path, words, count) in asks {
        let text = std::fs::read_to_string(root().join(path)).unwrap();
        assert_eq!(text.matches(words).count(), count, "{path}: {words}");
    }
    assert_eq!(PLACES.iter().filter(|place| place.1 == Asks).count(), 5);
    assert!(PLACES.iter().any(|place| place.1 == ItsOwn) && PLACES.iter().any(|place| place.1 == NoRecording));
}

#[test]
fn the_search_sees_a_call_and_not_a_comment_or_a_test() {
    assert!(has_call("fn a() {\n    std::fs::remove_file(path);\n}"));
    assert!(!has_call("// std::fs::remove_file(path)\n#[cfg(test)]\nmod tests {\n    fn a() { std::fs::remove_file(path); }\n}"));
    assert!(has_call("fn a() { std::fs::remove_dir_all(path); }\n#[cfg(test)]\nmod tests {}"));
    assert!(has_call("#[cfg(test)]\nmod list_tests {\n    fn a() {}\n}\nfn b() { std::fs::remove_dir_all(path); }"), "after the tests");
}
