// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work of a rack module that is not for its audio thread: its output flow, the flows of a crossover's ways, the labels
//! and the error text. It runs on the opener thread of the module (wbs_rackio opener.rs).
//!
//! Why a separate file: worker.rs is the audio loop, which opens no file and allocates nothing
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).

use crate::{model_of, out_flow_id, word, Shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use wbs_mxl::{engine, CommitWatch, MxlFlow};
use wbs_rackio::opener::{Clerk, Tried};
use wbs_rackio::{lock, Reader, MAXIMUM_CHANNELS, RING_SECONDS};

/// The places of a module in its opener.
pub(crate) const SOURCE: usize = 0;
pub(crate) const KEY: usize = 1;
pub(crate) const PLACES: usize = 2;

/// One hand at a time on the output flows of the modules.
///
/// Why: a module that gets a new source has a new thread while the old one can still be at work, and both write the same
/// flow id.
static OUTPUTS: Mutex<()> = Mutex::new(());

/// What the audio thread of a module and its clerk share, beside the module.
#[derive(Default)]
pub(crate) struct Link {
    /// The source is not there: the audio thread ends, and the module goes back on the watch of the missing sources.
    pub(crate) is_missing: AtomicBool,
    /// The commits of the source (Tap #30). Why here: a watch is a map of a file, so the clerk opens it and closes it.
    pub(crate) watch: Mutex<Option<Arc<CommitWatch>>>,
    /// The flows of a split module's ways. The audio thread writes them under this lock.
    pub(crate) ways: Mutex<Vec<Arc<MxlFlow>>>,
}

impl Link {
    /// Removes the ways' flows from the MXL (Media eXchange Layer) pool. Why: a stopped crossover leaves no flow to patch.
    pub(crate) fn close_ways(&self) {
        let closed = std::mem::take(&mut *lock(&self.ways));
        closed.iter().for_each(|flow| close(flow));
    }
}

/// The clerk of one module's thread.
pub(crate) struct RackClerk {
    id: String,
    module: Shared,
    /// Set when the module gets another source (or none): this clerk then makes no flow any more.
    stop: Arc<AtomicBool>,
    link: Arc<Link>,
    /// The label, the channels and the rate of the source that was opened last.
    source: Option<(String, usize, u32)>,
}

impl RackClerk {
    pub(crate) fn new(id: &str, module: &Shared, stop: &Arc<AtomicBool>, link: &Arc<Link>) -> RackClerk {
        RackClerk { id: id.to_string(), module: module.clone(), stop: stop.clone(), link: link.clone(), source: None }
    }

    /// Makes the output fit the source that was opened, or tells what is wrong with it.
    fn settle_source(&mut self, entry: &mut Tried) {
        let Some(opened) = &entry.reader else {
            self.link.is_missing.store(true, Ordering::Release);
            return;
        };
        if !(1..=MAXIMUM_CHANNELS).contains(&opened.channels()) {
            lock(&self.module).error = format!("{} has {} channels (1 … {MAXIMUM_CHANNELS})", entry.source, opened.channels());
            entry.reader = None;
            return;
        }
        // A flow with no ring has no header to watch. The reader is a want, so its ring comes now.
        if let Reader::Own(flow) = opened {
            flow.birth();
        }
        let watch = opened.watch().map(Arc::new);
        *lock(&self.link.watch) = watch;
        open_output(&self.id, &self.module, opened, &self.stop);
        self.source = Some((opened.label(), opened.channels(), opened.rate()));
    }

    /// Notes the label of the KEY flow that was opened, or tells that it is not there.
    fn settle_key(&self, entry: &mut Tried) {
        entry.reader.take_if(|candidate| !(1..=MAXIMUM_CHANNELS).contains(&candidate.channels()));
        let mut locked = lock(&self.module);
        match &entry.reader {
            Some(opened) => locked.key_label = opened.label(),
            None => locked.error = format!("KEY {}: not found (keying from itself)", entry.source),
        }
    }

    /// Fits the ways' flows to the number of ways of the module and to the width and the rate of its source, labelled
    /// `<source label>.Way<k>`. A flow that fits stays. A module that does not split has none.
    ///
    /// Why: the ways follow the source (any width, any rate) and the WAYS knob.
    fn fit_ways(&self) {
        let Some((source_label, channel_count, rate)) = &self.source else { return };
        let way_count = Some(lock(&self.module).insert.dsp.ways()).filter(|way_count| *way_count > 1).unwrap_or(0);
        let fits = |flow: &MxlFlow, index: usize| index < way_count && flow.channel_count == *channel_count && flow.sample_rate == *rate;
        let kept = {
            let ways = lock(&self.link.ways);
            ways.iter().enumerate().take_while(|(index, flow)| fits(flow, *index)).count()
        };
        let closed: Vec<Arc<MxlFlow>> = {
            let mut ways = lock(&self.link.ways);
            let first = kept.min(ways.len()); // a worker that was stopped meanwhile took all of them
            ways.drain(first..).collect()
        };
        closed.iter().for_each(|flow| close(flow));
        if kept == way_count {
            return;
        }
        for way in kept + 1..=way_count {
            let flow = make_flow(&way_flow_id(&self.id, way), &format!("{source_label}.Way{way}"), *channel_count, *rate);
            let mut ways = lock(&self.link.ways);
            if self.stop.load(Ordering::Acquire) {
                drop(ways);
                close(&flow);
                return;
            }
            ways.push(flow);
        }
        wbs_log::information("racks", &format!("{}: writing {way_count} ways ({channel_count} ch, {rate} Hz) as {}", self.id, way_flow_id(&self.id, 1).trim_end_matches("-1")));
    }
}

impl Clerk for RackClerk {
    fn settle(&mut self, tried: &mut [Tried]) {
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        for entry in tried.iter_mut().filter(|entry| entry.is_new) {
            if entry.place == SOURCE { self.settle_source(entry) } else { self.settle_key(entry) }
        }
        self.fit_ways();
    }
}

/// Gives the flow id of way `k` (1-based) of split module `id`: wbs-xov-<n>-<k>. Why: the zones and the router find
/// a crossover's ways by these ids (issue #127: "2…6 output flows named wbs-xov-<n>-<way>").
pub fn way_flow_id(id: &str, way: usize) -> String {
    let (module, console) = id.split_once('@').unwrap_or((id, ""));
    let copy_number = module.split_once('.').and_then(|(_, copy_text)| copy_text.parse::<usize>().ok()).unwrap_or(1);
    let console = if console.is_empty() { String::new() } else { format!("-at-{}", console.to_ascii_lowercase()) };
    format!("wbs-xov-{copy_number}-{way}{console}")
}

/// Makes and registers the flow `id`.
fn make_flow(id: &str, label: &str, channel_count: usize, rate: u32) -> Arc<MxlFlow> {
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), id, label, rate, channel_count, rate as usize * RING_SECONDS, 256, "rack"));
    wbs_mxl::register_flow(flow.clone());
    flow
}

fn close(flow: &MxlFlow) {
    wbs_mxl::unregister_flow(&flow.flow_id);
    flow.close();
}

/// Removes the module's output flow from the MXL pool and clears its channels and peaks.
///
/// Why: a module with no source must not leave an old flow that the router or the meters can still patch.
pub(crate) fn close_output(module: &Shared) {
    let _one = lock(&OUTPUTS);
    take_output_away(module);
}

/// Does the work of `close_output`. The audio thread writes under the lock of the module, so it never writes a flow that was
/// taken out here.
fn take_output_away(module: &Shared) {
    let out = {
        let mut locked = lock(module);
        locked.channels = 0;
        locked.in_peak.clear();
        locked.out_peak.clear();
        locked.out.take()
    };
    if let Some(flow) = out {
        close(&flow);
    }
}

/// Opens the module's output flow: as many channels as its source, at the source's rate, with the label
/// "<source label>.<word>". It keeps the flow when nothing changed, and makes none when `stop` is set.
///
/// Why: the output follows the source, so that the module works for any width and any rate.
fn open_output(id: &str, module: &Shared, reader: &Reader, stop: &AtomicBool) {
    let _one = lock(&OUTPUTS);
    if stop.load(Ordering::Acquire) {
        return;
    }
    let (channel_count, rate) = (reader.channels(), reader.rate());
    // a console's module says so: "<console> <module> <source>.<word>"
    let label = match id.split_once('@') {
        Some((module_id, console)) => format!("{console} {module_id} {}.{}", reader.label(), word(model_of(id))),
        None => format!("{}.{}", reader.label(), word(model_of(id))),
    };
    {
        let mut locked = lock(module);
        locked.source_label = reader.label();
        if locked.out.as_ref().is_some_and(|flow| flow.channel_count == channel_count && flow.sample_rate == rate && flow.label == label) {
            return;
        }
    }
    take_output_away(module);
    let flow = make_flow(&out_flow_id(id), &label, channel_count, rate);
    wbs_log::information("racks", &format!("{id}: writing {} ({channel_count} ch, {rate} Hz) as '{label}'", flow.flow_id));
    let mut locked = lock(module);
    locked.channels = channel_count;
    locked.rate = rate;
    locked.out = Some(flow);
}
