// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The worker of the router: the audio thread that sums the routed inputs into each destination flow.
//!
//! Why a separate file: the audio loop is one job, apart from the route table and its store. `start` in lib.rs
//! starts `worker` on its own thread. The sum itself is `mix_block` (mix.rs).
//! One pass of the loop is `Worker::pass`, with the time given by the caller: pass_tests.rs drives it
//! (Ward-Beck-Audio-Tap#129).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::block_loop::{self, BlockWorker};
use wbs_rackio::pace::{loud64, Pace, MIXER_REST};
use wbs_rackio::dropouts::Counts;
use wbs_rackio::{peaks_of_double_samples, Reader, MAXIMUM_BLOCK, MAXIMUM_CHANNELS, RING_SECONDS};

use crate::discovery::{Discovery, Mail, Wanted};
use crate::mix::factor_of;
use crate::{apply_gain, is_return, label_of, mix_into, output_flow_id, router, Output, Router, DESTINATIONS, PLACES, SAMPLE_RATE, REVISION, TICK_MILLISECONDS};

/// An input whose head stands still this long is stalled: it no longer clocks its outputs, and it gives silence. Why: as
/// the mixers (wbs_rackio::lead), longer than the 40 millisecond chunks of a browser (Ward-Beck-Audio-Tap#116).
const STALL: Duration = Duration::from_millis(60);
/// The most frames that an output catches up without a jump: one block, and what waited while an input was found to be
/// stalled. Why: a jump would leave a gap in the other inputs.
const CATCH_UP: u64 = MAXIMUM_BLOCK as u64 + SAMPLE_RATE as u64 * STALL.as_millis() as u64 / 1000;

/// Gives the absolute sample index (TAI (International Atomic Time), at 48 kHz) of the write head of a ring. The position in a ring is its time,
/// so the head is as far behind now as its position is behind the position of the clock.
///
/// Why: the worker writes each output at the sample index of its inputs (0 samples of latency).
fn head_absolute(now_absolute: u64, position: usize, ring_length: usize) -> u64 {
    let length = ring_length.max(1) as u64;
    let behind = (now_absolute % length + length - position as u64) % length;
    // A head ahead of the clock (a writer that stamps the future) counts as now.
    now_absolute - if behind > length / 2 { 0 } else { behind }
}

/// The write state of one destination in the worker, with its buffers kept from pass to pass.
///
/// Why: each destination writes from its own next sample index. Its buffers are reused, so a pass does not allocate
/// (docs/ELASTIC-DSP.md R4, Tap #17).
struct Flowing {
    flow: Option<Arc<MxlFlow>>,
    /// The next sample index to write (0: not started).
    next: u64,
    /// The held peak of each channel. Why: the status gives the level in dBFS.
    held: Vec<f32>,
    /// One block of each input, read into these buffers.
    blocks: Vec<Vec<Vec<f32>>>,
    /// The sum, `width` channels.
    mixed: Vec<Vec<f64>>,
    /// The gain factor at the end of the last block (None: nothing written yet). Why: a change ramps from it.
    gain: Option<f64>,
    /// The error text of this pass, built here and copied to the state only when it changed.
    error: String,
}

/// Why a named source is silent when its input is narrower than its first channel. A fixed text: the pass must not allocate.
pub(crate) const TOO_FEW_CHANNELS: &str = "the input has too few channels for the first channel of this source";

/// Writes why a named source is silent when its narrowest open input (`narrowest`) does not reach its first channel.
/// An error that is there already stays. Why: the pass says it one time, and allocates nothing.
fn note_too_few_channels(output: &Output, error: &mut String, narrowest: Option<usize>) {
    let too_few = narrowest.is_some_and(|channels| channels <= output.first_channel);
    if output.first_channel > 0 && error.is_empty() && too_few {
        error.push_str(TOO_FEW_CHANNELS);
    }
}

/// Makes a block start at the channel `first_channel` of its input (microphone 5 of an eight-channel box). The channels
/// before it go to the end, silent. Why: a named source starts at a chosen channel; the Vecs change places, so nothing
/// is allocated.
fn start_at_first_channel(block: &mut [Vec<f32>], first_channel: usize) {
    if first_channel == 0 {
        return;
    }
    let shift = first_channel.min(block.len());
    block.rotate_left(shift);
    let kept_channels = block.len() - shift;
    for channel in block.iter_mut().skip(kept_channels) {
        channel.fill(0.0);
    }
}

/// One open input of the router: its reader, and what its head did lately.
/// Why: the head is read once per pass for all the destinations that take the input.
struct Open {
    reader: Reader,
    /// The ring position of the head at the last look (None: not looked at yet).
    position: Option<usize>,
    /// The absolute sample index of the head when it last moved. Why: the ring position of a head that stands still
    /// comes round again each ring length, so its time cannot be told from the position later.
    head: u64,
    /// When the head last moved (None: not seen to move yet, or stalled).
    moved: Option<Instant>,
    /// The first sample that may be heard. Why: what is in the ring before an input came back is old audio.
    fresh_from: u64,
}

impl Open {
    fn new(reader: Reader) -> Open {
        Open { reader, position: None, head: 0, moved: None, fresh_from: u64::MAX }
    }

    /// Notes the ring position of the head at this pass. An input is live once its head moves, until it stands still
    /// for `STALL`. A ring that nobody was seen to write is not live: it can hold audio of any age.
    fn look(&mut self, position: usize, now_absolute: u64, now: Instant) {
        let head = head_absolute(now_absolute, position, self.reader.ring_length());
        match self.position.replace(position) {
            None => self.head = head,
            Some(before) if before != position => {
                if self.moved.is_none() {
                    self.fresh_from = head;
                }
                (self.head, self.moved) = (head, Some(now));
            }
            Some(_) => self.moved = self.moved.filter(|moved| now.duration_since(*moved) < STALL),
        }
    }

    /// Gives the samples of the `frame_count` from `start` that this input has and that may be heard.
    fn heard_range(&self, start: u64, frame_count: usize) -> std::ops::Range<usize> {
        let offset = |index: u64| index.saturating_sub(start).min(frame_count as u64) as usize;
        offset(self.fresh_from)..offset(self.head)
    }
}

/// Gives what `shared` guards when nothing holds it now. Why: the audio thread waits for no lock (WardBeckSystems/WBSps.ca-Site-building-tools#64).
fn free<Guarded>(shared: &Mutex<Guarded>) -> Option<MutexGuard<'_, Guarded>> {
    match shared.try_lock() {
        Ok(locked) => Some(locked),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Gives the MXL (Media eXchange Layer) flow of destination `destination` with `channel_count` channels. It opens or opens again the flow when the width changes.
/// The label is made only for a new flow. Why: an output is as wide as its widest input; a pass must not allocate.
fn ensure_output(destination: usize, channel_count: usize, label: impl FnOnce() -> String, current: &mut Option<Arc<MxlFlow>>) -> Arc<MxlFlow> {
    if let Some(flow) = current {
        if flow.channel_count == channel_count {
            return flow.clone();
        }
        wbs_mxl::unregister_flow(&flow.flow_id);
        flow.close();
    }
    let mxl_engine = engine();
    let id = output_flow_id(destination);
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), &id, &label(), SAMPLE_RATE, channel_count, SAMPLE_RATE as usize * RING_SECONDS, 256, "router"));
    wbs_mxl::register_flow(flow.clone());
    wbs_log::information("router", &format!("writing {id} ({channel_count} ch)"));
    *current = Some(flow.clone());
    flow
}

/// What the worker keeps from one pass to the next.
///
/// Why: one pass of the loop is one call (`pass`), so a test drives it with its own route table and its own time
/// (Ward-Beck-Audio-Tap#129).
pub(crate) struct Worker {
    /// The route table that the passes read, and write the status into.
    table: &'static Mutex<Router>,
    /// The revision of the copy of the routes in `outputs` (0: not copied yet).
    revision: u64,
    outputs: Vec<Output>,
    readers: HashMap<String, Open>,
    /// Why each routed flow that is not open could not be opened, as the discovery last told.
    missing: HashMap<String, String>,
    /// The thread that opens and closes the inputs, and the mailbox to it.
    discovery: Arc<Discovery>,
    /// The readers that are let go, until the discovery takes them.
    retired: Vec<Reader>,
    /// The routes changed and the discovery does not have the new list yet.
    routes_changed: bool,
    flows: Vec<Flowing>,
    /// The inputs that gave no head at this pass.
    gone: Vec<String>,
    dropouts: &'static Counts,
}

impl Worker {
    /// Makes a worker that has not looked at the routes of `table` yet. `dropouts` takes the counts of its passes.
    pub(crate) fn new(table: &'static Mutex<Router>, dropouts: &'static Counts) -> Worker {
        Worker {
            table,
            revision: 0,
            outputs: Vec::new(),
            // With room for one input of each destination, so that an input that comes makes no room on the audio thread.
            readers: HashMap::with_capacity(DESTINATIONS),
            missing: HashMap::with_capacity(DESTINATIONS),
            discovery: Arc::new(Discovery::new()),
            retired: Vec::with_capacity(DESTINATIONS),
            routes_changed: false,
            flows: (0..PLACES)
                .map(|_| Flowing { flow: None, next: 0, held: Vec::new(), blocks: Vec::new(), mixed: Vec::new(), gain: None, error: String::new() })
                .collect(),
            gone: Vec::new(),
            dropouts,
        }
    }

    /// Gives the output flow of destination `destination` (from 1), when the worker writes it.
    #[cfg(test)]
    pub(crate) fn output(&self, destination: usize) -> Option<Arc<MxlFlow>> {
        self.flows[destination - 1].flow.clone()
    }

    /// Gives the discovery of this worker, for its thread.
    pub(crate) fn discovery(&self) -> Arc<Discovery> {
        self.discovery.clone()
    }

    /// Takes `reader` as the open input `flow_id`. Why: a test has no finder of other writers' flows.
    #[cfg(test)]
    pub(crate) fn hold_input(&mut self, flow_id: &str, reader: Reader) {
        self.readers.insert(flow_id.to_string(), Open::new(reader));
    }

    /// Meets the discovery, when it does not hold the mailbox now: takes the readers it opened and why others are not
    /// open, gives it the routes after a change and the readers that were let go, and wakes it when it has work.
    /// A pass with nothing new allocates nothing here, and so does one that lets an input go and takes it again.
    fn meet_discovery(&mut self) {
        let Worker { discovery, outputs, readers, missing, retired, routes_changed, .. } = self;
        let Some(mut mail) = free(&discovery.mail) else { return };
        let mut work = false;
        let Mail { opened, retired_texts, .. } = &mut *mail;
        // A text that is not kept goes back to the discovery: a free is work that this thread must not do.
        for (flow_id, reader) in opened.drain(..) {
            match reader {
                Some(reader) if outputs.iter().any(|output| output.inputs.contains(&flow_id)) => {
                    retired_texts.extend(missing.remove_entry(&flow_id).into_iter().flat_map(|(flow_id, why)| [flow_id, why]));
                    if let Some(open) = readers.get_mut(&flow_id) {
                        // An input that its writer made again takes the place of the old reader.
                        retired.push(std::mem::replace(open, Open::new(reader)).reader);
                        retired_texts.push(flow_id);
                    } else {
                        readers.insert(flow_id, Open::new(reader));
                    }
                }
                Some(reader) => {
                    retired.push(reader);
                    retired_texts.push(flow_id);
                }
                None => {
                    if let Some((kept, open)) = readers.remove_entry(&flow_id) {
                        retired.push(open.reader);
                        retired_texts.push(kept);
                    }
                    retired_texts.push(flow_id);
                }
            }
        }
        work |= !retired_texts.is_empty();
        missing.extend(mail.failed.drain(..));
        work |= !retired.is_empty();
        if *routes_changed {
            let mut before = std::mem::take(&mut mail.wanted);
            for flow_id in outputs.iter().flat_map(|output| &output.inputs) {
                if mail.wanted.iter().any(|wanted| &wanted.flow_id == flow_id) {
                    continue;
                }
                // A flow that stays routed keeps the time of its last try.
                let wanted = match before.iter().position(|wanted| &wanted.flow_id == flow_id) {
                    Some(index) => before.swap_remove(index),
                    None => Wanted { flow_id: flow_id.clone(), ..Wanted::default() },
                };
                mail.wanted.push(wanted);
            }
            missing.retain(|flow_id, _| mail.wanted.iter().any(|wanted| &wanted.flow_id == flow_id));
            *routes_changed = false;
            work = true;
        }
        for wanted in mail.wanted.iter_mut() {
            let open = readers.get(&wanted.flow_id);
            let (held, stalled) = (open.is_some(), open.is_some_and(|open| open.moved.is_none()));
            if wanted.held && !held {
                // Let go: look for it at once.
                wanted.tried = None;
                wanted.told.clear();
                work = true;
            }
            if !held {
                wanted.own = None;
            }
            // A flow of this process that stalls: the discovery asks if its writer made it again.
            work |= stalled && !wanted.stalled && wanted.own.is_some();
            (wanted.held, wanted.stalled) = (held, stalled);
        }
        mail.retired.append(retired);
        drop(mail);
        if work {
            discovery.wake();
        }
    }

    /// Does one pass: it takes the inputs that the discovery opened, sums them into each destination and writes the levels into the
    /// route table. `now_revision` is the revision of the table, `now_absolute` the sample index of the media clock and
    /// `now` the same instant for the waits. Gives true when sound went through.
    ///
    /// Why: the user, 2026-12-06: "it shall map as close to 0 latency ... the in to the out". The pass writes at the
    /// sample index of the inputs, so a route change sounds as soon as the
    /// discovery has opened its inputs.
    pub(crate) fn pass(&mut self, now_revision: u64, now_absolute: u64, now: Instant) -> bool {
        let Worker { table, revision, outputs, readers, retired, routes_changed, .. } = self;
        // The pass never waits for the table: while a request holds it, the old routes go on for this pass.
        if now_revision != *revision {
            if let Some(locked) = free(table) {
                *revision = now_revision;
                *outputs = locked.outputs.clone();
                drop(locked);
                retired.extend(readers.extract_if(|flow_id, _| !outputs.iter().any(|output| output.inputs.contains(flow_id))).map(|(_, open)| open.reader));
                *routes_changed = true;
            }
        }
        self.meet_discovery();
        let Worker { table, outputs, readers, missing, retired, flows, gone, dropouts, .. } = self;
        let mut heard = false;
        for (flow_id, open) in readers.iter_mut() {
            match open.reader.head() {
                Some(position) => open.look(position, now_absolute, now),
                None => gone.push(flow_id.clone()),
            }
        }
        retired.extend(gone.drain(..).filter_map(|flow_id| readers.remove(&flow_id)).map(|open| open.reader));
        for (index, output) in outputs.iter().enumerate() {
            let flowing = &mut flows[index];
            flowing.error.clear();
            for flow_id in &output.inputs {
                if let Some(why) = missing.get(flow_id).filter(|_| !readers.contains_key(flow_id)) {
                    if !flowing.error.is_empty() {
                        flowing.error.push_str("; ");
                    }
                    flowing.error.push_str(why);
                }
            }
            let open_inputs = || output.inputs.iter().filter_map(|flow_id| readers.get(flow_id));
            // A named source whose input is narrower than its first channel is silent, and says why.
            note_too_few_channels(output, &mut flowing.error, open_inputs().map(|open| open.reader.channels()).min());
            // The discovery has not answered yet for a routed input: it is not open and not told as missing. Until then
            // the destination keeps its flow and its width. Why: a change of input would close an insert return, or make
            // an output narrow, and then make the flow again a few passes later.
            let waiting = output.inputs.iter().any(|flow_id| !readers.contains_key(flow_id) && !missing.contains_key(flow_id));
            // The output goes as far as its slowest live input has written. With no live input, it writes silence on the
            // clock. A stalled input holds nothing back (Ward-Beck-Audio-Tap#116).
            let end = open_inputs().filter(|open| open.moved.is_some()).map(|open| open.head).min().unwrap_or(now_absolute);
            // A stalled input keeps its width. Why: a new width makes the output flow again.
            let kept = flowing.flow.as_ref().filter(|_| waiting).map(|flow| flow.channel_count);
            // A named source has a fixed width (sources.rs): a change of its input never makes its flow again.
            let named_source = index >= DESTINATIONS;
            let width = if output.fixed_width > 0 { output.fixed_width } else { kept.unwrap_or_else(|| open_inputs().map(|open| open.reader.channels()).max().unwrap_or(1).clamp(1, MAXIMUM_CHANNELS)) };
            // An insert return with no open input has no flow, so the insert passes dry. No flow is made while the
            // discovery has not answered for each input: the width is not known yet.
            // A declared source has its flow always, silent while it waits; a source that is not declared has none.
            let without_flow = match (named_source, waiting) {
                (true, _) => output.fixed_width == 0,
                (false, true) => flowing.flow.is_none(),
                (false, false) => is_return(index + 1) && open_inputs().next().is_none(),
            };
            if without_flow {
                if let Some(flow) = flowing.flow.take() {
                    wbs_mxl::unregister_flow(&flow.flow_id);
                    flow.close();
                    wbs_log::information("router", &format!("{} closed (nothing routed to it)", flow.flow_id));
                }
                flowing.next = 0;
                flowing.held.clear();
                continue;
            }
            let out = ensure_output(index + 1, width, || label_of(index + 1, output), &mut flowing.flow);
            if flowing.next == 0 || flowing.next > end || end - flowing.next > CATCH_UP {
                // A start or a stall: continue from the live edge. A stall is a dropout on this output.
                if flowing.next != 0 && end - flowing.next.min(end) > CATCH_UP {
                    dropouts.jump(Some(&out));
                }
                flowing.next = end;
                continue;
            }
            let frame_count = (end - flowing.next) as usize;
            if frame_count == 0 {
                continue;
            }
            let mut block_count = 0;
            for open in open_inputs() {
                let heard_range = open.heard_range(flowing.next, frame_count);
                if heard_range.is_empty() {
                    continue; // silence: nothing to add
                }
                if flowing.blocks.len() <= block_count {
                    flowing.blocks.push(Vec::new());
                }
                open.reader.read_into((flowing.next % open.reader.ring_length().max(1) as u64) as usize, frame_count, &mut flowing.blocks[block_count]);
                start_at_first_channel(&mut flowing.blocks[block_count], output.first_channel);
                for channel in flowing.blocks[block_count].iter_mut() {
                    let length = channel.len();
                    channel[..heard_range.start.min(length)].fill(0.0);
                    channel[heard_range.end.min(length)..].fill(0.0);
                }
                block_count += 1;
            }
            mix_into(&flowing.blocks[..block_count], width, frame_count, &mut flowing.mixed);
            let factor = factor_of(output.gain_decibels);
            apply_gain(&mut flowing.mixed, flowing.gain.unwrap_or(factor), factor);
            flowing.gain = Some(factor);
            heard |= loud64(&flowing.mixed);
            peaks_of_double_samples(&flowing.mixed, &mut flowing.held);
            wbs_mxl::write_planar_at(&out, flowing.next, &flowing.mixed);
            flowing.next = end;
        }
        // The meters wait one pass while a request holds the table.
        if let Some(mut locked) = free(table) {
            for (index, output) in locked.outputs.iter_mut().enumerate() {
                let flowing = &flows[index];
                output.channels = flowing.flow.as_ref().map_or(0, |flow| flow.channel_count);
                output.dbfs.resize(flowing.held.len(), 0.0);
                for (decibels, peak) in output.dbfs.iter_mut().zip(&flowing.held) {
                    *decibels = if *peak > 0.0 { (20.0 * (*peak as f64).log10() * 10.0).round() / 10.0 } else { -120.0 };
                }
                if output.error != flowing.error {
                    output.error.clone_from(&flowing.error);
                }
            }
        }
        heard
    }
}

/// Runs the router on its own thread: each 1 millisecond it does one pass (`Worker::pass`). It does not return.
pub(crate) fn worker() {
    let dropouts = wbs_rackio::dropouts::counter("router");
    let state = Worker::new(router(), dropouts);
    // Started before this thread is made real-time: a new thread takes the scheduling of the one that makes it.
    let discovery = state.discovery();
    // Linux keeps 15 characters of a thread name.
    if let Err(error) = std::thread::Builder::new().name("router-search".into()).spawn(move || discovery.run()) {
        wbs_log::error("router", &format!("no discovery thread, so no input is opened: {error}"));
    }
    // `run` makes the thread real-time first: a 1 millisecond loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    block_loop::run(move || Routing::new(state, dropouts), None);
}

/// The worker with its pace, as the shared loop drives it (XTM.WBSps.ca#301).
struct Routing {
    worker: Worker,
    /// Each 1 millisecond while sound goes through, each 20 milliseconds once every output was silent for 4 s (Tap #38).
    /// Why: with nothing routed the router wrote silence 1,000 times a second. A route change wakes it at once.
    pace: Pace,
    dropouts: &'static Counts,
    /// The revision of the route table at this pass.
    revision: u64,
}

impl Routing {
    fn new(worker: Worker, dropouts: &'static Counts) -> Routing {
        Routing { worker, pace: Pace::new(Instant::now(), Duration::from_millis(TICK_MILLISECONDS), MIXER_REST), dropouts, revision: 0 }
    }
}

impl BlockWorker for Routing {
    /// Looks at the deadline and at the revision of the routes. `Worker::pass` takes the routes.
    fn rewire(&mut self) {
        // A pass is due each TICK_MILLISECONDS; one 20 milliseconds late has lost its margin (docs/ELASTIC-DSP.md step 1).
        self.dropouts.tick(Duration::from_millis(20));
        self.revision = REVISION.load(Ordering::Acquire);
        if self.revision != self.worker.revision {
            self.pace.wake(Instant::now());
        }
    }

    fn mix_block(&mut self) -> Duration {
        let now_absolute = ((wbs_common::current_tai_nanoseconds() as u128 * SAMPLE_RATE as u128) / 1_000_000_000u128) as u64;
        let heard = self.worker.pass(self.revision, now_absolute, Instant::now());
        let wait = self.pace.after(heard, Instant::now());
        if wait > Duration::from_millis(TICK_MILLISECONDS) {
            self.dropouts.rest(); // a rest pass is no late pass
        }
        wait
    }
}
