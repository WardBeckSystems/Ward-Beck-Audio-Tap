// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The locks that a route holds while it answers: a slow reader of a large answer must not delay the audio of a module, or a
//! change of another one, and the answer is the one that was built under the lock before
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).

use super::*;
use crate::worker::recording_tests::{source_name, Rack, ONE_RACK};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The answer as it was built before, from the module itself, under its lock.
fn answer_under_the_lock(module: &Module, id: &str) -> Value {
    let decibels_of = |peaks: &[f32]| peaks.iter().map(|peak| if *peak > 1e-6 { (20.0 * peak.log10() * 10.0).round() / 10.0 } else { -120.0 }).collect::<Vec<_>>();
    let mut meters = module.insert.dsp.meters();
    if let Some(video) = &module.video_status {
        meters["video_alarm"] = json!(video["alarm"].as_str().is_some_and(|alarm| !alarm.is_empty()));
        meters["video"] = video.clone();
    }
    let mut told = json!({
        "id": id, "module": module.insert.module, "video": module.video, "on": module.insert.on, "source": module.source, "source_label": module.source_label,
        "keyed": module.insert.dsp.keyed(), "key": module.key, "key_label": module.key_label, "key_dbfs": decibels_of(&module.key_peak), "key_db": module.key_decibels,
        "sidechain": module.insert.dsp.keyed().then_some(module.sidechain.setting),
        "channels": module.channels, "rate": module.rate, "settings": module.insert.dsp.settings(), "meters": meters,
        "out_flow": module.out.as_ref().map(|flow| flow.flow_id.clone()), "out_label": module.out.as_ref().map(|flow| flow.label.clone()),
        "in_dbfs": decibels_of(&module.in_peak), "out_dbfs": decibels_of(&module.out_peak), "error": module.error,
    });
    // an equaliser tells of its A and B settings (pair.rs)
    if let Some(pair) = pair::told(&module.pair, module.insert.module, &module.insert.dsp.settings(), module.insert.on) {
        told["pair"] = pair;
    }
    told
}

/// Fills a module as one that runs: 64 channels, labels, a picture.
fn fill(module: &mut Module) {
    (module.source, module.source_label, module.key, module.key_label) = ("a-source".into(), "A SOURCE".into(), "a-key".into(), "A KEY".into());
    (module.channels, module.rate, module.key_decibels, module.error) = (MAXIMUM_CHANNELS, 48_000, -3.5, "an error".into());
    let peaks: Vec<f32> = (0..MAXIMUM_CHANNELS).map(|channel| channel as f32 / 64.0).collect();
    (module.in_peak, module.out_peak, module.key_peak) = (peaks.clone(), peaks, vec![0.25, 0.0]);
    module.video = video::Setting { source: "a-picture".into(), cover: "black".into() };
    module.video_status = Some(json!({"alarm": "late", "frames": 12}));
}

/// Puts module `id` into the racks. Why: the routes find it there, and the audio of the test runs through it.
fn put(id: &str, module: &Shared) {
    lock(state()).insert(id.into(), module.clone());
}

/// Takes the modules of the test out of the racks.
fn take_out(ids: &[String]) {
    lock(state()).retain(|id, _| !ids.contains(id));
}

/// Waits until `is_so`, at most 20 seconds. Why: a route that waits for ever must fail the test, not hold it.
fn comes_true(is_so: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if is_so() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    is_so()
}

/// Every model, as new and as one that runs, gives the text that it gave before, and in GET /api/racks too.
#[test]
fn the_answers_are_the_same() {
    for model in MODULES {
        let id = format!("{}.998", model.id);
        let module: Shared = Arc::new(Mutex::new(Module::new(&id).expect("a model")));
        assert_eq!(json_of(&id, &module).to_string(), answer_under_the_lock(&lock(&module), &id).to_string());
        fill(&mut lock(&module));
        let before = answer_under_the_lock(&lock(&module), &id).to_string();
        assert_eq!(json_of(&id, &module).to_string(), before);
        put(&id, &module);
        assert_eq!(status()["racks"][&id].to_string(), before);
        take_out(&[id]);
    }
}

/// While a reader waits for the lock of one module, it holds no other lock: the map is free for a change, and another
/// module does its passes.
#[test]
fn a_reader_that_waits_holds_up_nobody() {
    let _one = lock(&ONE_RACK);
    let held: Shared = Arc::new(Mutex::new(Module::new("AEC-1.997").expect("a model")));
    put("AEC-1.997", &held);
    let mut rack = Rack::new("M425.997", &source_name(0), "");
    put("M425.997", &rack.module);
    let holders = Arc::strong_count(&held);
    let guard = lock(&held);
    std::thread::scope(|scope| {
        let reader = scope.spawn(status);
        // The reader has its own list of the modules now, and comes to the held one.
        let has_its_list = comes_true(|| Arc::strong_count(&held) > holders);
        let map_is_free = comes_true(|| state().try_lock().is_ok());
        let frames = rack.passes_with_sound(50);
        let still_waits = !reader.is_finished();
        drop(guard);
        let answer = reader.join().expect("the reader ends");
        assert!(has_its_list && map_is_free && still_waits, "list {has_its_list}, map {map_is_free}, waits {still_waits}");
        assert!(frames > 4000, "{frames} frames");
        assert_eq!(answer["racks"]["M425.997"]["channels"], 2);
    });
    take_out(&["AEC-1.997".into(), "M425.997".into()]);
}

/// The passes of a module go on while a very large answer is built, and more than one of them in one answer.
#[test]
fn passes_go_on_while_a_very_large_answer_is_built() {
    let _one = lock(&ONE_RACK);
    let ids: Vec<String> = (300..700).map(|copy| format!("M462B.{copy}")).collect();
    for id in &ids {
        let module: Shared = Arc::new(Mutex::new(Module::new(id).expect("a model")));
        fill(&mut lock(&module));
        put(id, &module);
    }
    let mut rack = Rack::new("M425.996", &source_name(0), "");
    put("M425.996", &rack.module);
    let (passes, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            for _answer in 0..20 {
                let before = passes.load(Ordering::Acquire);
                assert!(status()["racks"].as_object().is_some_and(|racks| racks.len() > ids.len()));
                most.fetch_max(passes.load(Ordering::Acquire) - before, Ordering::AcqRel);
            }
        });
        while !reader.is_finished() {
            rack.passes_with_sound(1);
            passes.fetch_add(1, Ordering::AcqRel);
        }
        reader.join().expect("the reader ends");
    });
    let most = most.into_inner();
    take_out(&ids);
    take_out(&["M425.996".into()]);
    assert!(most >= 5, "at most {most} passes in one answer");
}

/// How long the lock of a module is held for one answer, before and now. It proves nothing: it prints.
/// `cargo test --release -p wbs-racks lock_time -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn lock_time() {
    for id in ["M425", "M462B", "CM-14", "M404F"] {
        let mut module = Module::new(id).expect("a model");
        fill(&mut module);
        if id == "M404F" {
            let coefficients = (1..=16_384).map(|tap| format!("{:e}", 1.0 / f64::from(tap))).collect::<Vec<_>>().join(" ");
            module.insert.dsp.set(json!({"coefs": coefficients}).as_object().expect("an object")).expect("an import");
        }
        let middle = |work: &dyn Fn()| {
            let mut times: Vec<Duration> = (0..500).map(|_| { let start = Instant::now(); work(); start.elapsed() }).collect();
            times.sort();
            times[250]
        };
        let before = middle(&|| drop(std::hint::black_box(answer_under_the_lock(&module, id))));
        let now = middle(&|| std::mem::forget(std::hint::black_box(module.snapshot())));
        println!("MEASURED {id}: the lock was held for {before:?}, now for {now:?}");
    }
}
