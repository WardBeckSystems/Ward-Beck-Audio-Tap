// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The map of the groups: the words, the places of the channels, the written form, and hostile text.

use serde_json::{json, Value};
use wbs_audio_groups::{AudioGroups, Content, Group, Layout, Refusal, MOST_TEXT};

/// A record of version 1 as it was first written. This file never changes: each later version must read it.
const FIRST_VERSION: &str = include_str!("records/version-1.json");

fn read_with(change: impl FnOnce(&mut Value)) -> Result<AudioGroups, String> {
    let mut record: Value = serde_json::from_str(FIRST_VERSION).unwrap();
    change(&mut record);
    AudioGroups::read(&record.to_string()).map_err(|refusal| refusal.to_string())
}

fn content(word: &str) -> Content {
    Content::try_from(word.to_string()).unwrap()
}

fn layout(word: &str) -> Layout {
    Layout::try_from(word.to_string()).unwrap()
}

/// Makes groups of music from layouts and first channels; the note of each is its place.
fn placed(channel_count: u16, places: &[(&str, u16)]) -> Result<AudioGroups, String> {
    let groups = places.iter().enumerate().map(|(index, (word, first_channel))| Group { note: Some(index.to_string()), ..Group::new(Content::Music, layout(word), *first_channel) });
    let map = AudioGroups::new(channel_count, groups.collect());
    map.check().map(|()| map).map_err(|refusal| refusal.to_string())
}

#[test]
fn a_record_of_version_1_is_read_and_written_the_same() {
    let map = AudioGroups::read(FIRST_VERSION).unwrap();
    assert_eq!(map.groups.iter().map(Group::short_name).collect::<Vec<_>>(), ["PRM.51.en-CA", "PRM.ST.en-CA", "DV.ST.en-CA", "VI.M.fr-CA", "x-EFX2.M", "MOS.U04"]);
    assert_eq!(map.channel_order().unwrap(), "SMPTE2110.(51,ST,ST,M,M,U04)");
    assert_eq!(map.write().unwrap(), FIRST_VERSION);
}

#[test]
fn every_word_is_written_as_it_is_read() {
    for word in ["PRM", "DV", "VI", "SAP", "HI", "DX", "MX", "FX", "FFX", "ME", "VO", "PNAR", "LCM", "MOS", "x-a", "x-AB12"] {
        assert_eq!(content(word).to_string(), word);
    }
    for (word, count) in [("M", Some(1)), ("DM", Some(2)), ("ST", Some(2)), ("LtRt", Some(2)), ("51", Some(6)), ("71", Some(8)), ("222", Some(24)), ("U01", Some(1)), ("U64", Some(64)), ("514", Some(10)), ("714", Some(12)), ("IAB", None), ("ADSS", Some(2))] {
        assert_eq!((layout(word).to_string().as_str(), layout(word).channel_count()), (word, count));
    }
    for word in ["", "prm", "PRM ", "main", "DME", "x-", "x-12345", "x-é", "X-AB", "x-a.b"] {
        assert!(Content::try_from(word.to_string()).is_err(), "{word}");
    }
    for word in ["", "5.1", "st", "U00", "U65", "U1", "U001", "U+1", "Ué", "SGRP"] {
        assert!(Layout::try_from(word.to_string()).is_err(), "{word}");
    }
}

#[test]
fn channels_that_overlap_are_refused_with_the_channel_and_both_groups() {
    assert!(placed(8, &[("51", 1), ("ST", 7)]).is_ok());
    let refused = placed(8, &[("51", 1), ("ST", 6)]).unwrap_err();
    assert!(refused.contains("group 2 (MX.ST): channel 6 is in group 1 (MX.51) too"), "{refused}");
    assert!(placed(8, &[("ST", 1), ("71", 1)]).unwrap_err().contains("channel 1 is in group 1"));
}

#[test]
fn channels_that_are_missing_are_refused() {
    assert!(placed(8, &[("51", 1)]).unwrap_err().contains("no group has channel 7, 8;"));
    assert!(placed(8, &[("51", 3)]).unwrap_err().contains("no group has channel 1, 2;"));
    assert!(placed(2, &[]).unwrap_err().contains("no group has channel 1, 2;"));
    let refused = placed(8, &[("ST", 1), ("71", 3)]).unwrap_err();
    assert!(refused.contains("it has channels 3 … 10, and the flow has 8"), "{refused}");
}

#[test]
fn a_flow_has_1_to_16_channels() {
    assert!(placed(16, &[("71", 1), ("71", 9)]).is_ok());
    assert!(placed(16, &(1..=16).map(|channel| ("M", channel)).collect::<Vec<_>>()).is_ok());
    assert!(placed(1, &[("M", 1)]).is_ok());
    for count in [0, 17, u16::MAX] {
        assert!(placed(count, &[("M", 1)]).unwrap_err().contains("1 … 16"));
    }
    assert!(placed(16, &[("222", 1)]).unwrap_err().contains("1 … 24, and the flow has 16"));
    assert!(placed(16, &[("M", u16::MAX)]).unwrap_err().contains("65535"));
    assert!(placed(16, &[("M", 0)]).unwrap_err().contains("the first channel is 1"));
}

#[test]
fn the_number_of_channels_fits_the_layout() {
    assert!(read_with(|record| record["groups"][0]["channel_count"] = json!(8)).unwrap_err().contains("the layout 51 has 6 channels, not 8"));
    // The coded signal of immersive sound does not say its number of channels.
    let map = AudioGroups::new(4, vec![Group { channel_count: 4, ..Group::new(Content::Primary, layout("IAB"), 1) }]);
    assert_eq!(map.channel_order().unwrap(), "SMPTE2110.(U04)");
    assert!(AudioGroups::new(4, vec![Group { channel_count: 0, ..Group::new(Content::Primary, layout("IAB"), 1) }]).check().is_err());
}

#[test]
fn the_channel_order_follows_the_channels_and_not_the_list() {
    assert_eq!(placed(16, &[("514", 7), ("51", 1)]).unwrap().channel_order().unwrap(), "SMPTE2110.(51,U10)");
    assert_eq!(placed(4, &[("LtRt", 3), ("DM", 1)]).unwrap().channel_order().unwrap(), "SMPTE2110.(DM,LtRt)");
}

#[test]
fn the_language_is_a_tag_and_is_said_where_there_are_words() {
    for word in ["DV", "VI", "SAP", "HI", "DX", "VO", "PNAR", "LCM"] {
        let mut map = AudioGroups::new(2, vec![Group::new(content(word), Layout::Stereo, 1)]);
        assert!(map.check().unwrap_err().to_string().contains("no language"), "{word}");
        map.groups[0].language = Some("und".into());
        assert!(map.check().is_ok());
    }
    for (language, right) in [("en", true), ("zh-Hant-TW", true), ("es-419", true), ("", false), ("e", false), ("en_CA", false), ("en-", false), ("-CA", false), ("en-CA.x", false), ("english language", false), ("fr-québec", false), ("en-abcdefghi", false)] {
        assert_eq!(read_with(|record| record["groups"][0]["language"] = json!(language)).is_ok(), right, "{language}");
    }
    assert!(read_with(|record| record["groups"][0]["language"] = json!(format!("en{}", "-a".repeat(40)))).is_err());
}

#[test]
fn the_use_is_one_that_the_standard_has_for_the_content() {
    // SMPTE (Society of Motion Picture and Television Engineers) ST 377-41:2023, table 4, for the words that are here.
    for (words, uses) in [("PRM SAP MOS", "FCMP SMPL"), ("HI DV", "FCMP"), ("DX MX FX FFX ME", "ICMP SMPL"), ("PNAR LCM VO VI", "SING"), ("x-A", "FCMP ICMP SMPL SING")] {
        for word in words.split(' ') {
            for usage in ["FCMP", "ICMP", "SMPL", "SING"] {
                let map = json!({"schema": "wbs-audio-groups/1", "channel_count": 1, "groups": [{"content": word, "layout": "M", "language": "en", "use": usage, "first_channel": 1, "channel_count": 1}]});
                assert_eq!(AudioGroups::read(&map.to_string()).is_ok(), uses.contains(usage), "{word} {usage}");
            }
        }
    }
}

#[test]
fn two_equal_groups_need_a_note() {
    let equal = |record: &mut Value| record["groups"][1] = json!({"content": "DV", "layout": "ST", "language": "EN-ca", "first_channel": 7, "channel_count": 2});
    assert!(read_with(equal).unwrap_err().contains("another group has the same name"));
    assert!(read_with(|record| { equal(record); record["groups"][1]["note"] = json!("second voice") }).is_ok());
    assert!(read_with(|record| { equal(record); record["groups"][1]["note"] = json!(" ") }).is_err());
}

#[test]
fn the_purpose_in_a_transport_stream() {
    // European standard 300 468, version 1.17.1, table J.3.
    let purpose = |word| content(word).stream_purpose().map(|purpose| (purpose.audio_types, purpose.mix_type, purpose.editorial_classification));
    assert_eq!(purpose("PRM"), Some((&[0, 1][..], 1, 0)));
    assert_eq!(purpose("DV"), Some((&[0, 1, 3][..], 1, 1)));
    assert_eq!(purpose("VI"), Some((&[3][..], 0, 1)));
    assert_eq!(purpose("HI"), Some((&[2][..], 1, 2)));
    assert_eq!(purpose("ME"), None);
}

#[test]
fn a_newer_version_is_refused_with_that_reason() {
    for version in [2, 40] {
        let text = format!(r#"{{"schema": "wbs-audio-groups/{version}", "groups": "in another form"}}"#);
        assert_eq!(AudioGroups::read(&text).unwrap_err(), Refusal::NewerRecord { version, known: 1 });
    }
    for schema in [json!("wbs-audio-groups/0"), json!("wbs-audio-groups"), json!("wbs-cue-markers/1"), json!(1), Value::Null] {
        assert!(read_with(|record| record["schema"] = schema.clone()).unwrap_err().contains("not a record"), "{schema}");
    }
}

#[test]
fn unknown_fields_are_kept_at_each_level() {
    let map = read_with(|record| {
        record["later"] = json!([1, {"deep": 0.1}]);
        record["groups"][3]["later"] = json!(null);
    });
    let map = map.unwrap();
    let text = map.write().unwrap();
    assert_eq!(text.matches("\"later\"").count(), 2);
    assert_eq!(AudioGroups::read(&text).unwrap(), map);
}

#[test]
fn hostile_and_very_long_text_never_stops_the_program() {
    let with_field = |field: &str| FIRST_VERSION.replacen('{', &format!("{{{field},"), 1);
    for text in [String::new(), "null".into(), "[]".into(), "{}".into(), "[".repeat(MOST_TEXT), with_field(r#""channel_count": 16"#), " ".repeat(MOST_TEXT + 1)] {
        assert!(AudioGroups::read(&text).unwrap_err().to_string().len() < 2000, "a short reason");
    }
    let long = "é".repeat(MOST_TEXT / 4);
    for field in ["content", "layout", "language", "use", "first_channel"] {
        assert!(read_with(|record| record["groups"][0][field] = json!(long)).unwrap_err().len() < 2000, "{field}");
    }
    // Many groups: the first one that has no channel left is refused.
    let many = AudioGroups::new(16, vec![Group::new(Content::Music, Layout::Mono, 1); 1_000_000]);
    assert!(many.check().unwrap_err().to_string().contains("group 2"));
    for at in 0..FIRST_VERSION.len() {
        assert!(AudioGroups::read(&FIRST_VERSION[..at]).is_err() || at + 1 == FIRST_VERSION.len());
        for byte in *b"0-9\"}],U" {
            let mut bytes = FIRST_VERSION.as_bytes().to_vec();
            bytes[at] = byte;
            if let Ok(map) = AudioGroups::read(&String::from_utf8(bytes).unwrap()) {
                map.write().unwrap();
                map.channel_order().unwrap();
            }
        }
    }
}

#[test]
fn what_is_built_in_code_is_checked_before_it_is_written() {
    // A private word that could not be read again.
    let map = AudioGroups::new(1, vec![Group::new(Content::Private("too long".into()), Layout::Mono, 1)]);
    assert!(map.write().unwrap_err().to_string().contains("is not a content"));
    let map = AudioGroups::new(1, vec![Group::new(Content::Music, Layout::Undefined(0), 1)]);
    assert!(map.write().unwrap_err().to_string().contains("is not a layout"));
    let mut map = AudioGroups::read(FIRST_VERSION).unwrap();
    map.groups[0].other.insert("note".into(), json!("a known field"));
    assert!(map.write().is_err());
}
