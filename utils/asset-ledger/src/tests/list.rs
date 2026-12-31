// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The list of the new and changed recordings.

use super::*;

#[test]
fn a_look_gives_only_what_is_new_or_changed() {
    let folder = Folder::new("changed");
    let (first, second) = (folder.path("first.wav"), folder.path("inside/second.wav"));
    let mut list = ChangedList::default();
    let mut look = || list.look(vec![folder.0.clone()]).files;
    let checksum = record_take(&first, asset(1), &[1; 300]);
    std::fs::create_dir_all(folder.path("inside")).unwrap();
    std::fs::write(&second, wave_bytes(Some(asset(2)), None, &[2; 300])).unwrap();
    let known = KnownFile { path: first.clone(), asset: Some(asset(1)), audio_sha256: Some(checksum) };
    let open = KnownFile { path: second.clone(), asset: None, audio_sha256: None };
    assert_eq!(look(), [known.clone(), open]);
    assert_eq!(look(), []);

    // The recorder closes the second file: its sidecar comes with the checksum.
    let checksum = record_take(&second, asset(2), &[2; 330]);
    assert_eq!(look(), [KnownFile { path: second.clone(), asset: Some(asset(2)), audio_sha256: Some(checksum) }]);
    assert_eq!(look(), []);
    // Only the audio of the first file changes. What its sidecar says is told with it.
    std::fs::write(&first, wave_bytes(Some(asset(1)), None, &[3; 360])).unwrap();
    assert_eq!(look(), [known]);

    std::fs::remove_file(&first).unwrap();
    look();
    assert!(!list.has(&first) && list.has(&second), "a sidecar alone is no recording");
}
