// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of linked_file.rs: the source keeps its bytes, the new file has its audio and names it, and what may not get a
//! model is refused.

use super::*;
use crate::container::tests::{format_chunk, wave_bytes, Folder};
use crate::elements::ContentKind;
use std::time::SystemTime;

const SOURCE_IDENTIFIER: &str = "01941f29-7c00-7000-8000-000000000001";

fn checksum(audio: &[u8]) -> String {
    checksum_text(Sha256::new_with_prefix(audio))
}

/// Gives the iXML chunk that SPROCKETS writes.
fn identity(checksum: &str) -> Vec<u8> {
    format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><BWFXML><IXML_VERSION>1.61</IXML_VERSION><PROJECT>WBS SPROCKETS</PROJECT><FILE_UID>{SOURCE_IDENTIFIER}</FILE_UID><TRACK_LIST><TRACK_COUNT>1</TRACK_COUNT><TRACK><NAME>TRK1</NAME></TRACK></TRACK_LIST><WARD_BECK><AUDIO_SHA256>{checksum}</AUDIO_SHA256></WARD_BECK></BWFXML>").into_bytes()
}

/// Gives the extended format chunk that SPROCKETS writes above two channels.
fn extended_format(channel_count: u16) -> Vec<u8> {
    let mut bytes = format_chunk(channel_count);
    bytes[..2].copy_from_slice(&0xFFFEu16.to_le_bytes());
    bytes.extend([22, 0, 24, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    bytes
}

/// Gives a take of four tracks and three samples, as SPROCKETS writes it.
fn take(checksum_in_file: &str) -> Vec<u8> {
    let audio: Vec<u8> = (0..36).collect();
    wave_bytes(&[(b"bext", &[9; 603]), (b"fmt ", &extended_format(4)), (b"iXML", &identity(checksum_in_file)), (b"data", &audio)])
}

fn take_checksum() -> String {
    checksum(&(0..36).collect::<Vec<u8>>())
}

fn declaration() -> Declaration {
    serde_json::from_str(
        r#"{"programme": {"name": "Matin & soir", "language": "fr"}, "sources": [
            {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [3, 1]}}, "dialogue": "music"},
            {"name": "Host", "audio": {"object": {"track": 4, "position": {"azimuth": -30, "elevation": 0}}}, "language": "fr", "dialogue": "commentary", "role": "host", "performer": {"name": "A. Person", "identifier": "0000 0000 0000 0000"}}
        ]}"#,
    )
    .unwrap()
}

/// Makes the file look as if it was last written an hour ago.
fn age(path: &Path) {
    File::options().write(true).open(path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
}

fn names_in(folder: &Folder) -> usize {
    std::fs::read_dir(&folder.0).unwrap().count()
}

/// The "done when" of #138, for this writer.
#[test]
fn the_source_keeps_its_bytes_and_the_new_file_names_it() {
    let folder = Folder::new("linked");
    let source = folder.file("take 1.wav", &take(&take_checksum()));
    let before = (std::fs::read(&source).unwrap(), std::fs::metadata(&source).unwrap().modified().unwrap());
    let made = add_to_recording(&source, &declaration()).unwrap();
    assert_eq!((std::fs::read(&source).unwrap(), std::fs::metadata(&source).unwrap().modified().unwrap()), before);

    assert_eq!(made.path, folder.0.join("take 1 adm.wav"));
    assert_eq!((made.source_identifier.as_deref(), &made.audio_sha256, &made.undeclared_tracks), (Some(SOURCE_IDENTIFIER), &take_checksum(), &vec![2]));
    assert!(made.not_read_only.is_none() && std::fs::metadata(&made.path).unwrap().permissions().readonly());
    let wave = WaveFile::open(&made.path).unwrap();
    assert_eq!(wave.chunks.iter().map(|chunk| &chunk.name).collect::<Vec<_>>(), [b"bext", b"fmt ", b"iXML", b"chna", b"axml", b"data"]);
    let old = WaveFile::open(&source).unwrap();
    assert_eq!(wave.content(b"data"), old.content(b"data"));
    assert_eq!(wave.content(b"bext"), old.content(b"bext"));
    assert_eq!(wave.format.bytes, format_chunk(4), "the plain form");

    let link = RecordingIdentity::read(wave.content(b"iXML").unwrap().as_deref()).unwrap();
    assert_eq!((link.identifier(), link.stored_checksum()), (Some(made.identifier.clone()), StoredChecksum::Value(take_checksum())));
    let text = String::from_utf8(wave.content(b"iXML").unwrap().unwrap()).unwrap();
    assert!(text.contains(&format!("<HISTORY><PARENT_UID>{SOURCE_IDENTIFIER}</PARENT_UID><PARENT_FILENAME>take 1.wav</PARENT_FILENAME></HISTORY>")), "{text}");
    assert_ne!(made.identifier, SOURCE_IDENTIFIER);
    assert!(text.contains("<TRACK><NAME>TRK1</NAME></TRACK>") && text.contains("<RECIPE>{\"make\":\"adm\""));

    // A name that is taken is kept, and a new file can be a source too, when its model may go.
    let again = add_to_recording(&source, &declaration()).unwrap();
    assert_eq!(again.path, folder.0.join("take 1 adm (2).wav"));
    assert!(add_to_recording(&made.path, &declaration()).unwrap_err().contains("already"));
}

#[test]
fn what_was_declared_is_in_the_file_and_nothing_else() {
    let folder = Folder::new("declared");
    let made = add_to_recording(&folder.file("take.wav", &take(&take_checksum())), &declaration()).unwrap();
    let wave = WaveFile::open(&made.path).unwrap();
    let (document, allocation) = (wave.document().unwrap().unwrap(), wave.channel_allocation().unwrap().unwrap());
    let model = document.model().unwrap();
    assert_eq!(crate::check(model, Some((&allocation, 4))), []);
    assert_eq!(allocation.entries.iter().map(|entry| (entry.track, entry.format.to_string())).collect::<Vec<_>>(), [(3, "AC_00010001".into()), (1, "AC_00010002".into()), (4, "AC_00031002".into())]);
    let programme = model.programmes().next().unwrap();
    assert_eq!((programme.name(), programme.language(), programme.content_references().len()), (Some("Matin & soir"), Some("fr"), 2));
    let [stage, host] = &model.contents().collect::<Vec<_>>()[..] else { panic!() };
    assert_eq!((stage.name(), stage.language(), stage.dialogue()), (Some("Stage"), None, Some(ContentKind::Music)));
    assert_eq!((host.name(), host.language(), host.dialogue()), (Some("Host"), Some("fr"), Some(ContentKind::Commentary)));
    let [bed, object] = &model.objects().collect::<Vec<_>>()[..] else { panic!() };
    assert_eq!((bed.dialogue_flag(), object.dialogue_flag(), object.start(), object.importance()), (Some(0), Some(1), None, None));
    assert_eq!(model.tags_of(&bed.identifier().unwrap()), []);
    let tags = [("performer", "A. Person"), ("performer identifier", "0000 0000 0000 0000"), ("role", "host")].map(|(class, text)| (class.to_string(), text.to_string()));
    assert_eq!(model.tags_of(&object.identifier().unwrap()), tags);
    assert_eq!(model.pack_formats().count(), 1, "the bed names a common pack and does not hold it");
}

#[test]
fn an_undeclared_part_is_absent() {
    let declaration: Declaration = serde_json::from_str(r#"{"sources": [{"name": "Mix", "audio": {"bed": {"pack": "AP_00010001", "tracks": [1]}}}]}"#).unwrap();
    let (model, _) = declaration.build(AudioFacts { channel_count: 1, sample_rate: 48_000, bit_depth: 24 }).unwrap();
    let text = String::from_utf8(Document::new(model).write()).unwrap();
    for absent in ["audioProgramme", "anguage", "dialogue", "tagList", "importance", "interact", "start", "loudness"] {
        assert!(!text.contains(absent), "{absent}: {text}");
    }
    assert!(text.contains("version=\"ITU-R_BS.2076-2\""));
}

/// The way before edition 2: `chna` names the track format, which names its stream, which names the channel.
#[test]
fn track_formats_are_written_when_asked() {
    let mut declaration = declaration();
    declaration.track_formats = true;
    let (model, allocation) = declaration.build(AudioFacts { channel_count: 4, sample_rate: 48_000, bit_depth: 24 }).unwrap();
    assert_eq!(crate::check(&model, Some((&allocation, 4))), []);
    assert_eq!(allocation.entries.iter().map(|entry| entry.format.to_string()).collect::<Vec<_>>(), ["AT_00010001_01", "AT_00010002_01", "AT_00031002_01"]);
    let (streams, tracks) = (model.stream_formats().collect::<Vec<_>>(), model.track_formats().collect::<Vec<_>>());
    assert_eq!((streams.len(), tracks.len()), (1, 1), "those of the common channels are not written");
    assert_eq!(streams[0].identifier().unwrap().to_string(), "AS_00031002");
    assert!(model.tracks().all(|track| track.channel_references().is_empty() && track.track_references().len() == 1));
}

#[test]
fn wrong_declarations_are_refused_and_leave_no_file() {
    let folder = Folder::new("wrong");
    let source = folder.file("take.wav", &take(&take_checksum()));
    let bed = |pack: &str, tracks: &str| format!(r#"{{"name": "A", "audio": {{"bed": {{"pack": "{pack}", "tracks": {tracks}}}}}}}"#);
    let object = |rest: &str| format!(r#"{{"name": "A", "audio": {{"object": {{"track": 1, "position": {{"azimuth": 0, "elevation": 0}}}}}}{rest}}}"#);
    for (source_text, reason) in [
        (String::new(), "no source"),
        (bed("AP_00010002", "[1]"), "2 channels"),
        (bed("AP_00010002", "[1, 5]"), "track 5"),
        (bed("AP_00010002", "[1, 1]"), "more than one time"),
        (bed("AP_00010001", "[0]"), "track 0"),
        (bed("AP_00031001", "[1]"), "not a common pack"),
        (object(r#", "language": "French""#), "language code"),
        (object(r#", "role": " ""#), "the role is empty"),
        (object(r#", "performer": {"name": "\u0001"}"#), "cannot hold"),
        (object("").replace("\"azimuth\": 0", "\"azimuth\": 400"), "azimuth"),
        (object("").replace("\"A\"", "\"\""), "the name is empty"),
    ] {
        let declaration: Declaration = serde_json::from_str(&format!("{{\"sources\": [{source_text}]}}")).unwrap();
        let error = add_to_recording(&source, &declaration).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    assert!(serde_json::from_str::<Declaration>(r#"{"sources": [], "guess": true}"#).is_err());
    assert_eq!(names_in(&folder), 1);
}

#[test]
fn a_source_that_cannot_be_trusted_is_refused() {
    let folder = Folder::new("untrusted");
    let audio = [1u8; 12];
    let format = format_chunk(4);
    let foreign = wave_bytes(&[(b"fmt ", &format), (b"data", &audio)]);
    let mut full_size = foreign.clone();
    let size_at = full_size.len() - 16;
    full_size[size_at..size_at + 4].fill(0xFF);
    let mut floating = foreign.clone();
    floating[20] = 3;
    for (bytes, reason) in [
        (take(&" ".repeat(64)), "not finished"),
        (take(&checksum(b"other audio")), "has changed"),
        (full_size, "does not say how long"),
        (floating, "not PCM"),
        ([&foreign[..], b"\0\0\0\0rest of it"].concat(), "no chunk starts"),
        (foreign[..foreign.len() - 1].to_vec(), "cut short"),
        (wave_bytes(&[(b"fmt ", &format), (b"data", &audio[..11])]), "inside a sample"),
        (wave_bytes(&[(b"fmt ", &format), (b"data", &[])]), "empty"),
        (wave_bytes(&[(b"fmt ", &format), (b"bxml", b"\x01\0"), (b"data", &audio)]), "bxml"),
        (wave_bytes(&[(b"fmt ", &format), (b"axml", b"<audioFormatExtended/>"), (b"data", &audio)]), "already"),
        (wave_bytes(&[(b"fmt ", &format), (b"axml", b"<broken>"), (b"data", &audio)]), "no end"),
        (wave_bytes(&[(b"fmt ", &format), (b"iXML", b"<broken>"), (b"data", &audio)]), "iXML"),
    ] {
        let source = folder.file("source.wav", &bytes);
        age(&source);
        let error = add_to_recording(&source, &declaration()).unwrap_err();
        assert!(error.contains(reason), "{reason}: {error}");
    }
    // The same file is taken when it is old enough, and not when somebody may still write to it.
    let source = folder.file("source.wav", &foreign);
    assert!(add_to_recording(&source, &declaration()).unwrap_err().contains("still being written"));
    assert_eq!(names_in(&folder), 1);
    age(&source);
    let made = add_to_recording(&source, &declaration()).unwrap();
    assert_eq!((made.source_identifier, made.audio_sha256), (None, checksum(&audio)));
}

/// A take above 4 gigabytes says a full size. Its checksum proves how long the audio is.
#[test]
fn a_full_size_field_is_taken_when_the_checksum_agrees() {
    let folder = Folder::new("full-size");
    let mut bytes = take(&take_checksum());
    let size_at = bytes.len() - 40;
    bytes[size_at..size_at + 4].fill(0xFF);
    let made = add_to_recording(&folder.file("take.wav", &bytes), &declaration()).unwrap();
    assert_eq!(WaveFile::open(&made.path).unwrap().audio.length, 36);
}

#[test]
fn a_model_can_be_changed_and_the_rest_of_the_file_stays() {
    let folder = Folder::new("replace");
    let (model, allocation) = declaration().build(AudioFacts { channel_count: 4, sample_rate: 48_000, bit_depth: 24 }).unwrap();
    let mut old = Document::read(b"<title>News</title>").unwrap();
    old.set_model(model);
    let source = folder.file("old.wav", &wave_bytes(&[(b"JUNK", &[0; 28]), (b"fmt ", &format_chunk(4)), (b"data", &[5; 12]), (b"axml", &old.write()), (b"chna", &allocation.write().unwrap()), (b"next", b"odd")]));
    age(&source);
    let wave = WaveFile::open(&source).unwrap();
    let mut model = wave.document().unwrap().unwrap().model().unwrap().clone();
    model.contents_to_change().next().unwrap().set_dialogue(ContentKind::Effects);
    let recipe = serde_json::json!({"make": "adm", "change": "dialogue"});
    let made = write_linked_file(&source, &model, &allocation, &recipe, ExistingModel::Replace).unwrap();
    let new = WaveFile::open(&made.path).unwrap();
    assert_eq!(new.chunks.iter().map(|chunk| &chunk.name).collect::<Vec<_>>(), [b"fmt ", b"iXML", b"chna", b"axml", b"data", b"next"]);
    assert_eq!(new.content(b"next").unwrap().unwrap(), b"odd");
    assert!(new.content(b"axml").unwrap().unwrap().windows(20).any(|window| window == b"<title>News</title><"));
    assert_eq!(new.document().unwrap().unwrap().model().unwrap().contents().next().unwrap().dialogue(), Some(ContentKind::Effects));
}

/// A take of 4.3 gigabytes with 8 tracks. It writes that much to the disk, so it runs when asked:
/// `cargo test --release -p wbs-audio-definition-model -- --ignored above_4_gigabytes`.
#[test]
#[ignore = "writes 4.3 gigabytes"]
fn a_recording_above_4_gigabytes_gets_the_long_form() {
    let folder = Folder::new("above-4-gigabytes");
    let source = folder.0.join("long.wav");
    let frame_count = 180_000_000u64;
    let mut start = wave_bytes(&[(b"fmt ", &format_chunk(8)), (b"data", &[])]);
    let size_at = start.len() - 4;
    start[4..8].fill(0xFF);
    start[size_at..].fill(0xFF);
    // The identity is needed for the length, so the audio is first read for its checksum.
    let write = |checksum: &str| {
        let text = identity(checksum);
        let mut bytes = start[..size_at - 4].to_vec();
        bytes.extend(b"iXML");
        bytes.extend((text.len() as u32).to_le_bytes());
        bytes.extend(&text);
        bytes.resize(bytes.len() + text.len() % 2, 0);
        bytes.extend(b"data\xFF\xFF\xFF\xFF");
        let audio_start = bytes.len() as u64;
        std::fs::write(&source, bytes).unwrap();
        File::options().write(true).open(&source).unwrap().set_len(audio_start + frame_count * 24).unwrap();
    };
    write(&"0".repeat(64));
    let audio_checksum = checksum_of(&WaveFile::open(&source).unwrap()).unwrap();
    write(&audio_checksum);
    // Without the parts that need edition 3, so that the EBU (European Broadcasting Union) renderer can read it too.
    let mut declaration = declaration();
    (declaration.sources[1].performer, declaration.sources[1].role) = (None, None);
    let made = add_to_recording(&source, &declaration).unwrap();
    let wave = WaveFile::open(&made.path).unwrap();
    assert_eq!((wave.form, wave.audio.length), (*b"BW64", frame_count * 24));
    assert_eq!(checksum_of(&wave).unwrap(), audio_checksum);
    // For another reader, as in tests/second_reader.rs.
    if let Some(keep) = std::env::var_os("WBS_ADM_KEEP") {
        std::fs::rename(&made.path, Path::new(&keep).join("above-4-gigabytes.wav")).unwrap();
    }
}
