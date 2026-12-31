// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the Audio Definition Model, ADM (WardBeckSystems/WBSps.ca-Site-building-tools#179): the declaration of a mix
//! of six channels with two objects, through an EBUCore document and back.

use crate::tests::{check_schema, operator, values_of, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A bed of 5.1 and two objects, one with its place as angles and one as a place in the room.
fn declaration() -> Value {
    json!({"programme": {"name": "Evening concert", "language": "en"}, "sources": [
        {"name": "Hall", "audio": {"bed": {"pack": "AP_00010003", "tracks": [1, 2, 3, 4, 5, 6]}}, "dialogue": "music"},
        {"name": "Host", "audio": {"object": {"track": 7, "position": {"azimuth": -30.0, "elevation": 0.0}}}, "performer": {"name": "A. Person"}, "role": "host", "language": "fr", "dialogue": "commentary"},
        {"name": "Effects", "audio": {"object": {"track": 8, "position": {"right": 0.5, "front": 1.0}}}},
    ]})
}

/// The "done when" of the issue, as far as a document goes: "A multichannel mix exports ADM that validates". The file itself is
/// made and read back in `utils/audio-definition-model` and in `apps/catalogue`.
#[test]
fn a_multichannel_mix_exports_its_model_and_the_document_gives_it_back() {
    let folder = Folder::new("audio-definition-model");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    store.add(TAKE, "audio_definition_model", &declaration(), &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for expected in [
        "audioFormatExtendedName=\"Declared beds and objects\"", "audioProgrammeName=\"Evening concert\"", "audioContentName=\"Hall\"", "audioContentName=\"Host\"",
        "AP_00010003", "<ebucore:audioTrackUID UID=\"ATU_00000008\"",
    ] {
        assert!(document.contains(expected), "{expected} is not in\n{document}");
    }
    // The performer is personal data, and the tag of a role is of an edition that the schema does not know: neither leaves.
    assert!(!document.contains("A. Person") && !document.contains("host"), "{document}");

    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(imported.not_read, Vec::<String>::new());
    let mut expected = declaration();
    let host = expected["sources"][1].as_object_mut().unwrap();
    host.remove("performer");
    host.remove("role");
    assert_eq!(values_of(&asset, "audio_definition_model"), [expected]);
    // The document of the second asset is the same model again.
    let again = store.ebucore(EXPORT).unwrap();
    check_schema(&folder, &again);
    let model_of = |text: &str| text[text.find("<ebucore:audioFormatExtended").unwrap()..text.find("</ebucore:audioFormatExtended>").unwrap()].to_string();
    assert_eq!(model_of(&again), model_of(&document));
}

#[test]
fn a_model_of_another_maker_is_told_and_a_wrong_declaration_is_refused() {
    let folder = Folder::new("audio-definition-model-wrong");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    store.add(TAKE, "audio_definition_model", &declaration(), &operator()).unwrap();
    // The same model under another name: its identifiers do not say which track is which, so nothing is guessed.
    let foreign = store.ebucore(TAKE).unwrap().replace("Declared beds and objects", "Model of another program");
    let (imported, asset) = store.import_ebucore(EXPORT, &foreign, &operator()).unwrap();
    assert!(imported.not_read.iter().any(|told| told.contains("did not write the model")), "{:?}", imported.not_read);
    assert_eq!(values_of(&asset, "audio_definition_model"), Vec::<Value>::new());
    for (wrong, reason) in [
        (json!({"sources": [{"name": "Hall", "audio": {"bed": {"pack": "AP_00010003", "tracks": [1, 2]}}}]}), ""),
        (json!({"sources": [{"name": "Hall", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}}], "more": 1}), "unknown field"),
        (json!({"sources": [{"audio": {"object": {"track": 1}}}]}), "missing field"),
    ] {
        let told = store.add(EXPORT, "audio_definition_model", &wrong, &operator()).unwrap_err().to_string();
        assert!(told.contains(reason), "{told}");
    }
}
