// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Whole deliveries, from made-up recordings into a folder of their own.

use crate::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use uuid::Uuid;

const TAKE: &str = "0195d3a0-0000-7000-8000-0000000000aa";
const OTHER_TAKE: &str = "0195d3a0-0000-7000-8000-0000000000bb";
const CLIP: &str = "0195d3a0-0000-7000-8000-000000000001";
/// Eleven in the morning at 48 000 samples a second.
const START: u64 = 1_900_800_000;

/// A made-up recording, with the headers of a SPROCKETS take.
struct Take {
    identifier: &'static str,
    rate: u32,
    bits: u16,
    channels: u16,
    seconds: f64,
    /// The peak of a tone of 997 hertz in each channel, in decibels under full scale. In stereo it is the loudness too.
    level: f64,
    is_finished: bool,
}

impl Take {
    fn stereo(level: f64) -> Take {
        Take { identifier: TAKE, rate: 48_000, bits: 24, channels: 2, seconds: 5.0, level, is_finished: true }
    }

    fn audio(&self) -> Vec<u8> {
        let size = usize::from(self.bits / 8);
        let peak = 10f64.powf(self.level / 20.0) * f64::from(1u32 << (self.bits - 1));
        let sample = |frame: u64| ((frame as f64 * 997.0 / f64::from(self.rate) * std::f64::consts::TAU).sin() * peak) as i32;
        (0..(self.seconds * f64::from(self.rate)) as u64).flat_map(|frame| sample(frame).to_le_bytes()[..size].repeat(usize::from(self.channels))).collect()
    }

    fn bytes(&self) -> Vec<u8> {
        let audio = self.audio();
        let checksum: String = Sha256::digest(&audio).iter().map(|byte| format!("{byte:02x}")).collect();
        let checksum = if self.is_finished { checksum } else { " ".repeat(64) };
        let identity = format!("<?xml version=\"1.0\"?><BWFXML><FILE_UID>{}</FILE_UID><NOTE>Secret Person</NOTE><WARD_BECK><AUDIO_SHA256>{checksum}</AUDIO_SHA256></WARD_BECK></BWFXML>", self.identifier);
        let mut broadcast = vec![0u8; 602];
        broadcast[338..346].copy_from_slice(&START.to_le_bytes());
        broadcast[346] = 1;
        let frame_size = self.channels * self.bits / 8;
        let format = [&1u16.to_le_bytes()[..], &self.channels.to_le_bytes(), &self.rate.to_le_bytes(), &(self.rate * u32::from(frame_size)).to_le_bytes(), &frame_size.to_le_bytes(), &self.bits.to_le_bytes()].concat();
        let mut content = b"WAVE".to_vec();
        for (name, chunk) in [(b"bext", broadcast), (b"fmt ", format), (b"iXML", identity.into_bytes()), (b"data", audio)] {
            content.extend(name);
            content.extend((chunk.len() as u32).to_le_bytes());
            content.extend(&chunk);
            content.resize(content.len().next_multiple_of(2), 0);
        }
        [&b"RIFF"[..], &(content.len() as u32).to_le_bytes(), &content].concat()
    }
}

/// A folder with recordings and packages. It goes away with this value.
struct Place {
    folder: PathBuf,
    takes: HashMap<Uuid, Vec<PathBuf>>,
    document: Result<String, String>,
    asked_types: Mutex<Vec<String>>,
}

impl Recordings for Place {
    fn files(&self, identifier: Uuid) -> Result<Vec<PathBuf>, String> {
        Ok(self.takes.get(&identifier).cloned().unwrap_or_default())
    }

    fn document(&self, _: Uuid, data_types: &[String]) -> Result<String, String> {
        *self.asked_types.lock().unwrap() = data_types.to_vec();
        self.document.clone()
    }
}

impl Place {
    fn new(takes: &[Take]) -> Place {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("wbs-delivery-package-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(folder.join("takes")).unwrap();
        std::fs::create_dir_all(folder.join("out")).unwrap();
        let mut place = Place { folder, takes: HashMap::new(), document: Err("no catalogue".into()), asked_types: Mutex::default() };
        for take in takes {
            let path = place.folder.join("takes").join(format!("Secret Person {}.wav", take.identifier));
            std::fs::write(&path, take.bytes()).unwrap();
            place.takes.insert(Uuid::parse_str(take.identifier).unwrap(), vec![path]);
        }
        place
    }

    fn out(&self) -> PathBuf {
        self.folder.join("out")
    }

    fn take(&self) -> &Path {
        &self.takes[&Uuid::parse_str(TAKE).unwrap()][0]
    }

    fn deliver(&self, request: Value) -> Result<Delivered, Failure> {
        self.deliver_with(request, &DeliveryProfiles::delivered(), &|| false)
    }

    fn deliver_with(&self, request: Value, profiles: &DeliveryProfiles, stop: &dyn Fn() -> bool) -> Result<Delivered, Failure> {
        Depot::open(&self.out(), 0).unwrap().deliver(&serde_json::from_value(request).unwrap(), profiles, self, stop)
    }

    /// Checks that no package and no part of one is there.
    fn assert_nothing(&self) {
        let names = |folder: PathBuf| -> Vec<String> { std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        assert_eq!((names(self.out()), names(self.out().join(".wbs-delivery"))), (vec![".wbs-delivery".to_string()], vec!["lock".to_string()]));
    }

    /// Delivers what has to be refused or stopped, and gives the reason.
    fn reason(&self, request: Value) -> String {
        let failure = self.deliver(request).expect_err("it has to be refused").to_string();
        self.assert_nothing();
        failure
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn order(files: Value) -> Value {
    json!({"profile": "EBU R 128 exchange", "title": "Harbour at night", "files": files})
}

fn whole_take() -> Value {
    order(json!([{"role": "mix", "layout": "stereo", "asset": TAKE}]))
}

/// The record of a clip with one piece for each of `sources` (identifier, tracks, gain).
fn clip(rate: u32, sources: &[(&str, Value, f64)]) -> Value {
    let pieces: Vec<Value> = sources.iter().map(|(source, tracks, gain)| json!({"source": {"kind": "asset", "uuid": source, "sample_rate": rate}, "first_sample": 0, "last_sample": 4 * rate - 1, "tracks": tracks, "gain_decibels": gain})).collect();
    json!({"schema": "wbs-virtual-clip/1", "uuid": CLIP, "name": "Secret Person", "sample_rate": rate, "pieces": pieces})
}

fn value_of(file: &DeliveredFile, measure: &str) -> f64 {
    file.measures[measure].value().unwrap()
}

#[test]
fn a_take_at_the_target_becomes_a_package() {
    let place = Place::new(&[Take::stereo(-23.0)]);
    let before = std::fs::read(place.take()).unwrap();
    let delivered = place.deliver(whole_take()).unwrap();
    assert_eq!(delivered.folder, place.out().join("Harbour at night"));
    assert_eq!(verify(&delivered.folder).unwrap(), Verification { is_whole: true, problems: vec![] });
    assert_eq!(Manifest::read(&delivered.folder).unwrap(), delivered.manifest);
    assert_eq!(std::fs::read(place.take()).unwrap(), before, "the source is only read");

    let file = &delivered.manifest.files[0];
    assert_eq!((file.name.as_str(), file.sample_count, file.timecode_samples), ("Harbour at night mix stereo.wav", 240_000, Some(START)));
    assert!((value_of(file, "integrated_loudness") + 23.0).abs() < 0.1, "{:?}", file.measures);
    assert_eq!((file.sources[0].uuid.to_string().as_str(), file.sources[0].clip_had_this_checksum), (TAKE, true));
    assert_eq!(Some(&file.audio_sha256), file.sources[0].audio_sha256.as_ref(), "nothing was done to the audio");

    let path = delivered.folder.join(&file.name);
    assert!(path.metadata().unwrap().permissions().readonly());
    let headers = render::finished_headers(&path).unwrap();
    let broadcast = headers.bext.unwrap();
    assert_eq!((broadcast.version, broadcast.time_reference, broadcast.description.as_str()), (2, START, "Harbour at night: mix"));
    assert!((broadcast.declared_loudness.unwrap().integrated.unwrap() - value_of(file, "integrated_loudness")).abs() < 0.006);
    let identity = headers.ixml.unwrap();
    assert_eq!((identity.audio_sha256.as_ref(), identity.file_identifier), (Some(&file.audio_sha256), Some(file.uuid.to_string())));
    assert!(identity.fields.iter().any(|field| field.name.ends_with("HISTORY/PARENT_UID") && field.text == TAKE));
}

#[test]
fn nothing_in_a_package_has_a_path_or_a_name_of_a_source() {
    let place = Place::new(&[Take::stereo(-23.0)]);
    let delivered = place.deliver(order(json!([{"role": "mix", "layout": "stereo", "clip": clip(48_000, &[(TAKE, json!([1, 2]), 0.0)])}]))).unwrap();
    let hidden = ["Secret".as_bytes(), place.folder.to_str().unwrap().as_bytes()];
    for entry in std::fs::read_dir(&delivered.folder).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!hidden.iter().any(|text| bytes.windows(text.len()).any(|part| part == *text)));
    }
    assert!(!delivered.manifest.files[0].sources[0].clip_had_this_checksum, "the clip does not say what the audio was");
}

#[test]
fn a_wrong_loudness_stops_the_delivery_and_is_told() {
    let place = Place::new(&[Take::stereo(-18.0)]);
    let Err(Failure::Checks(report)) = place.deliver(whole_take()) else { panic!("it has to stop") };
    place.assert_nothing();
    assert_eq!(report.faults.len(), 1, "{:?}", report.faults);
    let reason = &report.faults[0].reason;
    assert!(reason.starts_with("integrated_loudness is -18.") && reason.ends_with("EBU R 128 wants -23.2 to -22.8"), "{reason}");
    assert!((value_of(&report.files[0], "integrated_loudness") + 18.0).abs() < 0.1, "not corrected");
    // The person corrects it: the gain is asked for in the clip.
    let request = order(json!([{"role": "mix", "layout": "stereo", "clip": clip(48_000, &[(TAKE, json!([1, 2]), -5.0)])}]));
    assert!(place.deliver(request).is_ok());
}

#[test]
fn a_loudness_in_the_tolerance_is_taken_only_when_a_person_says_so() {
    let place = Place::new(&[Take::stereo(-22.4)]);
    assert!(place.reason(whole_take()).contains("accept_warnings"));
    let mut request = whole_take();
    request["accept_warnings"] = json!(true);
    let manifest = place.deliver(request).unwrap().manifest;
    assert!(manifest.accepted_warnings);
    assert_eq!(manifest.files[0].judgement.as_ref().unwrap().outcome, wbs_audio_profile::Outcome::Warn);
}

#[test]
fn silence_and_what_was_not_measured_never_pass() {
    let place = Place::new(&[Take::stereo(-200.0)]);
    let mut request = whole_take();
    request["accept_warnings"] = json!(true);
    let reason = place.reason(request);
    assert!(reason.contains("integrated_loudness was not measured: nothing is over the absolute gate"), "{reason}");
    // A measure that does not exist is not measured, and that is no pass.
    let mut own = serde_json::to_value(DeliveryProfiles::delivered()).unwrap();
    own["targets"] = json!([{"name": "HOUSE", "source": "test", "limits": [{"measure": "warmth", "pass": [0, 1], "warn": [0, 2]}]}]);
    own["profiles"][0]["loudness"]["value"] = json!("HOUSE");
    let own = DeliveryProfiles::parse(&own.to_string()).unwrap();
    let mut request = whole_take();
    request["accept_warnings"] = json!(true);
    let failure = place.deliver_with(request, &own, &|| false).unwrap_err().to_string();
    assert!(failure.contains("warmth was not measured"), "{failure}");
}

#[test]
fn several_files_come_from_several_recordings_and_a_stem_is_not_judged() {
    let other = Take { identifier: OTHER_TAKE, bits: 16, channels: 1, ..Take::stereo(-26.0) };
    let place = Place::new(&[Take::stereo(-23.0), other]);
    let both = clip(48_000, &[(TAKE, json!([1, 2]), 0.0), (OTHER_TAKE, json!([1, 1]), 3.0)]);
    let delivered = place.deliver(order(json!([
        {"role": "mix", "layout": "stereo", "clip": both},
        {"role": "music and effects", "layout": "mono", "kind": "stem", "asset": OTHER_TAKE},
    ]))).unwrap();
    let [mix, stem] = &delivered.manifest.files[..] else { panic!() };
    assert_eq!((mix.sources.len(), mix.sample_count, mix.timecode_samples), (2, 384_000, None));
    assert!(mix.judgement.is_some() && stem.judgement.is_none());
    assert!((value_of(stem, "integrated_loudness") + 29.0).abs() < 0.1, "a stem is measured all the same");
    assert_eq!(stem.channels, ["M"]);
    // 16 bits go into 24 without a change.
    let (written, source) = (std::fs::read(delivered.folder.join(&stem.name)).unwrap(), Take { identifier: OTHER_TAKE, bits: 16, channels: 1, ..Take::stereo(-26.0) }.audio());
    let start = written.windows(4).position(|name| name == b"data").unwrap() + 8;
    assert!(written[start..].chunks_exact(3).zip(source.chunks_exact(2)).all(|(sample, before)| sample[0] == 0 && sample[1..] == *before));
}

/// Gives the names of the chunks: the rows "delivery package" of the table in docs/METADATA-IN-FILES.md.
fn chunks_of(wave: &wbs_audio_definition_model::WaveFile) -> Vec<String> {
    wave.chunks.iter().map(|chunk| String::from_utf8_lossy(&chunk.name).to_string()).collect()
}

fn surround() -> Take {
    // Five channels count, two of them with more weight, so each is lower than in stereo.
    Take { channels: 6, ..Take::stereo(-27.7) }
}

#[test]
fn a_multichannel_file_names_its_loudspeakers() {
    let place = Place::new(&[surround()]);
    let manifest = place.deliver(order(json!([{"role": "mix", "layout": "5.1", "asset": TAKE}])));
    let delivered = manifest.unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!(delivered.manifest.files[0].channels, ["L", "R", "C", "LFE", "LS", "RS"]);
    let path = delivered.folder.join("Harbour at night mix 5.1.wav");
    assert_eq!(chunks_of(&wbs_audio_definition_model::WaveFile::open(&path).unwrap()), ["bext", "fmt ", "iXML", "data"]);
    let headers = render::finished_headers(&path).unwrap();
    assert_eq!(headers.format.unwrap().speaker_mask, Some(0x3F));
}

#[test]
fn an_audio_model_is_written_when_it_is_declared() {
    let place = Place::new(&[surround()]);
    let source = json!({"name": "Mix", "audio": {"bed": {"pack": "AP_00010003", "tracks": [1, 2, 3, 4, 5, 6]}}});
    let request = |source: &Value| order(json!([{"role": "mix", "layout": "5.1", "asset": TAKE, "audio_model": {"sources": [source]}}]));
    let delivered = place.deliver(request(&source)).unwrap_or_else(|failure| panic!("{failure}"));
    assert!(delivered.manifest.files[0].has_audio_model);
    let wave = wbs_audio_definition_model::WaveFile::open(&delivered.folder.join(&delivered.manifest.files[0].name)).unwrap();
    assert!(wave.document().unwrap().unwrap().model().is_some());
    assert_eq!(wave.channel_allocation().unwrap().unwrap().tracks().len(), 6);
    assert_eq!(chunks_of(&wave), ["bext", "fmt ", "iXML", "chna", "axml", "data"]);
    assert_eq!(wave.format.bytes.len(), 16, "beside a model the format chunk is the plain one");
    std::fs::remove_dir_all(&delivered.folder).unwrap();

    let mut named = source.clone();
    named["performer"] = json!({"name": "Secret Person"});
    assert!(place.reason(request(&named)).contains("names_agreed"));
    let part = json!({"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}});
    assert!(place.reason(request(&part)).contains("does not say what the tracks [3, 4, 5, 6] are"));
}

#[test]
fn what_does_not_fit_is_refused_with_its_reason() {
    let place = Place::new(&[Take::stereo(-23.0), Take { identifier: OTHER_TAKE, rate: 44_100, ..Take::stereo(-23.0) }]);
    let file = |changes: Value| {
        let mut file = json!({"role": "mix", "layout": "stereo", "asset": TAKE});
        changes.as_object().unwrap().iter().for_each(|(name, value)| file[name] = value.clone());
        file
    };
    for (request, reason) in [
        (order(json!([file(json!({"asset": OTHER_TAKE}))])), "sample rates are not converted"),
        (order(json!([file(json!({"layout": "mono"}))])), "the audio has 2 tracks"),
        (order(json!([file(json!({"layout": "7.1"}))])), "the profile takes the layouts"),
        (order(json!([file(json!({"layout": "separate"}))])), "separate tracks"),
        (order(json!([file(json!({"kind": "stem"}))])), "at least one file is a programme"),
        (order(json!([file(json!({})), file(json!({"role": "MIX"}))])), "two files would be named"),
        (order(json!([file(json!({"clip": {}}))])), "one of them"),
        (order(json!([file(json!({"asset": CLIP}))])), "no such recording"),
        (order(json!([file(json!({"asset": null, "clip": clip(48_000, &[(CLIP, json!([1, 2]), 0.0)])}))])), "is missing"),
        (order(json!([])), "1 … 100 files"),
        (json!({"profile": "x", "title": "x", "files": []}), "no delivery profile x: there are EBU R 128 exchange"),
    ] {
        let found = place.reason(request);
        assert!(found.contains(reason), "{found}\nwanted: {reason}");
    }
    // A document that names no rate takes every rate that the layout checks know.
    let request = json!({"profile": "ATSC A/85 short-form", "title": "Spot", "files": [{"role": "mix", "layout": "stereo", "asset": OTHER_TAKE}]});
    assert_eq!(place.deliver(request).unwrap().manifest.files[0].sample_rate, 44_100);
}

#[test]
fn a_level_over_full_scale_is_a_fault() {
    let place = Place::new(&[Take::stereo(-3.0)]);
    let reason = place.reason(order(json!([{"role": "mix", "layout": "stereo", "clip": clip(48_000, &[(TAKE, json!([1, 2]), 6.0)])}])));
    assert!(reason.contains("samples are over full scale") && reason.contains("true_peak is"), "{reason}");
}

#[test]
fn a_source_that_changed_or_is_not_finished_is_refused() {
    let place = Place::new(&[Take::stereo(-23.0), Take { identifier: OTHER_TAKE, is_finished: false, ..Take::stereo(-23.0) }]);
    let mut bytes = std::fs::read(place.take()).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(place.take(), bytes).unwrap();
    assert!(place.reason(whole_take()).contains("its audio has changed"));
    assert!(place.reason(order(json!([{"role": "mix", "layout": "stereo", "asset": OTHER_TAKE}]))).contains("not finished"));
}

#[test]
fn a_whole_copy_is_used_when_another_one_is_damaged() {
    let mut place = Place::new(&[Take::stereo(-23.0)]);
    let damaged = place.folder.join("takes/damaged.wav");
    std::fs::write(&damaged, &std::fs::read(place.take()).unwrap()[..5000]).unwrap();
    place.takes.get_mut(&Uuid::parse_str(TAKE).unwrap()).unwrap().insert(0, damaged);
    assert!(place.deliver(whole_take()).is_ok());
}

#[test]
fn a_stop_leaves_nothing_and_the_next_start_clears_what_a_crash_left() {
    let place = Place::new(&[Take::stereo(-23.0)]);
    let asked = AtomicU32::new(0);
    let stop = || asked.fetch_add(1, Ordering::Relaxed) > 3;
    assert!(matches!(place.deliver_with(whole_take(), &DeliveryProfiles::delivered(), &stop), Err(Failure::Stopped)));
    place.assert_nothing();

    let work = place.out().join(".wbs-delivery");
    let left = work.join(format!("{TAKE}.unfinished"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("mix.wav"), "half").unwrap();
    std::fs::create_dir_all(work.join("of a person")).unwrap();
    // A folder without a manifest is no package, whatever it has.
    std::fs::create_dir_all(place.out().join("half a package")).unwrap();
    let depot = Depot::open(&place.out(), 0).unwrap();
    assert!(!left.exists() && work.join("of a person").exists());
    assert!(depot.packages().is_empty() && depot.package("half a package").is_err());
    assert!(Depot::open(&place.out(), 0).is_err(), "one Tap at a time");
}

#[test]
fn a_package_is_never_put_over_another_one() {
    let place = Place::new(&[Take::stereo(-23.0)]);
    let mut request = whole_take();
    request["title"] = json!("../Été {role}: a/b");
    let first = place.deliver(request.clone()).unwrap();
    let second = place.deliver(request).unwrap();
    assert_eq!(first.folder.parent(), Some(place.out().as_path()));
    assert!(second.folder.to_string_lossy().ends_with(" (2)"));
    assert!(first.manifest.files[0].name.contains("Été {role}_ a_b mix"), "{}", first.manifest.files[0].name);
    let depot = Depot::open(&place.out(), 0).unwrap();
    assert_eq!(depot.packages().iter().map(|package| package.uuid).collect::<Vec<_>>(), [second.manifest.uuid, first.manifest.uuid]);
    assert!(depot.package("../takes").is_err());
}

#[test]
fn a_changed_package_is_found() {
    let place = Place::new(&[Take::stereo(-23.0)]);
    let folder = place.deliver(whole_take()).unwrap().folder;
    let problems = |folder: &Path| verify(folder).unwrap().problems.join("; ");
    std::fs::write(folder.join("extra.txt"), "x").unwrap();
    assert_eq!(problems(&folder), "extra.txt: not in the manifest");
    std::fs::remove_file(folder.join("extra.txt")).unwrap();

    let change = |name: &str, change: &dyn Fn(&mut Vec<u8>)| {
        let path = folder.join(name);
        let mut bytes = std::fs::read(&path).unwrap();
        change(&mut bytes);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, bytes).unwrap();
    };
    let audio = "Harbour at night mix stereo.wav";
    change(audio, &|bytes| *bytes.last_mut().unwrap() ^= 1);
    assert_eq!(problems(&folder), format!("{audio}: changed since the package was made"));
    change(audio, &|bytes| *bytes.last_mut().unwrap() ^= 1);
    assert_eq!(problems(&folder), "");
    change(MANIFEST_NAME, &|bytes| bytes.push(b'\n'));
    assert!(problems(&folder).contains("does not have its checksum"));
    std::fs::remove_file(folder.join(audio)).unwrap();
    assert!(problems(&folder).contains("missing"));
}

#[test]
fn the_metadata_goes_along_without_rights() {
    let mut place = Place::new(&[Take::stereo(-23.0)]);
    let mut request = whole_take();
    request["metadata_of"] = json!(TAKE);
    assert!(place.reason(request.clone()).contains("no catalogue"));
    place.document = Ok("<ebucore:coreMetadata><ebucore:rights>all</ebucore:rights></ebucore:coreMetadata>".into());
    assert!(place.reason(request.clone()).contains("rights"));
    place.document = Ok("<ebucore:coreMetadata><ebucore:title/></ebucore:coreMetadata>".into());
    let delivered = place.deliver(request).unwrap();
    assert_eq!(*place.asked_types.lock().unwrap(), ["titles", "identifiers", "languages", "types"]);
    assert!(verify(&delivered.folder).unwrap().is_whole);
    assert_eq!(std::fs::read_to_string(delivered.folder.join("metadata.ebucore.xml")).unwrap(), place.document.clone().unwrap());
}

/// The numbers of the documents, written here again, so that a change of a target or of a profile is seen.
#[test]
fn the_delivered_profiles_have_the_numbers_of_their_documents() {
    let profiles = DeliveryProfiles::delivered();
    let limits = |name: &str| {
        let profile = profiles.named(name).unwrap();
        profiles.target(profile).unwrap().limits.iter().map(|limit| (limit.measure.clone(), limit.pass)).collect::<Vec<_>>()
    };
    let limit = |measure: &str, from: Option<f64>, to: f64| (measure.to_string(), [from, Some(to)]);
    assert_eq!(limits("EBU R 128 exchange"), [limit("integrated_loudness", Some(-23.2), -22.8), limit("true_peak", None, -1.0)]);
    assert_eq!(limits("EBU R 128 s1 short-form exchange"), [limit("integrated_loudness", Some(-23.2), -22.8), limit("maximum_short_term", None, -18.0), limit("true_peak", None, -1.0)]);
    assert_eq!(limits("ATSC A/85 short-form"), [limit("integrated_loudness", Some(-26.0), -22.0), limit("true_peak", None, -2.0)]);
    let told = |profile: &DeliveryProfile| (profile.sample_rate.as_ref().map(|rate| rate.value), profile.layouts.is_some());
    assert_eq!(profiles.profiles.iter().map(told).collect::<Vec<_>>(), [(Some(48_000), true), (Some(48_000), true), (None, false)]);
    assert!(profiles.profiles.iter().all(|profile| !profile.confirmed_by_owner), "the owner confirms them, not a program");
}

#[test]
fn a_wrong_value_in_an_edited_profile_is_refused() {
    let with = |name: &str, value: Value| {
        let mut profiles = serde_json::to_value(DeliveryProfiles::delivered()).unwrap();
        profiles["profiles"][0][name] = value;
        DeliveryProfiles::parse(&profiles.to_string()).map(|_| ())
    };
    let cited = |value: Value| json!({"value": value, "document": "test"});
    assert_eq!(with("audio_model", cited(json!("required"))), Ok(()));
    for (name, value, reason) in [
        ("metadata", cited(json!(["titles", "rights"])), "never goes into a package"),
        ("metadata", cited(json!([])), "at least one data type"),
        ("bit_depth", cited(json!(16)), "writes no other"),
        ("loudness", cited(json!("LOUD")), "no delivery target LOUD"),
        ("layouts", cited(json!(["quad"])), "layout quad"),
        ("file_name", cited(json!("{title}")), "file_name has"),
        ("file_name", cited(json!("../{role}")), "file_name has"),
        ("sample_rate", json!({"value": 48000, "document": " "}), "names its document"),
        ("samplerate", cited(json!(48000)), "unknown field"),
        ("name", json!("ATSC A/85 short-form"), "two profiles"),
    ] {
        let found = with(name, value).unwrap_err();
        assert!(found.contains(reason), "{found}");
    }
}

#[test]
fn a_date_is_written_as_the_calendar_has_it() {
    let at = |seconds: u64| header::date_and_time(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds));
    for (seconds, date, time) in [(0, "1970-01-01", "00:00:00"), (951_782_399, "2000-02-28", "23:59:59"), (951_782_400, "2000-02-29", "00:00:00"), (1_798_761_599, "2026-12-31", "23:59:59"), (4_107_542_400, "2100-03-01", "00:00:00")] {
        assert_eq!(at(seconds), (date.to_string(), time.to_string()));
    }
}
