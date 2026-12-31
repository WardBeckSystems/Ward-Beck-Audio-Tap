// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Matched playing from stored profiles: what comes out of the player is measured again by the same profile code.

mod common;

use common::{profile_of_bytes, programme, read, value, wave_bytes, write, Folder, Written};
use wbs_audio_profile::{profile_file, read_profile, store_profile, Options, Profile};
use wbs_fault_detectors::matched::{common_loudness, measure_stereo, Match, TARGET_LOUDNESS, TRUE_PEAK_CEILING};

const RATE: u32 = 48_000;
/// The largest difference between two loudnesses that are called equal, LU (Loudness Units).
const EQUAL: f64 = 0.1;

/// A take whose level moves, with hard peaks.
fn dynamic() -> Vec<f64> {
    programme(RATE, 20, 3)
}

/// The same take, pushed 20 decibels into a clipper: loud and flat.
fn limited() -> Vec<f64> {
    dynamic().iter().map(|sample| (sample * 10.0).clamp(-0.8, 0.8)).collect()
}

fn stereo_file(samples: &[f64]) -> Vec<u8> {
    wave_bytes(&[samples.to_vec(), samples.to_vec()], RATE, Written::Float32, None)
}

/// Measures the file and keeps its profile, as the background worker does.
fn stored(folder: &Folder, name: &str, bytes: &[u8]) -> Profile {
    let profile = profile_file(&write(folder, name, bytes), &Options::default()).unwrap();
    store_profile(&folder.0, &profile).unwrap();
    read_profile(&folder.0, &profile.audio_sha256).unwrap().unwrap()
}

/// Plays stereo audio with the gain of `matched`, and measures what comes out.
fn output(samples: &[f64], matched: Match) -> Profile {
    let gain = 10f64.powf(matched.gain_decibels / 20.0);
    let played: Vec<f64> = samples.iter().map(|sample| sample * gain).collect();
    profile_of_bytes(&stereo_file(&played), &Options::default()).unwrap()
}

#[test]
fn a_limited_and_a_dynamic_take_play_equally_loud() {
    let folder = Folder::new();
    let takes = [limited(), dynamic()];
    let files = [stereo_file(&takes[0]), stereo_file(&takes[1])];
    let profiles = [stored(&folder, "limited.wav", &files[0]), stored(&folder, "dynamic.wav", &files[1])];
    let levels = profiles.each_ref().map(|profile| profile.stereo_levels(&profile.audio_sha256).unwrap());
    assert!(levels[0].loudness > levels[1].loudness + 10.0, "the files must differ: {levels:?}");
    // the highest peak keeps the dynamic take under this loudness, so both play at the lower one
    let wanted = levels[1].loudness + 30.0;
    let common = common_loudness(levels, wanted);
    assert!(common < wanted && levels[1].matched_to(wanted).held_by_peak);
    for loudness in [TARGET_LOUDNESS.min(common), common] {
        for (take, levels) in takes.iter().zip(levels) {
            let output = output(take, levels.matched_to(loudness));
            assert!((value(&output, "integrated_loudness") - loudness).abs() < EQUAL, "{loudness}: {output:?}");
            assert!(value(&output, "true_peak") <= TRUE_PEAK_CEILING + 0.01, "{:?}", output.measure("true_peak"));
        }
    }
    assert_eq!([read(&folder.0.join("limited.wav")), read(&folder.0.join("dynamic.wav"))], files, "the files stay as they were");
}

/// The players measure the audio in their memory; the profile measures the file. Both must give one number.
#[test]
fn the_players_and_the_profile_measure_the_same() {
    for take in [limited(), dynamic()] {
        let profile = profile_of_bytes(&stereo_file(&take), &Options::default()).unwrap();
        let of_file = profile.stereo_levels(&profile.audio_sha256).unwrap();
        let of_memory = measure_stereo(take.len(), RATE, |place| f64::from(take[place / 2] as f32)).unwrap();
        assert!((of_file.loudness - of_memory.loudness).abs() < 0.05 && (of_file.true_peak - of_memory.true_peak).abs() < 0.001, "{of_file:?} {of_memory:?}");
    }
}

/// A mono file counts one channel, but two loudspeakers play it.
#[test]
fn a_mono_file_is_matched_as_it_is_heard() {
    let take = dynamic();
    let profile = profile_of_bytes(&wave_bytes(std::slice::from_ref(&take), RATE, Written::Float32, None), &Options::default()).unwrap();
    let matched = profile.stereo_levels(&profile.audio_sha256).unwrap().matched_to(-30.0);
    assert!((value(&output(&take, matched), "integrated_loudness") + 30.0).abs() < EQUAL);
}

#[test]
fn a_file_that_changed_since_its_measurement_has_no_levels() {
    let folder = Folder::new();
    let profile = stored(&folder, "take.wav", &stereo_file(&dynamic()));
    let changed = profile_of_bytes(&stereo_file(&limited()), &Options::default()).unwrap();
    assert!(read_profile(&folder.0, &changed.audio_sha256).unwrap().is_none(), "the changed file has no stored profile");
    assert!(profile.stereo_levels(&changed.audio_sha256).unwrap_err().contains("changed"));
}

#[test]
fn a_profile_that_does_not_fit_gives_the_reason() {
    let reason = |profile: &Profile| profile.stereo_levels(&profile.audio_sha256).unwrap_err();
    let silent = profile_of_bytes(&stereo_file(&vec![0.0; 48_000]), &Options::default()).unwrap();
    assert!(reason(&silent).contains("-70 LUFS"), "{}", reason(&silent));
    let six = vec![dynamic(); 6];
    let surround = profile_of_bytes(&wave_bytes(&six, RATE, Written::Integer16, Some(0x3F)), &Options::default()).unwrap();
    assert!(reason(&surround).contains("6 channels"), "{}", reason(&surround));
    let mut old = profile_of_bytes(&stereo_file(&dynamic()), &Options::default()).unwrap();
    old.tool.engine += 1;
    assert!(reason(&old).contains("engine"), "{}", reason(&old));
}
