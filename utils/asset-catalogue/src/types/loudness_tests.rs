// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the loudness (WardBeckSystems/WBSps.ca-Site-building-tools#180).

use super::*;
use crate::tests::{check_schema, operator, sha256, write_wave, Folder, EXPORT, TAKE};

const AUDIO: &[u8] = &[9; 300];

/// Gives the part of a report that is read here. The values are those that `wbs-audio-profile` 26.12.30 gave for a tone
/// of 997 hertz at -23 decibels; the checksum is that of the test file.
fn profile() -> Value {
    json!({
        "tool": {"name": "wbs-audio-profile", "version": "26.12.30", "engine": 1},
        "standards": ["ITU-R BS.1770-4", "EBU Tech 3341", "EBU Tech 3342"],
        "audio_sha256": sha256(AUDIO),
        "file": {"container": "RIFF", "sample_rate": 48000, "channel_count": 2},
        "damage": [],
        "measures": {
            "clipped_runs": {"state": "measured", "value": 0.0, "unit": "count"},
            "integrated_loudness": {"state": "measured", "value": -23.002623, "unit": "LUFS"},
            "loudness_range": {"state": "measured", "value": 0.0, "unit": "LU"},
            "maximum_momentary": {"state": "measured", "value": -23.000984, "unit": "LUFS"},
            "maximum_short_term": {"state": "measured", "value": -23.002638, "unit": "LUFS"},
            "true_peak": {"state": "measured", "value": -22.991585, "unit": "dBTP"},
        },
        "judgement": {"target": "EBU R 128", "source": "EBU R 128 version 5 (2023)", "outcome": "pass", "limits": []},
    })
}

/// Makes a store with the take in its file.
fn store_with_take(folder: &Folder) -> Store {
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, AUDIO, &[]);
    let store = folder.store();
    store.register_file(&path).unwrap();
    store
}

fn loudness_of(asset: &Value) -> Value {
    let entries = asset["entries"]["loudness"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    entries[0]["value"].clone()
}

/// The "done when" of the issue.
#[test]
fn integrated_short_term_and_true_peak_export_with_the_asset() {
    let folder = Folder::new("loudness");
    let store = store_with_take(&folder);
    let asset = store.set_loudness(TAKE, &profile()).unwrap();
    assert_eq!(asset["entries"]["loudness"][0]["source"], json!({"kind": "measurement", "reference": "wbs-audio-profile 26.12.30"}));
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in [
        "audioFormatExtendedDefinition=\"Measured by wbs-audio-profile 26.12.30, engine 1\"",
        "<ebucore:loudnessMetadata loudnessMethod=\"ITU-R BS.1770-4, EBU Tech 3341, EBU Tech 3342\" loudnessRecType=\"EBU R 128\"><ebucore:integratedLoudness>-23.002623</ebucore:integratedLoudness><ebucore:loudnessRange>0</ebucore:loudnessRange>",
        "<ebucore:maxTruePeak>-22.991585</ebucore:maxTruePeak>",
        "<ebucore:maxShortTerm>-23.002638</ebucore:maxShortTerm>",
    ] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    assert_eq!(document.matches("<ebucore:format").count(), 1, "in the element of the technical format (#178)");
    // And back, into another asset.
    store.register_asset(EXPORT).unwrap();
    let edit = Edit::by_system(Source::of("import"));
    let (imported, copy) = store.import_ebucore(EXPORT, &document, &edit).unwrap();
    assert_eq!(loudness_of(&copy), loudness_of(&asset));
    assert!(!imported.not_read.iter().any(|reason| reason.contains("oudness")), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &edit).unwrap().0.added, 0);
}

#[test]
fn what_was_not_measured_is_not_zero_and_silence_is_minus_infinity() {
    let folder = Folder::new("loudness-states");
    let store = store_with_take(&folder);
    let mut report = profile();
    report["measures"]["integrated_loudness"] = json!({"state": "not_measured", "reason": "nobody declared the layout of the channels"});
    report["measures"]["true_peak"] = json!({"state": "minus_infinity", "unit": "dBTP"});
    report["measures"].as_object_mut().unwrap().remove("maximum_momentary");
    report["judgement"]["outcome"] = json!("warn");
    let asset = store.set_loudness(TAKE, &report).unwrap();
    let loudness = loudness_of(&asset);
    assert_eq!(loudness["integrated_loudness"], json!({"state": "not_measured", "reason": "nobody declared the layout of the channels"}));
    assert_eq!(loudness["loudness_range"], json!({"state": "measured", "value": 0.0, "unit": "LU"}));
    assert_eq!(loudness["maximum_momentary"]["state"], "not_measured");
    assert_eq!(loudness.get("recommendation"), None, "the file did not pass");
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(!document.contains("integratedLoudness") && !document.contains("maxMomentary") && !document.contains("loudnessRecType"), "{document}");
    assert!(document.contains("<ebucore:loudnessRange>0<") && document.contains("<ebucore:maxTruePeak>-INF<"), "{document}");
    let kept: Option<f64> = store.connection().query_row("SELECT value FROM loudness_reading WHERE measure = 'integrated_loudness'", [], |row| row.get(0)).unwrap();
    assert_eq!(kept, None);
}

#[test]
fn a_new_measurement_takes_the_place_of_the_old_one_and_the_same_one_changes_nothing() {
    let folder = Folder::new("loudness-again");
    let store = store_with_take(&folder);
    assert_eq!(store.set_loudness(TAKE, &profile()).unwrap()["revision"], 1);
    assert_eq!(store.set_loudness(TAKE, &profile()).unwrap()["revision"], 1);
    let mut newer = profile();
    newer["tool"]["engine"] = json!(2);
    let asset = store.set_loudness(TAKE, &newer).unwrap();
    assert_eq!((&asset["revision"], &loudness_of(&asset)["tool"]["engine"]), (&json!(2), &json!(2)));
}

#[test]
fn a_report_of_other_audio_a_wrong_one_and_a_person_are_refused() {
    let folder = Folder::new("loudness-refused");
    let store = store_with_take(&folder);
    let refused = |result: StoreResult<Value>, reason: &str| assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{reason}: {result:?}");
    let with = |change: &dyn Fn(&mut Value)| {
        let mut report = profile();
        change(&mut report);
        store.set_loudness(TAKE, &report)
    };
    refused(with(&|report| report["audio_sha256"] = json!(sha256(b"other"))), "other audio");
    refused(with(&|report| report["tool"] = json!(null)), "tool: ");
    refused(with(&|report| report["measures"]["true_peak"]["unit"] = json!("dBFS")), "true_peak is in dBTP, not in dBFS");
    refused(with(&|report| report["measures"]["loudness_range"] = json!({"state": "minus_infinity", "unit": "LU"})), "a difference");
    refused(with(&|report| report["measures"]["true_peak"] = json!({"state": "guessed"})), "true_peak: unknown variant");
    refused(with(&|report| report["standards"] = json!(["ITU-R BS.1770-4, EBU Tech 3341"])), "one name in each place");
    store.register_asset(EXPORT).unwrap();
    refused(store.set_loudness(EXPORT, &profile()), "no checksum");
    refused(store.add(TAKE, "loudness", &json!(Loudness::from_profile(&profile()).unwrap()), &operator()), "technical tier");
    assert!(store.asset(TAKE).unwrap()["entries"]["loudness"].as_array().unwrap().is_empty());
}

#[test]
fn the_loudness_in_the_model_of_another_program_is_read_and_what_it_has_more_is_told() {
    let folder = Folder::new("loudness-foreign");
    let store = store_with_take(&folder);
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore"><e:coreMetadata><e:format><e:audioFormatExtended>
        <e:audioProgramme audioProgrammeID="APR_1001"><e:audioContentIDRef>ACO_1001</e:audioContentIDRef><e:loudnessMetadata loudnessCorrectionType="file"><e:integratedLoudness>-24.5</e:integratedLoudness><e:maxTruePeak>NaN</e:maxTruePeak><e:dialogLoudness>-25</e:dialogLoudness></e:loudnessMetadata></e:audioProgramme>
        </e:audioFormatExtended></e:format></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &Edit::by_system(Source::of("import"))).unwrap();
    let loudness = loudness_of(&asset);
    assert_eq!((&loudness["integrated_loudness"]["value"], loudness.get("tool"), &loudness["standards"]), (&json!(-24.5), None, &json!([])));
    assert_eq!(loudness["true_peak"], json!({"state": "not_measured", "reason": NOT_IN_DOCUMENT}));
    for told in ["loudness: dialogLoudness", "loudness: loudnessCorrectionType", "loudness: maxTruePeak \"NaN\""] {
        assert!(imported.not_read.contains(&told.to_string()), "{told}: {imported:?}");
    }
}
