// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the languages (WardBeckSystems/WBSps.ca-Site-building-tools#182).

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};
use crate::{Authority, Edit, Error, Source};
use serde_json::{json, Value};

/// The languages of a bilingual mix: two tracks of dialogue, a bus with described audio, and one of the whole recording.
fn all() -> Vec<Value> {
    vec![
        json!({"language": "en", "on": {"kind": "track", "name": "1"}, "purpose": {"label": "Main Original Language", "link": "https://www.ebu.ch/metadata/cs/ebu_LanguagePurposeCodeCS.xml#1.1"}}),
        json!({"language": "fr-CA", "on": {"kind": "track", "name": "2"}, "purpose": {"label": "Dubbed Dialogue"}, "note": "second voice\nfrom bar 12"}),
        json!({"language": "en", "on": {"kind": "bus", "name": "Programme \"B\""}, "purpose": {"label": "Audio description"}}),
        json!({"language": "oji", "on": {"kind": "recording"}, "note": "a greeting: at the start"}),
    ]
}

/// The "done when" of the issue.
#[test]
fn a_bilingual_mix_declares_the_language_of_each_track() {
    let folder = Folder::new("languages");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    for language in all() {
        store.add(TAKE, "languages", &language, &operator()).unwrap();
    }
    assert_eq!(values_of(&store.asset(TAKE).unwrap(), "languages"), all());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in ["note=\"track: 1\"><dc:language>en</dc:language>", "note=\"track: 2&#10;second voice&#10;from bar 12\"><dc:language>fr-CA</dc:language>", "<ebucore:language typeLabel=\"Audio description\" note=\"bus: Programme &quot;B&quot;\">"] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "languages"), all());
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &operator()).unwrap().0.added, 0);
    assert_eq!(found(&store, "dubbed").len(), 2);
}

#[test]
fn only_a_person_sets_a_language() {
    let folder = Folder::new("languages-person");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let edit = |authority: Authority, kind: &str| Edit { source: Source::of(kind), authority, revision: None };
    let machines = [edit(Authority::System, "measurement"), edit(Authority::System, "operator"), edit(Authority::Operator, "measurement"), edit(Authority::Operator, "file")];
    for machine in &machines {
        let result = store.add(TAKE, "languages", &all()[0], machine);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains("only a person")), "{machine:?}: {result:?}");
    }
    let asset = store.add(TAKE, "languages", &all()[0], &operator()).unwrap();
    let entry = asset["entries"]["languages"][0]["entry_id"].as_i64().unwrap();
    for machine in &machines {
        assert!(store.change(TAKE, entry, &all()[1], machine).is_err() && store.remove(TAKE, entry, machine).is_err(), "{machine:?}");
    }
    // A document that a part of the Tap reads gives everything but the languages, and that is told.
    let document = store.ebucore(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &machines[0]).unwrap();
    assert!(values_of(&asset, "languages").is_empty() && imported.not_read.iter().any(|told| told.contains("only a person")), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &edit(Authority::Operator, "import")).unwrap().0.added, 1);
}

#[test]
fn a_language_of_another_program_is_of_the_whole_recording() {
    let folder = Folder::new("languages-other");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:language note="tracks 1 and 2"><dc:language>de</dc:language></e:language><e:language/><e:language><dc:language>German</dc:language></e:language></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "languages"), [json!({"language": "de", "on": {"kind": "recording"}, "note": "tracks 1 and 2"})]);
    let told = imported.not_read.join("\n");
    assert!(told.contains("with no code") && told.contains("ISO 639"), "{told}");
}

#[test]
fn a_wrong_language_is_refused_with_its_reason() {
    let track = json!({"kind": "track", "name": "1"});
    for (language, reason) in [
        (json!({"language": "en"}), "missing field"),
        (json!({"on": track}), "missing field"),
        (json!({"language": "", "on": track}), "not a language tag"),
        (json!({"language": "english", "on": track}), "ISO 639"),
        (json!({"language": "und", "on": track}), "left out"),
        (json!({"language": "en", "on": {"kind": "track"}}), "needs its name or its number"),
        (json!({"language": "en", "on": {"kind": "bus", "name": ""}}), "is empty"),
        (json!({"language": "en", "on": {"kind": "bus", "name": "A\nB"}}), "line break"),
        (json!({"language": "en", "on": {"kind": "recording", "name": "A"}}), "no name"),
        (json!({"language": "en", "on": {"kind": "channel", "name": "1"}}), "unknown variant"),
        (json!({"language": "en", "on": track, "purpose": {}}), "needs a label or a link"),
        (json!({"language": "en", "on": track, "note": " "}), "is empty"),
    ] {
        let result = (crate::DataType::of::<Language>().check)(&language);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{language}: {result:?}");
    }
}
