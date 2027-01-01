// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The reading of scheme files from a folder, on the made-up files of tests/schemes. They have the form of the files of
//! the EBU (European Broadcasting Union) and none of their terms; tests/ebu.rs reads the real ones when it is told where.

use std::path::Path;
use wbs_controlled_vocabularies::{Checked, LabelChoice, Search, Unknown, Validity, Vocabularies};

const GENRES: &str = "https://www.ebu.ch/metadata/cs/ebu_TestGenreCS.xml";

fn made_up() -> Vocabularies {
    Vocabularies::from_folder(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/schemes"))).unwrap()
}

fn remarks_of(vocabularies: &Vocabularies, file: &str) -> Vec<String> {
    vocabularies.remarks().iter().filter(|remark| remark.file == file).map(|remark| remark.text.clone()).collect()
}

#[test]
fn every_scheme_file_is_read_or_left_out_with_the_reason() {
    let vocabularies = made_up();
    let names: Vec<&str> = vocabularies.schemes().map(|scheme| scheme.name()).collect();
    assert_eq!(names, ["TestGenreCS", "TestRoleCS"]);
    assert!(vocabularies.folder().is_some_and(|folder| folder.ends_with("tests/schemes")));
    let left_out = |file: &str| remarks_of(&vocabularies, file).join("; ");
    assert!(left_out("ebu_TestEntityCS.xml").starts_with("left out: it is not read:"), "{}", left_out("ebu_TestEntityCS.xml"));
    assert!(left_out("ebu_TestNotXmlCS.xml").starts_with("left out: it is not read:"));
    assert_eq!(left_out("ebu_TestNoAddressCS.xml"), "left out: the scheme has no uri");
    assert_eq!(left_out("ebu_TestOtherRootCS.xml"), "left out: its root element is not ClassificationScheme");
    assert_eq!(left_out("TestWrongNameCS.xml"), "left out: its name is not ebu_<name>.xml");
    assert_eq!(left_out("README.txt"), "");
    assert!(Vocabularies::from_folder(Path::new("/no such folder")).unwrap_err().contains("/no such folder"));
}

#[test]
fn a_scheme_has_what_its_file_says() {
    let vocabularies = made_up();
    let genres = vocabularies.scheme("TestGenreCS").unwrap();
    assert_eq!((genres.address(), genres.version_date(), genres.licence_note(), genres.is_local()), (GENRES, Some("2026-12-31"), Some("by-sa/3.0"), false));
    let terms: Vec<(&str, usize)> = genres.terms().iter().map(|term| (term.identifier(), term.depth())).collect();
    assert_eq!(terms, [("1", 0), ("1.1", 1), ("1.1.1", 2), ("1.2", 1), ("2", 0), ("2.1", 1), ("2 2", 1)]);
    assert_eq!(vocabularies.scheme("TestRoleCS").unwrap().licence_note(), None);
    for name in ["testgenrecs", "ebu_TestGenreCS.xml", "urn:ebu:metadata-cs:TestGenreCS", GENRES, "http://www.ebu.ch/metadata/cs/ebu_TestGenreCS.xml"] {
        assert_eq!(vocabularies.scheme(name).expect(name).name(), "TestGenreCS");
    }
}

#[test]
fn every_term_is_found_by_its_identifier_and_by_its_link() {
    let vocabularies = made_up();
    for scheme in vocabularies.schemes() {
        for term in scheme.terms() {
            assert!(!term.identifier().is_empty() && term.labels().count() > 0 && term.labels().all(|label| !label.text.is_empty()));
            let found = vocabularies.lookup(scheme.name(), term.identifier()).expect("the term");
            assert_eq!(found.term.identifier(), term.identifier());
            assert_eq!(vocabularies.resolve(&found.link()).expect("the link").term.identifier(), term.identifier());
        }
    }
    let found = vocabularies.lookup("TestGenreCS", "2 2").unwrap();
    assert_eq!(found.link(), format!("{GENRES}#2%202"));
    // White space in a label is one space.
    assert_eq!(vocabularies.lookup("TestGenreCS", "1.1").unwrap().label("en").text, "Station announcement");
}

#[test]
fn a_term_that_is_a_link_and_a_label_is_checked_against_its_list() {
    let vocabularies = made_up();
    let check = |identifier: &str, label: Option<&str>| vocabularies.check(&format!("{GENRES}#{identifier}"), label);
    assert_eq!(check("2", Some("Music")), Checked::Listed);
    assert_eq!(check("2", Some("  musique ")), Checked::Listed);
    assert_eq!(check("2", None), Checked::Listed);
    assert_eq!(check("2", Some("Noise")), Checked::OtherLabel("Music".into()));
    assert_eq!(check("1.2", Some("Reading of the meter")), Checked::Retired);
    assert_eq!(check("9", Some("Music")), Checked::NotInList);
    assert_eq!(check("%", Some("Music")), Checked::NotInList);
    // One identifier on two terms: the label says which.
    let role = |label: &str| vocabularies.check("https://www.ebu.ch/metadata/cs/ebu_TestRoleCS.xml#10", Some(label));
    assert_eq!((role("Tape operator"), role("Disk operator"), role("Other")), (Checked::Retired, Checked::Listed, Checked::OtherLabel("Disk operator".into())));
    // A scheme that is not in the folder, and a link that names no term: nobody compared them with a list.
    for link in ["https://www.ebu.ch/metadata/cs/ebu_AbsentCS.xml#1", "https://terms.example/Music", "https://terms.example/list#Music", ""] {
        assert_eq!(vocabularies.check(link, Some("Music")), Checked::NotChecked, "{link}");
    }
    assert_eq!(Vocabularies::new().check(&format!("{GENRES}#2"), Some("Music")), Checked::NotChecked);
    assert_eq!(Checked::NotChecked.in_words(), "not checked against a list");
}

#[test]
fn what_the_real_files_have_is_stood_and_told() {
    let vocabularies = made_up();
    let labels = |identifier: &str| -> Vec<String> {
        let roles = vocabularies.scheme("TestRoleCS").unwrap();
        roles.terms_with_identifier(identifier).map(|term| term.label("en").text.to_owned()).collect()
    };
    // One identifier on two terms: both are listed, and a lookup gives the one that is not retired.
    assert_eq!(labels("10"), ["Tape operator", "Disk operator"]);
    assert_eq!(vocabularies.lookup("TestRoleCS", "10").unwrap().label("en").text, "Disk operator");
    assert_eq!(vocabularies.validate("TestRoleCS", "10"), Validity::Current);
    // A term that is there twice is kept once.
    assert_eq!(labels("20"), ["Patch runner"]);
    assert_eq!(labels("50"), ["Boom swinger"]);
    assert_eq!(labels("70"), ["Below nobody"]);
    assert_eq!(vocabularies.lookup("TestRoleCS", "80").unwrap_err(), Unknown::Term);
    let label = |identifier: &str, language: &str| {
        let label = vocabularies.lookup("TestRoleCS", identifier).unwrap().label(language);
        (label.text.to_owned(), label.language.map(str::to_owned), label.choice)
    };
    assert_eq!(label("30", "en"), ("NoLanguage".into(), None, LabelChoice::NoLanguage));
    assert_eq!(label("40", "en"), ("Tonmeisterin".into(), Some("de".into()), LabelChoice::First));
    // The French label has a lost character, so it is not taken, and the English one is given.
    assert_eq!(label("60", "fr"), ("Cable puller".into(), Some("en".into()), LabelChoice::English));
    assert_eq!(remarks_of(&vocabularies, "ebu_TestRoleCS.xml"), [
        "term 50: word processor formatting taken out of a label",
        "term 60: the label in language fr has a lost character, left out",
        "a term has no identifier",
        "term 80 has no label",
        "term 20 is there 2 times with the same label, kept once",
    ]);
    assert_eq!(remarks_of(&vocabularies, "ebu_TestGenreCS.xml"), Vec::<String>::new());
}

#[test]
fn retired_terms_a_missing_language_and_unknown_terms() {
    let vocabularies = made_up();
    assert_eq!(vocabularies.validate("TestGenreCS", "1.2"), Validity::Retired);
    assert_eq!(vocabularies.lookup("TestGenreCS", "1.2").unwrap().term.deprecated_on(), Some("2020-02-02"));
    let label = |language: &str| {
        let label = vocabularies.lookup("TestGenreCS", "2").unwrap().label(language);
        (label.text.to_owned(), label.choice)
    };
    assert_eq!((label("fr"), label("fr-CA"), label("ja")), (("Musique".into(), LabelChoice::Asked), ("Musique".into(), LabelChoice::SameLanguage), ("Music".into(), LabelChoice::English)));
    assert_eq!(vocabularies.lookup("TestGenreCS", "99").unwrap_err(), Unknown::Term);
    assert_eq!(vocabularies.lookup("NoSuchCS", "1").unwrap_err(), Unknown::Scheme);
    assert_eq!((vocabularies.validate("TestGenreCS", ""), vocabularies.validate("", "1")), (Validity::UnknownTerm, Validity::UnknownScheme));
    for link in ["", "#", GENRES, "https://example.org/ebu_TestGenreCS.xml#1", &format!("{GENRES}#%"), &format!("{GENRES}#%FF")] {
        assert!(vocabularies.resolve(link).is_none(), "{link}");
    }
}

#[test]
fn the_search_puts_the_best_label_first() {
    let vocabularies = made_up();
    let identifiers = |search: Search| -> Vec<String> { vocabularies.search(&search).iter().map(|found| found.term.identifier().to_owned()).collect() };
    assert_eq!(identifiers(Search::new("MUSIC").in_scheme("TestGenreCS")), ["2", "2 2", "2.1"]);
    assert_eq!(identifiers(Search::new("announcement")), ["1.1", "1.1.1"]);
    assert!(identifiers(Search::new("meter")).is_empty());
    assert_eq!(identifiers(Search::new("meter").with_retired()), ["1.2"]);
    assert_eq!(identifiers(Search::new("musique").in_language("fr")), ["2"]);
    assert!(identifiers(Search::new("musique").in_language("en")).is_empty());
    assert_eq!(vocabularies.search(&Search::new("a").limit(3)).len(), 3);
    assert!(vocabularies.search(&Search::new("  ")).is_empty() && vocabularies.search(&Search::new("music").in_scheme("NoSuchCS")).is_empty());
}
