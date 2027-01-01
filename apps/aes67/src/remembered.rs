// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The transmitters that were on, kept in `aes67.json` beside `tap.json`, and their restore after a restart or an upgrade.
//!
//! Why a separate file: to remember is one job, apart from the switches (control.rs) and the table (transmitters.rs).
//!
//! - A transmitter is remembered from the moment a request starts it until a request (or a profile with no
//!   transmitters) stops it. A stop of the Tap itself (shutdown, restart, upgrade, the teardown of the patchbay) keeps it.
//! - TEST MODE holds a test transmitter and keeps it remembered.
//! - The restore goes through `start_transmitter`, so the install profile and TEST MODE decide again, and each
//!   restored stream is announced with its SDP (Session Description Protocol) description as any other.
//! - The file also keeps the name, the SDP version, the quality, the group index, the routing and the masking tapes,
//!   so that the description after the restart is the one before it.

use crate::control::{held, is_test, start_transmitter};
use crate::information::{routed, tapes};
use crate::quality::Quality;
use crate::transmitters::{adopt, state, State, Transmitter};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::services;

/// The wait before a restore: after the start of the Tap, and after a teardown that stopped the transmitters.
/// Why: the patchbay tears the topology down at its own start and stops the transmitters; in a Tap of one process for
/// each plugin that can come after the start of this one.
const SETTLE: Duration = Duration::from_secs(5);
/// The time between two looks for new on-demand flows with no reader of the status. Why: a flow of a rack that starts
/// late has its transmitter in the table a few seconds after it, whoever asks.
const ADOPT_EVERY: Duration = Duration::from_secs(5);

/// What is kept of one transmitter. Why: its SDP description and group must be the same after the restart.
#[derive(Clone, Debug, PartialEq)]
struct Kept {
    name: String,
    version: u32,
    quality: Quality,
    index: usize,
}

impl Kept {
    /// Takes the kept values of a transmitter. Why: `remember` and `note`.
    fn of(transmitter: &Transmitter) -> Kept {
        Kept {
            name: transmitter.name.clone(),
            version: transmitter.version,
            quality: Quality::from_number(transmitter.quality.load(Ordering::Relaxed)),
            index: transmitter.specification.index,
        }
    }
}

/// The remembered transmitters, the ones that still wait for their restore, and the text last written.
struct Memory {
    kept: BTreeMap<String, Kept>,
    pending: BTreeSet<String>,
    not_before: Instant,
    written: String,
}

/// Gives the path of the file: `aes67.json` beside `tap.json`. Why: one folder holds the settings of the Tap.
pub(crate) fn file_path() -> PathBuf {
    wbs_common::profile::configuration_path().with_file_name("aes67.json")
}

/// Reads the file: the remembered transmitters wait for their restore, and the routing and the tapes go back into
/// their tables. A missing file is empty; a bad one is logged.
/// Why: the first use after a start.
fn load() -> Memory {
    let path = file_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let document: Value = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or_else(|error| {
            wbs_log::warn("AES67", &format!("{} is not JSON (JavaScript Object Notation), no transmitter is restored: {error}", path.display()));
            Value::Null
        })
    };
    let mut kept = BTreeMap::new();
    for (id, entry) in document["transmitters"].as_object().into_iter().flatten() {
        let (Some(name), Some(index)) = (entry["name"].as_str(), entry["index"].as_u64()) else { continue };
        let quality = entry["quality"].as_str().and_then(Quality::parse).unwrap_or(Quality::Good);
        kept.insert(id.clone(), Kept { name: name.to_string(), version: entry["version"].as_u64().unwrap_or(0) as u32, quality, index: index as usize });
    }
    {
        let mut routed_table = routed().lock().unwrap();
        for (flow, inputs) in document["routed_from"].as_object().into_iter().flatten() {
            let inputs = inputs.as_array().into_iter().flatten().filter_map(|input| input.as_str().map(str::to_string)).collect();
            routed_table.insert(flow.clone(), inputs);
        }
        let mut tape_table = tapes().lock().unwrap();
        for (flow, tape) in document["tapes"].as_object().into_iter().flatten() {
            if let Some(text) = tape["text"].as_str() {
                tape_table.insert(flow.clone(), (text.to_string(), tape["col"].as_str().unwrap_or_default().to_string()));
            }
        }
    }
    let pending = kept.keys().cloned().collect();
    Memory { kept, pending, not_before: Instant::now() + SETTLE, written: text }
}

/// Gives the memory, read from the file at the first use. Why: one for the whole process.
///
/// Lock order: the transmitter table, then this. Never hold the routing or tape table when you call it.
fn memory() -> MutexGuard<'static, Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    MEMORY.get_or_init(|| Mutex::new(load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Remembers a transmitter that a request started. Why: it starts again after a restart.
pub(crate) fn remember(transmitter: &Transmitter) {
    let mut memory = memory();
    memory.pending.remove(transmitter.id());
    memory.kept.insert(transmitter.id().to_string(), Kept::of(transmitter));
}

/// Takes the new name, version or quality of a remembered transmitter. Why: a rename of one that waits or is held.
pub(crate) fn note(transmitter: &Transmitter) {
    if let Some(kept) = memory().kept.get_mut(transmitter.id()) {
        *kept = Kept::of(transmitter);
    }
}

/// Forgets a transmitter that was stopped on request. Why: what was switched off stays off.
pub(crate) fn forget(id: &str) {
    let mut memory = memory();
    memory.pending.remove(id);
    memory.kept.remove(id);
}

/// Forgets every transmitter. Why: {"all": false}.
pub(crate) fn forget_all() {
    let mut memory = memory();
    memory.pending.clear();
    memory.kept.clear();
}

/// Forgets each transmitter that waits for its restore. Why: a profile with no transmitters stops what was to start.
pub(crate) fn forget_waiting() {
    let mut memory = memory();
    let waiting = std::mem::take(&mut memory.pending);
    memory.kept.retain(|id, _| !waiting.contains(id));
}

/// Queues every remembered transmitter for a restore. Why: a teardown stopped them, and no request asked for that.
pub(crate) fn queue_again() {
    let mut memory = memory();
    memory.pending = memory.kept.keys().cloned().collect();
    memory.not_before = Instant::now() + SETTLE;
}

/// Gives the group index that is kept for `id`, and the indexes that are kept for the other flows.
/// Why: `adopt` gives a flow made on demand the group that it had, and no other flow takes it first.
pub(crate) fn kept_indexes(id: &str) -> (Option<usize>, Vec<usize>) {
    let memory = memory();
    (memory.kept.get(id).map(|kept| kept.index), memory.kept.iter().filter(|(other, _)| other.as_str() != id).map(|(_, kept)| kept.index).collect())
}

/// Writes the file when it changed: first to a second file, which then takes its place.
/// Why: a request, a changed SDP description and a restore change what must survive.
pub(crate) fn persist(state_table: &State) {
    let routed_from: Map<String, Value> = routed().lock().unwrap().iter().map(|(flow, inputs)| (flow.clone(), json!(inputs))).collect();
    let tape_entries: Map<String, Value> = tapes().lock().unwrap().iter().map(|(flow, (text, colour))| (flow.clone(), json!({"text": text, "col": colour}))).collect();
    let mut memory = memory();
    let Memory { kept, pending, written, .. } = &mut *memory;
    for transmitter in state_table.transmitters.iter().filter(|transmitter| !pending.contains(transmitter.id())) {
        if let Some(entry) = kept.get_mut(transmitter.id()) {
            *entry = Kept::of(transmitter);
        }
    }
    let transmitters: Map<String, Value> = kept
        .iter()
        .map(|(id, entry)| (id.clone(), json!({"name": entry.name, "version": entry.version, "quality": entry.quality.name(), "index": entry.index})))
        .collect();
    // Object keys keep the order of insertion, and the two tables have none: sort, so that no change writes nothing.
    let sorted = |entries: Map<String, Value>| entries.into_iter().collect::<BTreeMap<_, _>>();
    let text = json!({"transmitters": transmitters, "routed_from": sorted(routed_from), "tapes": sorted(tape_entries)}).to_string();
    if *written == text {
        return;
    }
    let path = file_path();
    let partial = path.with_extension("json.partial");
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&partial, &text)).and_then(|()| std::fs::rename(&partial, &path));
    match result {
        Ok(()) => *written = text,
        Err(error) => wbs_log::warn("AES67", &format!("{} not saved: {error}", path.display())),
    }
}

/// Gives a transmitter that waits for its restore its kept name, version and quality. It starts nothing.
/// Why: the start of WBS_AES67 and a rename can come before the restore.
pub(crate) fn prepare(transmitter: &mut Transmitter) {
    let memory = memory();
    if !memory.pending.contains(transmitter.id()) || transmitter.running.load(Ordering::Acquire) {
        return;
    }
    if let Some(kept) = memory.kept.get(transmitter.id()) {
        transmitter.name = kept.name.clone();
        transmitter.version = kept.version;
        let quality_index = Quality::ALL.iter().position(|listed| *listed == kept.quality).unwrap_or(0) as u8;
        transmitter.quality.store(quality_index, Ordering::Release);
    }
}

/// Prepares each transmitter of the table. Why: the start, before WBS_AES67.
pub(crate) fn prepare_all() {
    state().lock().unwrap().transmitters.iter_mut().for_each(prepare);
}

/// Starts each transmitter that waits for its restore and is in the table. One whose flow is not there yet waits on.
///
/// TEST MODE off holds a test transmitter until TEST MODE is on. A profile with no transmitters refuses the start:
/// the transmitter stays remembered for a later start of the Tap.
/// Why: the restart matches what was on before it.
pub(crate) fn restore_pending(state_table: &mut State) {
    let waiting: Vec<String> = memory().pending.iter().cloned().collect();
    if waiting.is_empty() {
        return;
    }
    adopt(state_table);
    for id in waiting {
        let Some(transmitter_index) = state_table.transmitters.iter().position(|transmitter| transmitter.id() == id) else { continue };
        prepare(&mut state_table.transmitters[transmitter_index]);
        memory().pending.remove(&id);
        let specification = state_table.transmitters[transmitter_index].specification.clone();
        let allowed = wbs_common::profile::refuse_transmit().is_none();
        if allowed {
            // The source first, as POST /api/aes67 and /api/batch do.
            if specification.group.is_some() {
                services::mxl().set_batch(true);
            }
            services::mxl().wake_generator(&specification.flow);
        }
        start_transmitter(state_table, transmitter_index);
        if allowed && is_test(&specification) && wbs_common::profile::refuse_test_signal().is_some() {
            let mut held_ids = held().lock().unwrap();
            if !held_ids.contains(&id) {
                held_ids.push(id.clone());
            }
        }
        wbs_log::information("AES67", &format!("TX {id} was on: {}", if state_table.transmitters[transmitter_index].running.load(Ordering::Acquire) { "started again" } else { "not allowed now" }));
    }
    persist(state_table);
}

/// Starts the thread that restores: it looks two times each second for a transmitter that waits, and each 5 seconds
/// for a new on-demand flow.
/// Why: a flow made on demand can come long after the start, with no page open.
pub(crate) fn start_restore_thread() {
    wbs_common::spawn_named("aes67-restore", || {
        let mut adopted = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            if wbs_common::is_shutting_down() {
                return;
            }
            let due = {
                let memory = memory();
                !memory.pending.is_empty() && Instant::now() >= memory.not_before
            };
            if due {
                restore_pending(&mut state().lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
            }
            // The table follows the on-demand flows also while no reader asks for the status. Why: the devices of the
            // plugin (GET /api/plugins, the input states, every control protocol) are read from the table as it is;
            // with no page open a flow had its transmitter only when some request came by, minutes later or never
            // (XTM (Ward-Beck XTM console) issue 260).
            if adopted.elapsed() >= ADOPT_EVERY {
                adopted = Instant::now();
                adopt(&mut state().lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{control, stop_all, test_mode_changed};
    use crate::transmitters::specifications;
    use wbs_common::profile::{self, Profile};

    /// A stream that is not a test signal, and one that is.
    const PROGRAM: &str = "wbs-network-ams81";
    const TEST_SIGNAL: &str = "wbs-flow-bit-spitter-8";

    /// Posts a control body. Why: the tests switch as POST /api/aes67 does.
    fn post(body: Value) {
        control(body.as_object().unwrap()).unwrap();
    }

    /// Stops as a shutdown does, forgets all that is in memory and reads the file again. Why: a restart in one process.
    fn restart() {
        stop_all();
        let mut state_table = state().lock().unwrap();
        state_table.transmitters = specifications().into_iter().map(Transmitter::new).collect();
        held().lock().unwrap().clear();
        routed().lock().unwrap().clear();
        tapes().lock().unwrap().clear();
        let loaded = load();
        *memory() = loaded;
        restore_pending(&mut state_table);
    }

    /// Gives (running, SDP) of a transmitter. Why: the tests compare them over a restart.
    fn look(id: &str) -> (bool, String) {
        let state_table = state().lock().unwrap();
        let transmitter = state_table.transmitters.iter().find(|transmitter| transmitter.id() == id).unwrap();
        (transmitter.running.load(Ordering::Acquire), transmitter.sdp())
    }

    /// Checks save and restore: the same SDP after a restart, a held stream silent, a stopped one off. Dry run: no
    /// socket opens. Why: Ward-Beck-Audio-Tap#124.
    #[test]
    fn what_was_on_is_on_after_a_restart() {
        let _serial_guard = profile::serial();
        std::env::set_var("WBS_DRY_RUN", "1");
        profile::set_unsaved(Profile::Full);
        profile::set_test_mode_unsaved(true);

        post(json!({"routed_from": {PROGRAM: ["Browser"]}, "tapes": {PROGRAM: {"text": "DAN", "col": "#3a78d8"}}}));
        post(json!({"flow_id": PROGRAM, "enabled": true}));
        post(json!({"flow_id": PROGRAM, "name": "Studio A", "quality": "bad"}));
        post(json!({"flow_id": TEST_SIGNAL, "enabled": true}));
        let before = look(PROGRAM);
        assert!(before.0 && before.1.contains("s=Studio A\r\n") && before.1.contains("Tape: DAN"), "{}", before.1);
        assert!(std::fs::read_to_string(file_path()).unwrap().contains(TEST_SIGNAL));

        restart();
        assert_eq!(look(PROGRAM), before, "the same stream, with the same description");
        assert!(look(TEST_SIGNAL).0);

        // TEST MODE off: the test stream is held over the restart, silent, and comes back with TEST MODE.
        profile::set_test_mode_unsaved(false);
        test_mode_changed(false);
        restart();
        assert!(look(PROGRAM).0 && !look(TEST_SIGNAL).0);
        restart();
        assert!(!look(TEST_SIGNAL).0, "held over a second restart");
        profile::set_test_mode_unsaved(true);
        test_mode_changed(true);
        assert!(look(TEST_SIGNAL).0);

        // Stopped on request: off after a restart, also one that TEST MODE held.
        profile::set_test_mode_unsaved(false);
        test_mode_changed(false);
        post(json!({"flow_id": TEST_SIGNAL, "enabled": false}));
        profile::set_test_mode_unsaved(true);
        test_mode_changed(true);
        assert!(!look(TEST_SIGNAL).0, "a stop takes it out of the held ones");
        post(json!({"flow_id": PROGRAM, "enabled": false}));
        restart();
        assert!(!look(PROGRAM).0 && !look(TEST_SIGNAL).0);

        // A profile with no transmitters at the start refuses; the stream comes back at a later start.
        post(json!({"flow_id": PROGRAM, "enabled": true}));
        stop_all();
        profile::set_unsaved(Profile::Listen);
        restart();
        assert!(!look(PROGRAM).0);
        profile::set_unsaved(Profile::Full);
        restart();
        assert!(look(PROGRAM).0);

        // The same profile switched on the running Tap is a stop: it stays off.
        profile::set_unsaved(Profile::Listen);
        crate::profile_changed(&profile::Gates { transmit: true, ..profile::gates() }, &profile::gates());
        profile::set_unsaved(Profile::Full);
        restart();
        assert!(!look(PROGRAM).0);

        post(json!({"flow_id": PROGRAM, "enabled": true}));
        post(json!({"all": false}));
        restart();
        assert!(!look(PROGRAM).0);
        profile::set_test_mode_unsaved(false);
    }
}
