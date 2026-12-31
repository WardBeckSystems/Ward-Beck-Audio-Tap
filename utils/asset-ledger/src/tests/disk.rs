// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A crash at every byte of a write, and a disk that is full.

use super::*;

/// Checks a ledger whose file was cut at some byte of a write: all entries before it are there, nothing is told as damage,
/// and the next entry goes on.
fn goes_on_after_a_cut(ledger: &Ledger, before: u64, whole: bool, cut: usize) {
    let verification = ledger.chain.verify(&[]).unwrap();
    assert!(verification.intact, "cut at {cut}: {verification:?}");
    assert_eq!(verification.entries, before + u64::from(whole), "cut at {cut}");
    let torn = verification.unfinished_bytes;
    let head = ledger.record(&entry(77)).unwrap();
    assert_eq!(head.sequence, before + u64::from(whole) + 1, "cut at {cut}");
    let verification = ledger.chain.verify(&[]).unwrap();
    assert!(verification.intact && verification.unfinished_bytes == 0, "cut at {cut}: {verification:?}");
    assert_eq!((verification.entries, verification.interruptions), (head.sequence, u64::from(torn > 0)), "cut at {cut}");
}

#[test]
fn a_crash_at_every_byte_of_a_line_loses_no_earlier_entry() {
    let folder = Folder::new("crash");
    let ledger = Ledger::new(&folder.path("ledger"));
    let before = filled(&ledger, 3).len();
    ledger.record(&entry(4)).unwrap();
    let all = std::fs::read(segment(&ledger, 1)).unwrap();
    for cut in before..=all.len() {
        std::fs::write(segment(&ledger, 1), &all[..cut]).unwrap();
        // Without its last byte, the end of the line, the entry is whole.
        goes_on_after_a_cut(&ledger, 3, cut + 1 >= all.len(), cut);
    }
}

#[test]
fn a_second_crash_at_every_byte_of_the_line_that_tells_the_first_one() {
    let folder = Folder::new("crash-again");
    let ledger = Ledger::new(&folder.path("ledger"));
    let before = filled(&ledger, 3).len();
    let torn = &std::fs::read(segment(&ledger, 1)).unwrap()[..before - 40];
    std::fs::write(segment(&ledger, 1), torn).unwrap();
    ledger.record(&entry(4)).unwrap();
    let all = std::fs::read(segment(&ledger, 1)).unwrap();
    for cut in torn.len()..=all.len() {
        std::fs::write(segment(&ledger, 1), &all[..cut]).unwrap();
        let whole = cut + 1 >= all.len();
        let entries = ledger.chain.verify(&[]).unwrap().entries;
        assert_eq!(entries, 2 + u64::from(whole), "cut at {cut}");
        ledger.record(&entry(77)).unwrap();
        let verification = ledger.chain.verify(&[]).unwrap();
        assert!(verification.intact && verification.unfinished_bytes == 0, "cut at {cut}: {verification:?}");
        assert_eq!((verification.entries, verification.interruptions), (entries + 1, 1), "cut at {cut}");
    }
}

#[test]
fn a_crash_at_every_byte_of_the_first_line_of_a_new_file() {
    let folder = Folder::new("crash-new-file");
    let ledger = Ledger { chain: Chain::with_segment_bytes(&folder.path("ledger"), 600) };
    let mut before = 0;
    while !segment(&ledger, 2).exists() {
        before += 1;
        ledger.record(&entry(before)).unwrap();
    }
    let all = std::fs::read(segment(&ledger, 2)).unwrap();
    for cut in 0..=all.len() {
        std::fs::write(segment(&ledger, 2), &all[..cut]).unwrap();
        goes_on_after_a_cut(&ledger, before as u64 - 1, cut + 1 >= all.len(), cut);
    }
}

#[test]
fn bytes_that_a_power_failure_leaves_do_not_stop_the_ledger() {
    let folder = Folder::new("power");
    let ledger = Ledger::new(&folder.path("ledger"));
    let text = filled(&ledger, 2);
    // The length of the file was on the disk and its content was not. More than the part that is read first.
    std::fs::write(segment(&ledger, 1), [text.as_bytes(), &vec![0u8; 200_000]].concat()).unwrap();
    goes_on_after_a_cut(&ledger, 2, false, 0);
}

/// Fills the ledger until the disk refuses, then until `make_room` made room, and checks what is told.
#[cfg(target_os = "linux")]
fn full_then_not(ledger: &Ledger, make_room: impl FnOnce()) {
    let mut written = 0;
    let error = loop {
        match ledger.record(&entry(written + 1)) {
            Ok(_) => written += 1,
            Err(error) => break error,
        }
        assert!(written < 10_000, "the disk is never full");
    };
    assert!(matches!(error, Error::Storage(_)), "{error}");
    assert!(ledger.record(&entry(500)).is_err());
    assert_eq!(ledger.chain.missed().unwrap().count, 2);
    let verification = ledger.chain.verify(&[]).unwrap();
    assert!(verification.intact && verification.entries == written as u64, "{verification:?}");
    make_room();
    ledger.record(&entry(501)).unwrap();
    let verification = ledger.chain.verify(&[]).unwrap();
    assert!(verification.intact, "{verification:?}");
    assert_eq!((verification.entries, verification.missed, ledger.chain.missed()), (written as u64 + 1, 2, None));
    println!("{written} entries fitted; an interruption: {}", verification.interruptions);
}

/// Not a test of its own: the next test starts it in a program whose files cannot grow.
#[cfg(target_os = "linux")]
#[test]
fn writer_with_a_limit() {
    let Some(folder) = std::env::var_os("ASSET_LEDGER_TEST_LIMIT") else { return };
    let limit = |bytes: u64| {
        let limit = libc::rlimit { rlim_cur: bytes, rlim_max: libc::RLIM_INFINITY };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limit) }, 0);
    };
    unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    limit(3000);
    full_then_not(&Ledger::new(Path::new(&folder)), || limit(1 << 20));
}

/// The system writes a part of the line and refuses the rest, as a full disk does.
#[cfg(target_os = "linux")]
#[test]
fn a_write_that_the_system_cuts_short_is_told() {
    let folder = Folder::new("limit");
    let output = std::process::Command::new(std::env::current_exe().unwrap()).args(["writer_with_a_limit", "--nocapture"]).env("ASSET_LEDGER_TEST_LIMIT", folder.path("ledger")).output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success() && text.contains("an interruption: 1"), "{text}{}", String::from_utf8_lossy(&output.stderr));
}

/// On a real disk that is full. Run it with ASSET_LEDGER_TEST_SMALL_DISK=<a folder on an empty disk of some hundred kilobytes>.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a small disk"]
fn a_real_full_disk_is_told() {
    let disk = PathBuf::from(std::env::var_os("ASSET_LEDGER_TEST_SMALL_DISK").expect("the folder of a small disk"));
    std::fs::write(disk.join("ballast"), vec![1u8; 16 << 10]).unwrap();
    full_then_not(&Ledger::new(&disk.join("ledger")), || std::fs::remove_file(disk.join("ballast")).unwrap());
}
