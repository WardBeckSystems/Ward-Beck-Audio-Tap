// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the technical format (WardBeckSystems/WBSps.ca-Site-building-tools#178).

use super::*;
use crate::tests::{check_schema, operator, sha256, write_wave, Folder, EXPORT, TAKE};
use crate::{Edit, Source, Store};
use serde_json::{json, Value};
use std::path::Path;

/// One hour after midnight, in samples at 48 kHz (kilohertz).
const ONE_HOUR: u64 = 48_000 * 3600;

/// Gives a chunk `fmt ` of 16 bytes.
fn format_chunk(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let frame_size = channels * bits.div_ceil(8);
    let mut chunk = Vec::new();
    for part in [&tag.to_le_bytes()[..], &channels.to_le_bytes(), &rate.to_le_bytes(), &(rate * u32::from(frame_size)).to_le_bytes(), &frame_size.to_le_bytes(), &bits.to_le_bytes()] {
        chunk.extend_from_slice(part);
    }
    chunk
}

/// Gives an extensible chunk `fmt `.
fn extensible_chunk(tag: u8, channels: u16, bits: u16, valid_bits: u16, channel_mask: u32) -> Vec<u8> {
    let mut chunk = format_chunk(0xFFFE, channels, 48_000, bits);
    chunk.extend_from_slice(&[22, 0]);
    chunk.extend_from_slice(&valid_bits.to_le_bytes());
    chunk.extend_from_slice(&channel_mask.to_le_bytes());
    chunk.extend_from_slice(&[tag, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    chunk
}

/// Writes a Broadcast WAVE file: one hour after midnight, version 2 of the chunk `bext`.
fn write_broadcast_wave(path: &Path, format: &[u8], audio: &[u8]) {
    let mut bext = vec![0u8; 602];
    bext[..13].copy_from_slice(b"Winter & snow");
    bext[320..338].copy_from_slice(b"2026-12-3001:00:00");
    bext[338..346].copy_from_slice(&ONE_HOUR.to_le_bytes());
    bext[346] = 2;
    let ixml = format!("<?xml version=\"1.0\"?><BWFXML><FILE_UID>{TAKE}</FILE_UID><WARD_BECK><AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK></BWFXML>", sha256(audio));
    let mut body = b"WAVE".to_vec();
    for (name, content) in [(b"bext", &bext[..]), (b"fmt ", format), (b"iXML", ixml.as_bytes()), (b"data", audio)] {
        body.extend_from_slice(name);
        body.extend((content.len() as u32).to_le_bytes());
        body.extend_from_slice(content);
        body.extend(vec![0; content.len() % 2]);
    }
    std::fs::write(path, [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()).unwrap();
}

/// Gives the one format of the asset.
fn format_of(asset: &Value) -> Value {
    let entries = asset["entries"]["formats"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    entries[0]["value"].clone()
}

/// Gives what the program in `MEDIAINFO` reads in the file: the tracks General and Audio. None: it is not set.
fn media_information(path: &Path) -> Option<[Value; 2]> {
    let output = std::process::Command::new(std::env::var_os("MEDIAINFO")?).arg("--Output=JSON").arg(path).output().unwrap();
    let reading: Value = serde_json::from_slice(&output.stdout).unwrap();
    Some(["General", "Audio"].map(|kind| reading["media"]["track"].as_array().unwrap().iter().find(|track| track["@type"] == kind).unwrap().clone()))
}

/// Writes a take with sizes of 64 bits. Its audio is `length` bytes of a hole, which takes no room on the disk, and `said` is the
/// size of the audio in the chunk `ds64`.
fn write_long_take(path: &Path, length: u64, said: u64) {
    let format = extensible_chunk(1, 64, 24, 24, 0);
    write_broadcast_wave(path, &format, &[]);
    let short = std::fs::read(path).unwrap();
    let sizes = [&b"ds64\x1C\0\0\0"[..], &(short.len() as u64 + 28 + length).to_le_bytes(), &said.to_le_bytes(), &[0; 12]].concat();
    let start = [b"RF64\xFF\xFF\xFF\xFFWAVE", &sizes[..], &short[12..short.len() - 4], &[0xFF; 4]].concat();
    std::fs::write(path, &start).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_len(start.len() as u64 + length).unwrap();
}

/// A take of SPROCKETS above 4 gigabytes: its duration and its size are known. A wrong size in `ds64` gives no duration.
#[test]
fn a_take_above_4_gigabytes_has_its_duration() {
    let folder = Folder::new("formats-long");
    let path = folder.0.join("take.wav");
    let frame_size = 64 * 3;
    let frames = (5 << 30) / frame_size;
    let length = frames * frame_size;
    write_long_take(&path, length, length);
    let format = format_of(&folder.store().register_file(&path).unwrap());
    assert_eq!(format["duration"]["units"], json!(frames));
    assert_eq!(format["file_size"], json!(path.metadata().unwrap().len()));
    for said in [0, length - frame_size, length + 2, u64::MAX] {
        write_long_take(&path, length, said);
        let folder = Folder::new("formats-long-wrong");
        let format = format_of(&folder.store().register_file(&path).unwrap());
        assert_eq!((&format["duration"], &format["audio"]["channels"].is_i64()), (&Value::Null, &true), "{said}");
    }
}

/// One rule for all that a file gives: its format (`from_file`) and its source (`from_source`).
#[test]
fn a_new_asset_is_at_revision_0_with_what_its_file_gives_and_a_known_one_goes_up_by_one() {
    let folder = Folder::new("formats-revision");
    let path = folder.0.join("export.wav");
    crate::tests::write_wave(&path, EXPORT, Some("export"), &[1; 30], &[]);
    let has_both = |asset: &Value| asset["entries"]["formats"].as_array().unwrap().len() == 1 && !asset["entries"]["relations"].as_array().unwrap().is_empty();
    let new = folder.store().register_file(&path).unwrap();
    assert!(new["revision"] == 0 && has_both(&new), "{new}");
    let other = Folder::new("formats-revision-known");
    let store = other.store();
    store.register_asset(EXPORT).unwrap();
    for _ in 0..2 {
        let known = store.register_file(&path).unwrap();
        assert!(known["revision"] == 1 && has_both(&known), "{known}");
    }
}

/// The "done when" of the issue. The expected values are those that MediaInfo 26.12 gives for the same file.
#[test]
fn a_broadcast_wave_take_exports_its_full_audio_format_as_mediainfo_reads_it() {
    let folder = Folder::new("formats");
    let path = folder.0.join("take.wav");
    let audio: Vec<u8> = (0..48_000u32 * 6 * 3 / 2).map(|sample| (sample * 7919 % 251) as u8).collect();
    write_broadcast_wave(&path, &format_chunk(1, 2, 48_000, 24), &audio);
    let store = folder.store();
    let asset = store.register_file(&path).unwrap();
    assert_eq!((&asset["revision"], &asset["entries"]["formats"][0]["source"]["kind"]), (&json!(0), &json!("file")));
    let format = format_of(&asset);
    assert_eq!(
        format,
        json!({
            "format_id": format!("urn:uuid:{TAKE}#format"),
            "container": {"name": "Broadcast WAVE", "encoding": {"label": "WAVE", "link": "https://www.ebu.ch/metadata/cs/ebu_ContainerFormatCS.xml#7.1.4"}, "attributes": [{"name": "BroadcastExtensionVersion", "value": 2}]},
            "audio": {
                "name": "PCM", "encoding": {"label": "PCM", "definition": "Linear pulse code modulation", "link": "https://www.ebu.ch/metadata/cs/ebu_AudioCompressionCodeCS.xml#11"},
                "sampling_rate": 48000, "sample_size": 24, "sample_type": "integer", "bit_rate": 2_304_000, "bit_rate_mode": "constant", "channels": 2,
                "attributes": [{"name": "Endianness", "value": "Little"}, {"name": "Sign", "value": "Signed"}, {"name": "FormatTag", "value": 1}, {"name": "StreamSize", "value": 432_000, "unit": "byte"}],
            },
            "file_size": path.metadata().unwrap().len(),
            "mime_type": "audio/vnd.wave",
            "start": {"units": ONE_HOUR, "rate": 48000},
            "duration": {"units": 72_000, "rate": 48000},
        })
    );
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for part in [
        "<ebucore:audioFormat audioFormatName=\"PCM\"><ebucore:audioEncoding typeLabel=\"PCM\"", "<ebucore:samplingRate>48000</ebucore:samplingRate><ebucore:sampleSize>24</ebucore:sampleSize><ebucore:sampleType>integer</ebucore:sampleType>",
        "<ebucore:bitRate>2304000</ebucore:bitRate><ebucore:bitRateMode>constant</ebucore:bitRateMode><ebucore:channels>2</ebucore:channels>",
        "<ebucore:technicalAttributeLong typeLabel=\"StreamSize\" unit=\"byte\">432000</ebucore:technicalAttributeLong>", "<ebucore:containerFormat containerFormatName=\"Broadcast WAVE\"><ebucore:containerEncoding formatLabel=\"WAVE\"",
        "<ebucore:duration><ebucore:editUnitNumber editRate=\"48000\">72000</ebucore:editUnitNumber></ebucore:duration>",
    ] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    let Some([general, sound]) = media_information(&path) else { return };
    let number = |value: &Value| value.as_str().unwrap().parse::<f64>().unwrap();
    for (name, ours) in [
        ("SamplingRate", &format["audio"]["sampling_rate"]), ("BitDepth", &format["audio"]["sample_size"]), ("Channels", &format["audio"]["channels"]), ("BitRate", &format["audio"]["bit_rate"]),
        ("StreamSize", &format["audio"]["attributes"][3]["value"]), ("SamplingCount", &format["duration"]["units"]),
    ] {
        assert_eq!(number(&sound[name]), ours.as_f64().unwrap(), "{name}\n{sound}");
    }
    assert_eq!((&sound["Format"], &sound["BitRate_Mode"], &sound["Format_Settings_Endianness"], &sound["Format_Settings_Sign"], &sound["CodecID"]), (&json!("PCM"), &json!("CBR"), &json!("Little"), &json!("Signed"), &json!("1")));
    assert_eq!((&general["Format"], number(&general["FileSize"])), (&json!("Wave"), format["file_size"].as_f64().unwrap()));
    assert_eq!((number(&sound["Duration"]), number(&sound["Delay"])), (1.5, 3600.0), "{sound}");
}

/// Reads the format in these headers.
fn read(format: &[u8], broadcast: &[u8], audio_length: Option<u64>) -> Option<TechnicalFormat> {
    TechnicalFormat::from_file(&FileFacts { asset: TAKE, format, broadcast, audio_length, file_length: None, capture_start: None })
}

#[test]
fn what_a_header_does_not_say_is_absent() {
    let float = read(&format_chunk(3, 1, 96_000, 32), &[], None).unwrap();
    let audio = float.audio.unwrap();
    assert_eq!((audio.sample_type.as_deref(), audio.sample_size, audio.bit_rate), (Some("float"), Some(32), Some(3_072_000)));
    assert_eq!((float.duration, float.start, float.file_size), (None, None, None), "a file that is not finished has no duration, and a plain WAVE file no place on the timeline");
    assert_eq!(float.container.unwrap().name.as_deref(), Some("WAVE"));
    // 20 bits in a container of 24, with the loudspeakers left and right.
    let audio = read(&extensible_chunk(1, 2, 24, 20, 3), &[], Some(600)).unwrap().audio.unwrap();
    assert_eq!((audio.sample_size, audio.sample_type.as_deref(), audio.bit_rate), (Some(20), Some("integer"), Some(2_304_000)));
    let named = |name: &str| audio.attributes.iter().find(|attribute| attribute.name == name).map(|attribute| attribute.value.clone());
    assert_eq!((named("SampleContainerSize"), named("ChannelMask")), (Some(AttributeValue::Integer(24)), Some(AttributeValue::Integer(3))));
    assert_eq!(audio.track_configuration, None, "the layout is not guessed");
    // A format with a tag that is not linear: its frames are not counted.
    let packed = read(&format_chunk(0x55, 2, 44_100, 0), &[], Some(1000)).unwrap();
    assert_eq!((packed.duration, packed.audio.as_ref().unwrap().name.clone(), packed.audio.unwrap().bit_rate_mode), (None, None, None));
    assert_eq!(read(&[1, 0, 1], &[], None), None);
    assert!(read(&[0; 16], &[], Some(4)).unwrap().check().is_ok(), "a header of zeros says little, and nothing wrong");
}

#[test]
fn a_file_that_was_finished_later_gives_its_format_again_and_the_same_file_changes_nothing() {
    let folder = Folder::new("formats-again");
    let path = folder.0.join("take.wav");
    write_broadcast_wave(&path, &format_chunk(1, 1, 48_000, 24), &[]);
    let store = folder.store();
    let asset = store.register_file(&path).unwrap();
    assert_eq!(format_of(&asset)["duration"]["units"], 0);
    assert_eq!(store.register_file(&path).unwrap()["revision"], 0);
    // The same take in the catalogue by its UUID (Universally Unique Identifier) alone, then with its file.
    let other = Folder::new("formats-later").store();
    other.register_asset(TAKE).unwrap();
    assert_eq!(other.register_file(&path).unwrap()["revision"], 1);
    store.connection().execute("UPDATE asset SET audio_sha256 = NULL", []).unwrap();
    write_broadcast_wave(&path, &format_chunk(1, 1, 48_000, 24), &[1; 300]);
    let asset = store.register_file(&path).unwrap();
    assert_eq!((format_of(&asset)["duration"]["units"].as_i64(), &asset["revision"]), (Some(100), &json!(1)));
}

/// An export is written to later, and then has another size. Its format must not change by that.
#[test]
fn the_format_goes_into_an_export_file_and_stays_the_same() {
    let folder = Folder::new("formats-export");
    let path = folder.0.join("export.wav");
    write_wave(&path, EXPORT, Some("export"), &[5; 300], &[]);
    let store = folder.store();
    let before = format_of(&store.register_file(&path).unwrap());
    assert_eq!(before.get("file_size"), None);
    store.set_profile("interchange", &["formats".into()]).unwrap();
    store.set_file_profile(path.to_str().unwrap(), Some("interchange")).unwrap();
    assert_eq!(store.run_write_back().unwrap().unwrap().state, "done");
    assert!(String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("<ebucore:samplingRate>48000"));
    let asset = store.register_file(&path).unwrap();
    assert_eq!((format_of(&asset), &asset["revision"]), (before, &json!(0)));
    assert!(store.run_write_back().unwrap().is_none());
}

/// Every field that a format can have.
fn full() -> Value {
    json!({
        "format_id": "urn:example:format:1", "name": "Master", "type": {"label": "archive master"},
        "container": {"name": "WAVE", "encoding": {"label": "WAVE"}, "attributes": [{"name": "Tool", "value": "a <recorder>"}, {"name": "Sealed", "value": true}]},
        "audio": {
            "name": "PCM", "encoding": {"label": "PCM"}, "track_configuration": {"label": "stereo"}, "sampling_rate": 48000, "sample_size": 24, "sample_type": "integer", "bit_rate": 2304000, "bit_rate_mode": "constant", "channels": 2,
            "attributes": [{"name": "Dither", "value": "none"}, {"name": "StreamSize", "value": 432000, "unit": "byte"}, {"name": "Offset", "value": -0.5, "unit": "volt"}],
        },
        "file_size": 433000, "mime_type": "audio/vnd.wave",
        "locators": [{"address": "https://example.org/take.wav", "type": {"label": "resource"}}, {"address": "https://example.org/take.png", "type": {"label": "thumbnail"}}],
        "start": {"units": 0, "rate": 48000}, "duration": {"units": 72000, "rate": 48000},
    })
}

fn system() -> Edit {
    Edit::by_system(Source::of("import"))
}

fn two_assets(folder: &Folder) -> Store {
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    store
}

#[test]
fn a_format_goes_to_ebucore_and_back_and_no_person_can_type_it() {
    let folder = Folder::new("formats-round");
    let store = two_assets(&folder);
    let refused = store.add(TAKE, "formats", &full(), &operator());
    assert!(matches!(&refused, Err(crate::Error::Refused(reason)) if reason.contains("technical tier")), "{refused:?}");
    assert_eq!(format_of(&store.add(TAKE, "formats", &full(), &system()).unwrap()), full());
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &system()).unwrap();
    assert_eq!(format_of(&asset), full());
    assert!(!imported.not_read.iter().any(|reason| reason.contains("format")), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &system()).unwrap().0.added, 0);
    // The same document from a person leaves the format alone, and tells it.
    let (imported, _) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert!(imported.not_read.contains(&"formats: the technical tier cannot be edited here".to_string()), "{imported:?}");
}

#[test]
fn what_a_document_has_more_is_told_and_a_format_with_only_other_parts_is_not_ours() {
    let folder = Folder::new("formats-more");
    let store = two_assets(&folder);
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore"><e:coreMetadata>
        <e:format><e:audioFormatExtended audioFormatExtendedID="AFX_1"/></e:format>
        <e:format formatId="urn:example:1" formatVersionId="3"><e:videoFormat videoFormatName="AVC"/><e:audioFormat><e:samplingRate>fast</e:samplingRate><e:channels>2</e:channels><e:audioTrack trackId="1"/>
            <e:technicalAttributeRational typeLabel="Ratio" factorNumerator="1" factorDenominator="2">1</e:technicalAttributeRational><e:technicalAttributeInteger typeLabel="Depth">24</e:technicalAttributeInteger></e:audioFormat>
            <e:audioFormat/><e:duration><e:normalPlayTime>PT3S</e:normalPlayTime></e:duration><e:locator>https://example.org/a.wav</e:locator></e:format>
        </e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &system()).unwrap();
    assert_eq!(format_of(&asset), json!({"format_id": "urn:example:1", "audio": {"channels": 2, "attributes": [{"name": "Depth", "value": 24}]}}));
    for told in ["format: not kept: formatVersionId, videoFormat", "format: samplingRate \"fast\"", "format: audioFormat: not kept: audioTrack", "format: technicalAttributeRational Ratio", "format: another audioFormat", "format: duration, other than", "format: locator https://example.org/a.wav, without its type"] {
        assert!(imported.not_read.iter().any(|reason| reason.starts_with(told)), "{told}: {imported:?}");
    }
}

#[test]
fn a_wrong_format_is_refused_with_its_reason() {
    for (format, reason) in [
        (json!({}), "says nothing"),
        (json!({"format_id": "no link"}), "is not a link"),
        (json!({"audio": {"sampling_rate": 0}}), "sampling_rate is 1 or more"),
        (json!({"audio": {"sample_type": "long"}}), "one of integer, float"),
        (json!({"audio": {"bit_rate_mode": "CBR"}}), "one of constant"),
        (json!({"audio": {"attributes": [{"name": "One", "value": 1}, {"name": "Two", "value": "text"}]}}), "in the order"),
        (json!({"container": {"attributes": [{"name": "Sealed", "value": true, "unit": "byte"}]}}), "has no unit"),
        (json!({"container": {"attributes": [{"name": " ", "value": 1}]}}), "is empty"),
        (json!({"duration": {"units": 1, "rate": 0}}), "the duration is a number of units"),
        (json!({"file_size": -1}), "0 or more"),
        (json!({"locators": [{"address": "take.wav", "type": {"label": "resource"}}]}), "is not a link"),
        (json!({"locators": [{"address": "https://example.org/a.wav", "type": {}}]}), "needs a label or a link"),
        (json!({"codec": "PCM"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<TechnicalFormat>().check)(&format);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.starts_with("formats: ") && told.contains(reason)), "{format}: {result:?}");
    }
}
