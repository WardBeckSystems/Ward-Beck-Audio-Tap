// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The real schemes of the EBU (European Broadcasting Union). They are not in this repository, so this test is ignored
//! and needs the folder:
//!
//! ```sh
//! WBS_EBU_SCHEMES=<clone of https://github.com/ebu/ebu_cs>/metadata/cs cargo test -p wbs-controlled-vocabularies -- --ignored
//! ```
//!
//! The numbers are those of the commit 18184979 of that repository. A newer commit can have others: then look at what
//! changed, and change the numbers.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use wbs_controlled_vocabularies::{Checked, LabelChoice, Search, Validity, Vocabularies};

#[test]
#[ignore = "needs WBS_EBU_SCHEMES, the folder metadata/cs of a clone of ebu_cs"]
fn the_real_schemes_of_the_ebu_are_read() {
    let folder = PathBuf::from(std::env::var_os("WBS_EBU_SCHEMES").expect("WBS_EBU_SCHEMES names the folder"));
    let start = Instant::now();
    let vocabularies = Vocabularies::from_folder(&folder).unwrap();
    let reading = start.elapsed();
    let terms: usize = vocabularies.schemes().map(|scheme| scheme.terms().len()).sum();
    let retired = vocabularies.schemes().flat_map(|scheme| scheme.terms()).filter(|term| term.is_retired()).count();
    let with_note = |start: &str| vocabularies.schemes().filter(|scheme| scheme.licence_note().is_some_and(|note| note.starts_with(start))).count();
    println!("{} schemes, {terms} terms, {retired} retired, {} remarks, read in {reading:?}", vocabularies.schemes().count(), vocabularies.remarks().len());
    println!("licence remarks: {} by-sa, {} by-nc-sa, {} none", with_note("by-sa/"), with_note("by-nc-sa/"), vocabularies.schemes().filter(|scheme| scheme.licence_note().is_none()).count());
    assert_eq!((vocabularies.schemes().count(), terms, retired), (82, 10_468, 86));
    assert_eq!((with_note("by-sa/"), with_note("by-nc-sa/")), (43, 32));
    let empty: Vec<_> = vocabularies.schemes().filter(|scheme| scheme.terms().is_empty()).map(|scheme| scheme.name()).collect();
    assert_eq!(empty, ["ReferenceAttributeListTemplateCS"]);

    // Every term by its identifier and by its link.
    let start = Instant::now();
    for scheme in vocabularies.schemes() {
        for term in scheme.terms() {
            let found = vocabularies.lookup(scheme.name(), term.identifier()).expect("the term");
            assert_eq!(found.term.identifier(), term.identifier());
            assert!(vocabularies.resolve(&found.link()).is_some(), "{}", found.link());
        }
    }
    let each = start.elapsed() / terms as u32;
    assert!(each < Duration::from_micros(200), "{each:?}");

    // A genre, as the catalogue checks it (WardBeckSystems/WBSps.ca-Site-building-tools#177).
    let genre = vocabularies.lookup("ContentGenreCS", "3.1.1").unwrap();
    assert_eq!((genre.label("en").text, genre.link().as_str()), ("News / Pure information", "https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#3.1.1"));
    assert_eq!(vocabularies.check(&genre.link(), Some("News / Pure information")), Checked::Listed);
    assert_eq!(vocabularies.check(&genre.link(), Some("Sport")), Checked::OtherLabel("News / Pure information".into()));
    assert_eq!(vocabularies.check("https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#99.99", None), Checked::NotInList);
    assert_eq!(vocabularies.validate("ContentGenreCS", "3.2.6.6"), Validity::Retired);

    // What upstream leaves open.
    let labels = |scheme: &str, identifier: &str| -> Vec<String> {
        vocabularies.scheme(scheme).unwrap().terms_with_identifier(identifier).map(|term| term.label("en").text.to_owned()).collect()
    };
    assert_eq!(labels("AudioCompressionCodeCS", "21"), ["DSD", "DST"]);
    assert_eq!(labels("RoleCodeCS", "20.21"), ["Segment Director", "Production Assistant"]);
    assert_eq!(labels("Iso4217CurrencyCodeCS", "EUR"), ["Euro"]);
    let french = vocabularies.lookup("Iso3166CountryCodeCS", "GF").unwrap().label("fr");
    assert_eq!((french.text, french.choice), ("FRENCH GUIANA", LabelChoice::English));
    assert_eq!(vocabularies.lookup("Iso639_2LanguageCodeCS", "alb/sqi").unwrap().label("fr-CA").text, "albanais");

    let start = Instant::now();
    let found = vocabularies.search(&Search::new("DAILY news").in_scheme("ContentGenreCS"));
    assert_eq!(found.iter().map(|found| found.term.identifier()).collect::<Vec<_>>(), ["3.1.1.1"]);
    assert!(!vocabularies.search(&Search::new("music")).is_empty());
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
}
