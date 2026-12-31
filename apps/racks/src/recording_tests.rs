// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The blocks of four rack modules in a run that is the same each time, with noise as their source and KEY: each sample of
//! the outputs, its place and the state, compared with `tests/golden/recorded-blocks.json`
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! The modules: a trim (M425), a compressor (M466), a gate with a KEY (M467) and a crossover (M418). The test gives the
//! clock (wbs-pass-proof `TestClock`). A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p wbs-racks recorded`,
//! then commit the file. The whole recording: `WBS_RECORD_FILE=<file>`.

use super::{Waiting, Worker};
use crate::clerk::{Link, RackClerk, PLACES};
use crate::{Module, Shared};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wbs_pass_proof::{Noise, Recording, TestClock};
use wbs_rackio::block_loop::BlockWorker;
use wbs_rackio::lock;
use wbs_rackio::opener::Opener;

/// The time between two passes, and its frames at 48 kHz.
const STEP: Duration = Duration::from_millis(5);
const STEP_FRAMES: usize = 240;
/// The width of each source of the test, by its number.
const WIDTHS: [usize; 4] = [2, 1, 6, 2];

/// One test at a time: they share the clock and the sources.
pub(crate) static ONE_RACK: Mutex<()> = Mutex::new(());

/// Gives the name of source `source_index`.
pub(crate) fn source_name(source_index: usize) -> String {
    format!("test-rack-source-{}", source_index + 1)
}

/// One module with its sources, driven by the test.
pub(crate) struct Rack {
    pub(super) id: String,
    pub(crate) module: Shared,
    pub(super) worker: Worker<'static>,
    clerk: RackClerk,
    stop: Arc<AtomicBool>,
    pub(super) done: &'static AtomicBool,
    sources: Vec<Noise>,
    pub(super) recording: Recording,
    pass: usize,
}

/// Makes the worker of `module` with no opener thread, and its clerk.
fn start(id: &str, module: &Shared) -> (Worker<'static>, RackClerk, Arc<AtomicBool>, &'static AtomicBool) {
    let stop = Arc::new(AtomicBool::new(false));
    let done: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let source = lock(module).source.clone();
    let entry = Waiting { id: id.into(), module: module.clone(), source, stop: stop.clone() };
    let link = Arc::new(Link::default());
    let clerk = RackClerk::new(id, module, &stop, &link);
    (Worker::new(entry, done, Opener::new(PLACES), link, TestClock::now), clerk, stop, done)
}

impl Rack {
    /// Makes module `id`, on `source` and `key` ("": from itself).
    pub(crate) fn new(id: &str, source: &str, key: &str) -> Rack {
        TestClock::start_again();
        let mut sources: Vec<Noise> = WIDTHS.iter().enumerate().map(|(source_index, width)| Noise::new(&source_name(source_index), *width, 0.4)).collect();
        sources.iter_mut().for_each(|source| source.write(STEP_FRAMES)); // their places are the clock's
        let module: Shared = Arc::new(Mutex::new(Module::new(id).expect("a model")));
        (lock(&module).source, lock(&module).key) = (source.into(), key.into());
        lock(&module).insert.on = true;
        let (worker, clerk, stop, done) = start(id, &module);
        let prefix = if lock(&module).insert.dsp.ways() > 1 { "wbs-xov-".to_string() } else { crate::out_flow_id(id) };
        let mut rack = Rack { id: id.into(), module, worker, clerk, stop, done, sources, recording: Recording::new(&prefix), pass: 0 };
        rack.settle();
        rack
    }

    /// Points the module at another source, as `set_source` does: the old thread ends, and a new one starts.
    pub(super) fn connect(&mut self, source: &str) {
        self.stop.store(true, Ordering::Release);
        self.worker.pass();
        assert!(self.done.load(Ordering::Acquire));
        lock(&self.module).source = source.into();
        (self.worker, self.clerk, self.stop, self.done) = start(&self.id, &self.module);
        self.settle();
    }

    /// Lets the worker take what changed while the clock stands still.
    pub(super) fn settle(&mut self) {
        for _look in 0..3 {
            self.worker.rewire();
            self.look();
            self.recording.follow();
        }
        self.worker.rewire();
        self.recording.take();
    }

    /// Does one look of the opener thread. Why: the test has no thread, so that each run is the same.
    pub(super) fn look(&mut self) {
        self.worker.opener.desk().look(TestClock::now(), &mut self.clerk);
    }

    /// Changes the settings of the module.
    pub(super) fn set(&mut self, settings: Value) {
        lock(&self.module).insert.dsp.set(settings.as_object().expect("an object")).expect("good settings");
    }

    /// Sets the sidechain equaliser of the module.
    pub(super) fn set_sidechain(&mut self, sidechain: Value) {
        lock(&self.module).sidechain.take(&sidechain).expect("a good sidechain");
    }

    /// Moves the clock one step on, and writes each source.
    pub(super) fn feed(&mut self) {
        TestClock::advance(STEP);
        self.pass += 1;
        for (source_index, source) in self.sources.iter_mut().enumerate() {
            // Each source rests one pass in seven, another one each time, and gives its frames on the next.
            match (self.pass + source_index) % 7 {
                0 => {}
                1 => source.write(2 * STEP_FRAMES),
                _ => source.write(STEP_FRAMES),
            }
        }
    }

    /// Does `passes` recorded passes.
    pub(super) fn run(&mut self, passes: usize) {
        for _pass in 0..passes {
            self.feed();
            self.worker.pass();
            self.look();
            self.recording.take();
            self.recording.follow();
        }
    }

    /// Does `passes` passes with sound, and gives the frames that the module wrote in them.
    pub(crate) fn passes_with_sound(&mut self, passes: usize) -> u64 {
        let out = lock(&self.module).out.clone().expect("the output");
        let before = out.write_sequence();
        let mut head = out.write_head();
        let mut frames = 0;
        for _pass in 0..passes {
            self.feed();
            self.worker.pass();
            let new_head = out.write_head();
            frames += (new_head + out.buffer_length - head) % out.buffer_length;
            head = new_head;
        }
        assert!(passes < 7 || out.write_sequence() > before);
        frames as u64
    }

    /// Makes source `source_index` again, with `channels` channels, as its writer does.
    pub(super) fn make_again(&mut self, source_index: usize, channels: usize) {
        let before = std::mem::replace(&mut self.sources[source_index], Noise::new(&source_name(source_index), channels, 0.2));
        before.flow.close();
        self.sources[source_index].write(STEP_FRAMES);
    }

    /// Takes source `source_index` away.
    pub(super) fn take_away(&mut self, source_index: usize) {
        wbs_mxl::unregister_flow(&source_name(source_index));
        self.sources[source_index].flow.close();
    }

    /// Gives the digest of the outputs until now, and the module as GET /api/racks shows it, as text.
    fn result(&self) -> Value {
        json!({"flows": self.recording.digests(), "status": crate::json_of(&self.id, &self.module).to_string()})
    }
}

#[test]
fn the_recorded_blocks_are_the_same() {
    let _one = lock(&ONE_RACK);
    let mut results = Map::new();
    let mut recorded = Vec::new();

    let mut rack = Rack::new("M425.901", &source_name(0), "");
    rack.run(60);
    results.insert("trim".into(), rack.result());
    rack.connect(&source_name(2));
    rack.run(60);
    lock(&rack.module).insert.on = false;
    rack.run(20);
    results.insert("trim, another width, then out".into(), rack.result());
    recorded.push(rack);

    let mut rack = Rack::new("M466.901", &source_name(3), "");
    rack.run(100);
    results.insert("compressor".into(), rack.result());
    recorded.push(rack);

    let mut rack = Rack::new("M467.901", &source_name(0), &source_name(1));
    rack.run(60);
    lock(&rack.module).key_decibels = -12.0;
    rack.run(60);
    results.insert("gate with a key".into(), rack.result());
    recorded.push(rack);
    let mut rack = Rack::new("M467.902", &source_name(0), "");
    lock(&rack.module).key_decibels = 6.0;
    rack.run(60);
    results.insert("gate with its own key".into(), rack.result());
    recorded.push(rack);

    let mut rack = Rack::new("M418.901", &source_name(3), "");
    rack.run(60);
    results.insert("crossover".into(), rack.result());
    lock(&rack.module).insert.on = false;
    rack.run(20);
    rack.connect(&source_name(1));
    lock(&rack.module).insert.on = true;
    rack.run(40);
    results.insert("crossover, out, then another source".into(), rack.result());
    recorded.push(rack);

    if let Some(folder) = std::env::var_os("WBS_RECORD_FOLDER") {
        for rack in &recorded {
            std::env::set_var("WBS_RECORD_FILE", std::path::Path::new(&folder).join(&rack.id));
            rack.recording.write_file();
        }
    }
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/recorded-blocks.json");
    Recording::check(&golden, &Value::Object(results));
}
