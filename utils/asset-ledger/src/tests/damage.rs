// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Lines that somebody or something changed.

use super::*;

/// Writes the lines of a ledger with 9 entries after `change`, and gives what the check says.
fn after(name: &str, change: impl FnOnce(&mut Vec<String>)) -> (Folder, Ledger, Verification) {
    let folder = Folder::new(name);
    let ledger = Ledger::new(&folder.path("ledger"));
    let mut lines: Vec<String> = filled(&ledger, 9).lines().map(str::to_string).collect();
    change(&mut lines);
    std::fs::write(segment(&ledger, 1), lines.join("\n") + "\n").unwrap();
    let verification = ledger.chain.verify(&[]).unwrap();
    (folder, ledger, verification)
}

#[test]
fn a_changed_line_is_found_wherever_it_is() {
    for position in 0..9 {
        let (_folder, _, verification) = after("changed", |lines| lines[position] = lines[position].replace("\"made\"", "\"moved\""));
        assert_eq!(kinds(&verification), [ProblemKind::Altered], "{verification:?}");
        assert_eq!((verification.problems[0].line, verification.entries), (Some(position as u64 + 1), 8));
    }
}

#[test]
fn a_changed_line_with_a_new_hash_breaks_the_link_after_it() {
    let (_folder, _, verification) = after("new-hash", |lines| {
        let hashed = lines[4].split(",\"hash\":").next().unwrap().replace("\"made\"", "\"moved\"");
        lines[4] = format!("{hashed},\"hash\":\"{}\"}}", line::hash_of(hashed.as_bytes()));
    });
    assert_eq!(kinds(&verification), [ProblemKind::BrokenLink]);
    assert_eq!(verification.problems[0].line, Some(6));
}

#[test]
fn a_removed_line_is_found() {
    for position in 0..8 {
        let (_folder, _, verification) = after("removed", |lines| drop(lines.remove(position)));
        assert_eq!(kinds(&verification), [ProblemKind::Removed], "{verification:?}");
        assert!(verification.problems[0].message.contains(&format!("{} to {}", position + 1, position + 1)));
    }
    // The last line is the one that only a note can find.
    let folder = Folder::new("removed-last");
    let ledger = Ledger::new(&folder.path("ledger"));
    let text = filled(&ledger, 9);
    let head = ledger.chain.head().unwrap().unwrap();
    let shorter: Vec<&str> = text.lines().take(8).collect();
    std::fs::write(segment(&ledger, 1), shorter.join("\n") + "\n").unwrap();
    assert!(ledger.chain.verify(&[]).unwrap().intact);
    assert_eq!(kinds(&ledger.chain.verify(&[head]).unwrap()), [ProblemKind::NotedMissing]);
}

#[test]
fn swapped_lines_are_found() {
    for position in 0..8 {
        let (_folder, _, verification) = after("swapped", |lines| lines.swap(position, position + 1));
        assert!(!verification.intact && kinds(&verification).contains(&ProblemKind::OutOfPlace), "{verification:?}");
    }
}

#[test]
fn an_added_line_is_found() {
    // Text, a line that stands there already, and a line with a good hash that names the right line before it.
    let (_folder, _, verification) = after("added-text", |lines| lines.insert(4, "{\"entry\":{}}".into()));
    assert_eq!((kinds(&verification), verification.problems[0].line), (vec![ProblemKind::Altered], Some(5)));
    let (_folder, _, verification) = after("added-empty", |lines| lines.insert(4, String::new()));
    assert_eq!(kinds(&verification), [ProblemKind::Altered]);
    let (_folder, _, verification) = after("added-again", |lines| lines.insert(4, lines[2].clone()));
    assert_eq!(kinds(&verification), [ProblemKind::OutOfPlace]);
    let (_folder, _, verification) = after("added-forged", |lines| {
        let hashed = lines[4].split(",\"hash\":").next().unwrap().replace("\"made\"", "\"moved\"");
        lines.insert(4, format!("{hashed},\"hash\":\"{}\"}}", line::hash_of(hashed.as_bytes())));
    });
    assert_eq!((kinds(&verification), verification.problems[0].line), (vec![ProblemKind::OutOfPlace], Some(6)));
}

#[test]
fn one_changed_bit_anywhere_is_found() {
    let folder = Folder::new("bits");
    let ledger = Ledger::new(&folder.path("ledger"));
    let good = filled(&ledger, 3).into_bytes();
    for position in 0..good.len() {
        let mut bytes = good.clone();
        bytes[position] ^= 1;
        std::fs::write(segment(&ledger, 1), &bytes).unwrap();
        let verification = ledger.chain.verify(&[]).unwrap();
        // At the very end a change can look like a write that was cut short. It is told, as that.
        assert!(!verification.intact || verification.unfinished_bytes > 0, "byte {position}");
        assert!(verification.entries < 3, "byte {position}");
    }
}

#[test]
fn entries_after_a_damaged_end_go_on_and_the_damage_stays_told() {
    let (_folder, ledger, _) = after("damaged-end", |lines| lines[8] = lines[8].replace("\"made\"", "\"moved\""));
    ledger.record(&entry(20)).unwrap();
    ledger.record(&entry(21)).unwrap();
    let verification = ledger.chain.verify(&[]).unwrap();
    assert_eq!((kinds(&verification), verification.entries), (vec![ProblemKind::Altered], 10));
}
