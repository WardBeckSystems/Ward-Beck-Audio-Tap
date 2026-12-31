// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Local extension schemes: marked as local, in a namespace of their own, and refused when they are not complete.

use wbs_controlled_vocabularies::{ExtensionFault, LocalScheme, Search, Validity, Vocabularies};

const NAMESPACE: &str = "https://example.org/vocabularies/";

fn studio_roles() -> LocalScheme {
    LocalScheme::new("StudioRole", NAMESPACE, "Jobs the EBU does not list")
        .term("tape operator", &[("en", "Tape operator"), ("fr", "Opérateur de bande")])
        .retired_term("2", &[("en", "Patch runner")])
}

fn fault_of(scheme: LocalScheme) -> ExtensionFault {
    Vocabularies::new().add(scheme).expect_err("a fault")
}

#[test]
fn an_extension_term_is_found_and_is_marked_as_local() {
    let mut vocabularies = Vocabularies::new();
    vocabularies.add(studio_roles()).unwrap();
    let found = vocabularies.lookup("local:StudioRole", "tape operator").unwrap();
    assert!(found.is_local());
    assert_eq!(found.scheme.description(), Some("Jobs the EBU does not list"));
    assert_eq!(found.label("fr").text, "Opérateur de bande");
    assert_eq!(found.link(), "https://example.org/vocabularies/StudioRole#tape%20operator");
    assert!(vocabularies.resolve(&found.link()).unwrap().is_local());
    assert_eq!(vocabularies.validate("local:StudioRole", "2"), Validity::Retired);
    // without its mark it is not found, so nobody takes it for one of the EBU (European Broadcasting Union)
    assert_eq!(vocabularies.validate("StudioRole", "2"), Validity::UnknownScheme);
    let results = vocabularies.search(&Search::new("tape operator"));
    assert!(results.iter().any(|found| found.is_local()));
    assert!(vocabularies.schemes().filter(|scheme| scheme.is_local()).count() == 1);
}

#[test]
fn an_extension_with_the_name_of_an_ebu_scheme_does_not_hide_it() {
    let folder = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/schemes"));
    let mut vocabularies = Vocabularies::from_folder(folder).unwrap();
    vocabularies.add(LocalScheme::new("TestRoleCS", NAMESPACE, "Test").term("1", &[("en", "Ours")])).unwrap();
    assert!(!vocabularies.scheme("TestRoleCS").unwrap().is_local());
    assert_eq!(vocabularies.lookup("local:TestRoleCS", "1").unwrap().label("en").text, "Ours");
}

#[test]
fn an_extension_is_refused_when_it_is_not_complete() {
    let with = |namespace: &str| fault_of(LocalScheme::new("Name", namespace, "Test"));
    for namespace in ["", "example.org/", "https://", "https:///", "https://example.org", "https://example.org/a#/", "https://user@www.ebu.ch/", "ftp://example.org/"] {
        assert_eq!(with(namespace), ExtensionFault::Namespace, "{namespace}");
    }
    for namespace in ["https://www.ebu.ch/metadata/cs/", "http://EBU.ch/", "https://tech.ebu.ch:443/", "https://www.ebu.ch./"] {
        assert_eq!(with(namespace), ExtensionFault::NamespaceOfTheEbu, "{namespace}");
    }
    let scheme = || LocalScheme::new("Name", NAMESPACE, "Test");
    assert_eq!(fault_of(LocalScheme::new("two words", NAMESPACE, "Test")), ExtensionFault::Name);
    assert_eq!(fault_of(LocalScheme::new("Name", NAMESPACE, " ")), ExtensionFault::NoDescription);
    assert_eq!(fault_of(scheme().term(" ", &[("en", "A")])), ExtensionFault::NoIdentifier);
    assert_eq!(fault_of(scheme().term("1", &[])), ExtensionFault::NoLabel("1".into()));
    assert_eq!(fault_of(scheme().term("1", &[("en", " ")])), ExtensionFault::NoLabel("1".into()));
    for language in ["", "e", "en:x", "english language", "en-"] {
        assert_eq!(fault_of(scheme().term("1", &[(language, "A")])), ExtensionFault::Language("1".into()), "{language}");
    }
    let twice = scheme().term("1", &[("en", "A")]).term(" 1", &[("en", "B")]);
    assert_eq!(fault_of(twice), ExtensionFault::RepeatedIdentifier("1".into()));
    let mut vocabularies = Vocabularies::new();
    vocabularies.add(studio_roles()).unwrap();
    assert_eq!(vocabularies.add(studio_roles()), Err(ExtensionFault::NameTaken));
}

#[test]
fn an_extension_is_read_from_json() {
    let text = r#"{ "name": "StudioRole", "namespace": "https://example.org/vocabularies/", "description": "Test",
        "terms": [ { "identifier": "1", "labels": { "en": "Tape\toperator", "fr": "Opérateur" } },
                   { "identifier": "2", "labels": { "en": "Patch runner" }, "retired": true } ] }"#;
    let mut vocabularies = Vocabularies::new();
    vocabularies.add(LocalScheme::from_json(text).unwrap()).unwrap();
    // a tab in a label would split it in two; it is one space
    assert_eq!(vocabularies.lookup("local:StudioRole", "1").unwrap().label("en").text, "Tape operator");
    assert_eq!(vocabularies.validate("local:StudioRole", "2"), Validity::Retired);
    for wrong in ["", "[]", "{}", &text.replace("\"terms\"", "\"term\""), &text.replace("true", "1"), &text.replace("\"retired\"", "\"retierd\"")] {
        assert!(matches!(LocalScheme::from_json(wrong), Err(ExtensionFault::Form(_))), "{wrong}");
    }
}
