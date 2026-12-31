// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Each fault has a file that goes to the quarantine with its reason, through a real store. Each good file goes in.

use crate::{Checks, Limits};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use wbs_ingest::{Allowed, Control, Guard, Hooks, Outcome, Permission, Record, Source, State, Store};

/// A folder with a card and a store. It goes away with this value.
pub(crate) struct Place(pub(crate) PathBuf);

impl Place {
    pub(crate) fn new() -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("wbs-asset-checks-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        for part in ["card", "store"] {
            std::fs::create_dir_all(folder.join(part)).unwrap();
        }
        Place(folder)
    }

    fn allowed(&self) -> Allowed {
        Allowed::new(vec![self.0.join("card")], vec![self.0.join("store")]).unwrap()
    }

    pub(crate) fn store(&self) -> Store {
        Store::open(&self.allowed(), &self.0.join("store"), 0).unwrap()
    }

    pub(crate) fn import(&self, store: &Store, bytes: &[u8], limits: Limits) -> Record {
        let path = self.0.join("card/take.wav");
        std::fs::write(&path, bytes).unwrap();
        let hooks = Hooks { gates: vec![Box::new(Checks(limits))], ..Hooks::default() };
        match store.import(&Source::open(&self.allowed(), &path).unwrap(), &hooks, &Control::default()).unwrap() {
            Outcome::Arrived(record, path) => {
                assert_eq!(std::fs::read(path).unwrap(), bytes, "the file is not changed");
                *record
            }
            other => panic!("{other:?}"),
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn chunk(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let padding = vec![0; content.len() % 2];
    [name.as_slice(), &(content.len() as u32).to_le_bytes(), content, &padding].concat()
}

/// What a test file says. The default is a good mono file with every value.
#[derive(Clone)]
struct File {
    channels: u16,
    rate: u32,
    mask: Option<u32>,
    start: u64,
    ixml: String,
    has_model: bool,
}

const SPEED: &str = "<SPEED><TIMECODE_RATE>25/1</TIMECODE_RATE><TIMECODE_FLAG>NDF</TIMECODE_FLAG><FILE_SAMPLE_RATE>48000</FILE_SAMPLE_RATE>\
<TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI>0</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_HI><TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO>172800000</TIMESTAMP_SAMPLES_SINCE_MIDNIGHT_LO>\
<TIMESTAMP_SAMPLE_RATE>48000</TIMESTAMP_SAMPLE_RATE></SPEED>";
/// The start time in `SPEED`: one hour after midnight.
const START: u64 = 172_800_000;

impl File {
    fn good() -> File {
        File { channels: 1, rate: 48_000, mask: None, start: START, ixml: SPEED.into(), has_model: false }
    }

    /// The good file with one text of its iXML chunk changed.
    fn with(from: &str, to: &str) -> File {
        assert!(SPEED.contains(from), "{from}");
        File { ixml: SPEED.replace(from, to), ..File::good() }
    }

    /// The good file with tracks, each an index and a name.
    fn tracks(channels: u16, tracks: &[(&str, &str)]) -> File {
        let list: String = tracks.iter().map(|(index, name)| format!("<TRACK><INTERLEAVE_INDEX>{index}</INTERLEAVE_INDEX><NAME>{name}</NAME></TRACK>")).collect();
        File { channels, ixml: format!("{SPEED}<TRACK_LIST><TRACK_COUNT>{}</TRACK_COUNT>{list}</TRACK_LIST>", tracks.len()), ..File::good() }
    }

    /// The good file with the capture context of SPROCKETS.
    fn clock(clock: &str, changes: &str) -> File {
        let context = format!("{{\"schema\":\"wbs-capture-context/1\",\"room\":\"a \\\"clock\\\":{{}} room\",\"clock\":{clock},\"tracks\":[{}]}}", "{},".repeat(5000) + "{}");
        File { ixml: format!("{SPEED}<WARD_BECK><CAPTURE_CONTEXT>{context}</CAPTURE_CONTEXT><CAPTURE_CHANGES>{changes}   </CAPTURE_CHANGES></WARD_BECK>"), ..File::good() }
    }

    fn bytes(&self) -> Vec<u8> {
        let frame = self.channels * 2;
        let mut format = [&(if self.mask.is_some() { 0xFFFEu16 } else { 1 }).to_le_bytes()[..], &self.channels.to_le_bytes(), &self.rate.to_le_bytes(), &(self.rate * u32::from(frame)).to_le_bytes(), &frame.to_le_bytes(), &16u16.to_le_bytes()].concat();
        if let Some(mask) = self.mask {
            format.extend([&22u16.to_le_bytes()[..], &16u16.to_le_bytes(), &mask.to_le_bytes(), &[1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]].concat());
        }
        let mut bext = vec![0; 602];
        bext[338..346].copy_from_slice(&self.start.to_le_bytes());
        let mut content = [b"WAVE".to_vec(), chunk(b"bext", &bext), chunk(b"fmt ", &format), chunk(b"data", &vec![7; usize::from(frame) * 20])].concat();
        if !self.ixml.is_empty() {
            content.extend(chunk(b"iXML", format!("<BWFXML>{}</BWFXML>", self.ixml).as_bytes()));
        }
        if self.has_model {
            content.extend(chunk(b"axml", b"<x/>"));
        }
        [b"RIFF".as_slice(), &(content.len() as u32).to_le_bytes(), &content].concat()
    }
}

/// The "Done when" of the issue: each fault has a file that is rejected. One fault gives one reason.
#[test]
fn each_fault_sends_its_file_to_the_quarantine_with_the_reason() {
    let six = File { channels: 6, ixml: String::new(), ..File::good() };
    let files = [
        // the sample rate
        (File { rate: 47_952, ixml: String::new(), ..File::good() }, "47952 Hz is not one of those"),
        (File::with("<FILE_SAMPLE_RATE>48000", "<FILE_SAMPLE_RATE>48048"), "48000 Hz in the format chunk and 48048 Hz in the iXML"),
        (File::with("<FILE_SAMPLE_RATE>48000", "<FILE_SAMPLE_RATE>fast"), "FILE_SAMPLE_RATE is not a whole number: fast"),
        // the timecode
        (File::with("_LO>172800000", "_LO>172800001"), "172800000 samples after midnight in the bext chunk and 172800001 in the iXML"),
        (File::with("_HI>0", "_HI>1"), "in the bext chunk and 4467767296 in the iXML"),
        (File::with("_HI>0", "_HI>-1"), "MIDNIGHT_HI is not a whole number: -1"),
        (File::with("_HI>0", "_HI>4294967296"), "MIDNIGHT_HI has more than 32 bits"),
        (File::with("<TIMESTAMP_SAMPLE_RATE>48000", "<TIMESTAMP_SAMPLE_RATE>47952"), "counted at 47952 Hz and the audio runs at 48000 Hz: the timecode drifts"),
        (File { start: 48_000 * 86_487, ixml: String::new(), ..File::good() }, "after the end of the day"),
        (File { start: u64::MAX, ixml: String::new(), ..File::good() }, "after the end of the day"),
        (File::with("25/1", "26/1"), "no known frame rate: 26/1"),
        (File::with("25/1", "25/0"), "no known frame rate: 25/0"),
        (File::with("NDF", "DF"), "drops frame numbers at 25/1"),
        // the clock
        (File::clock("{\"synchronized\":true}", "[{\"sample\":9,\"what\":\"room\",\"now\":\"B\"},{\"sample\":96000,\"what\":\"clock/synchronized\",\"now\":false}]"), "lost the network time during the take, about 96000 samples"),
        (File::clock("{\"synchronized\":true,\"offset\":\"-21.5ms\"}", "[]"), "-21.5ms off the network time"),
        // the channel layout
        (six.clone(), "nothing says what 6 of the 6 channels are (first: 1, 2, 3, 4, 5, 6)"),
        (File { mask: Some(0), ..six.clone() }, "nothing says what 6 of the 6"),
        (File { mask: Some(0x8000_0000), ..six.clone() }, "nothing says what 6 of the 6"),
        (File { mask: Some(0x33), ..six.clone() }, "nothing says what 2 of the 6 channels are (first: 5, 6)"),
        (File { mask: Some(0x3F), channels: 2, ..six }, "names 6 loudspeakers for 2 channels"),
        (File::tracks(3, &[("1", "Boom"), ("2", ""), ("3", "Lavalier")]), "nothing says what 1 of the 3 channels are (first: 2)"),
        (File::tracks(2, &[("1", "Left"), ("1", "Right")]), "track 2 of the iXML chunk is on channel 1, which is taken"),
        (File::tracks(2, &[("0", "Left"), ("1", "Right")]), "track 1 of the iXML chunk is on channel 0"),
        (File { ixml: "<TRACK_LIST><TRACK_COUNT>4</TRACK_COUNT></TRACK_LIST>".into(), ..File::good() }, "counts 4 tracks and the audio has 1"),
        (File { ixml: "<TRACK_LIST><TRACK><NAME>A</NAME></TRACK></TRACK_LIST>".into(), channels: 2, ..File::good() }, "lists 1 tracks and the audio has 2"),
    ];
    for (file, reason) in files {
        let place = Place::new();
        let record = place.import(&place.store(), &file.bytes(), Limits::default());
        assert_eq!(record.state, State::Quarantined, "{reason}");
        assert_eq!(record.reasons.len(), 1, "{reason}: {:?}", record.reasons);
        assert!(record.reasons[0].contains(reason), "{reason}: {:?}", record.reasons);
        assert!(place.0.join("store/Quarantine/take.wav").is_file() && !place.0.join("store/take.wav").exists());
    }
}

#[test]
fn a_good_file_goes_in() {
    let none = File { ixml: String::new(), start: 0, ..File::good() };
    let files = [
        ("every value", File::good()),
        ("no value: nothing is guessed", none.clone()),
        ("stereo without a word", File { channels: 2, ..none.clone() }),
        ("5.1 by its loudspeakers", File { channels: 6, mask: Some(0x3F), ..none.clone() }),
        ("the Audio Definition Model", File { channels: 6, has_model: true, ..none.clone() }),
        ("named tracks in another order", File::tracks(3, &[("3", "Lavalier"), ("1", "Boom"), ("2", "Room")])),
        ("30 frames with dropped numbers", File { ixml: SPEED.replace("25/1", "30000/1001").replace("NDF", "DF"), ..File::good() }),
        ("a rate as a decimal number", File::with("25/1", "23.98")),
        ("the last frame of a slow day", File { start: 48_000 * 86_486, ..none.clone() }),
        ("a good clock", File::clock("{\"synchronized\":true,\"offset\":\"+259us\"}", "[{\"sample\":9,\"what\":\"clock/synchronized\",\"now\":true}]")),
        ("a clock that nobody asked", File::clock("{\"timecode_from\":\"the time of day\"}", "")),
        ("an offset in an unknown form", File::clock("{\"offset\":\"1h 5min\"}", "[{\"sample\":")),
    ];
    for (what, file) in files {
        let place = Place::new();
        let record = place.import(&place.store(), &file.bytes(), Limits::default());
        assert_eq!((record.state, record.reasons), (State::Imported, vec![]), "{what}");
    }
}

/// A take made with the code of SPROCKETS, which the tests of utils/ingest also read.
#[test]
fn a_sprockets_take_goes_in() {
    let place = Place::new();
    let record = place.import(&place.store(), include_bytes!("../../ingest/src/tests/sprockets-take.wav"), Limits::default());
    assert_eq!((record.state, record.reasons), (State::Imported, vec![]));
}

#[test]
fn the_limits_can_be_other_ones() {
    let any = Limits { sample_rates: vec![], clock_offset_seconds: 1.0, needs_synchronized_clock: false, channels_without_layout: 8, reads_recorded_timecode: false };
    let place = Place::new();
    let store = place.store();
    let mut file = File::clock("{\"synchronized\":false,\"offset\":\"0.5 s\"}", "[]");
    (file.rate, file.channels, file.ixml) = (22_050, 8, file.ixml.replace(SPEED, ""));
    assert_eq!(place.import(&store, &file.bytes(), any).state, State::Imported);
    let other = Place::new();
    let record = other.import(&other.store(), &file.bytes(), Limits::default());
    assert_eq!((record.reasons.len(), record.warnings.len()), (2, 2), "the rate and the layout reject; the clock that follows nothing warns: {record:?}");
}

/// The decision of 2026-12-31: a recorder that had no network time at all is no reason to reject its takes. They go in with a
/// warning. A clock that was wrong while the network time was there is rejected (the cases above).
#[test]
fn a_recorder_with_no_network_time_only_warns() {
    let takes = [
        (File::clock("{\"synchronized\":false}", "[]"), vec!["followed no network time when the take started"]),
        (File::clock("{\"synchronized\":false,\"offset\":\"0.5 s\"}", "[]"), vec!["followed no network time", "0.5 s off the network time"]),
        // It found the network time during the take: still no fault.
        (File::clock("{\"synchronized\":false}", "[{\"sample\":96000,\"what\":\"clock/synchronized\",\"now\":true}]"), vec!["followed no network time"]),
    ];
    for (file, warnings) in takes {
        let place = Place::new();
        let record = place.import(&place.store(), &file.bytes(), Limits::default());
        assert_eq!((record.state, &record.reasons, record.warnings.len()), (State::Imported, &vec![], warnings.len()), "{:?}", record.warnings);
        assert!(warnings.iter().zip(&record.warnings).all(|(wanted, warning)| warning.contains(wanted)), "{:?}", record.warnings);
        assert!(place.0.join("store/take.wav").is_file(), "it is in the store, not in the quarantine");
        assert_eq!(wbs_ingest_record(&place).warnings, record.warnings, "the record beside the file has the warning");
    }
    // It had the network time and lost it, after a start without it: the take has a time that changed under it.
    let lost = File::clock("{\"synchronized\":false}", "[{\"sample\":9,\"what\":\"clock/synchronized\",\"now\":true},{\"sample\":96000,\"what\":\"clock/synchronized\",\"now\":false}]");
    let place = Place::new();
    let record = place.import(&place.store(), &lost.bytes(), Limits::default());
    assert_eq!((record.state, record.reasons.len(), record.warnings.len()), (State::Quarantined, 1, 1));
    // A station that does not look at the clock gets no warning.
    let place = Place::new();
    let quiet = Limits { needs_synchronized_clock: false, ..Limits::default() };
    assert_eq!(place.import(&place.store(), &File::clock("{\"synchronized\":false}", "[]").bytes(), quiet).warnings, Vec::<String>::new());
}

/// Reads the record that the import wrote beside the file.
fn wbs_ingest_record(place: &Place) -> Record {
    serde_json::from_slice(&std::fs::read(place.0.join("store/take.wav.json")).unwrap()).unwrap()
}

/// Knows of no legal hold.
struct NoHolds;

impl Guard for NoHolds {
    fn may_move(&self, _: &Record, _: &std::path::Path) -> Result<(), String> {
        Ok(())
    }
}

/// A person can take a file with such a fault in all the same. The record then says who, why, and against which reasons.
#[test]
fn an_override_is_in_the_record() {
    let place = Place::new();
    let store = place.store();
    let rejected = place.import(&store, &File::with("25/1", "26/1").bytes(), Limits::default());
    let permission = Permission::new("Editor", "an experiment at 26 frames").unwrap();
    let Outcome::Arrived(record, _) = store.release("take.wav", &permission, &Hooks { guard: Some(Box::new(NoHolds)), ..Hooks::default() }, &Control::default()).unwrap() else { panic!() };
    assert_eq!((record.state, record.reasons.len(), &record.overrides[0].reasons), (State::Imported, 0, &rejected.reasons));
}
