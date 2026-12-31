// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The receivers that were on, kept in `receivers.json` beside `tap.json`, and their restore after a restart or an upgrade.
//!
//! Why a separate file: to remember is one job, apart from the slots (lib.rs) and the routes (plugin.rs).
//!
//! - A receiver is remembered from the moment a request starts it until a request stops it. A stop of the Tap itself
//!   (shutdown, restart, upgrade, the teardown of the patchbay) keeps it.
//! - What the request gave is kept (kind, reference, label): the SDP (Session Description Protocol) description, the
//!   name of the announced session, the typed address, or the MXL (Media eXchange Layer) flow. The restore takes
//!   the same one and no other: a session not announced yet, or a flow not there yet, is waited for.
//! - A sound card or PipeWire source is not kept: its number can name another device after a restart.
//! - The install profile decides again: one that receives nothing from the network keeps a stream for a later start.

use crate::{around_receivers, current_in, launch_in, lock, slot_named, SLOTS, TEST_POINT};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The wait before a restore: after the start of the Tap, and after a teardown that stopped the receivers.
/// Why: the patchbay tears the topology down at its own start and stops the receivers; in a Tap of one process for
/// each plugin that can come after the start of this one.
const SETTLE: Duration = Duration::from_secs(5);

/// What is kept of one receiver: what the request gave. Why: the restore connects the same source.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Kept {
    pub(crate) kind: String,
    pub(crate) reference: String,
    pub(crate) label: String,
}

/// The remembered receivers by slot name, and the ones that still wait for their restore.
struct Memory {
    kept: BTreeMap<String, Kept>,
    pending: BTreeSet<String>,
    not_before: Instant,
}

/// Gives the path of the file: `receivers.json` beside `tap.json`. Why: one folder holds the settings of the Tap.
fn file_path() -> PathBuf {
    wbs_common::profile::configuration_path().with_file_name("receivers.json")
}

/// Reads the file: the remembered receivers wait for their restore. A missing file is empty; a bad one is logged.
/// Why: the first use after a start.
fn load() -> Memory {
    let path = file_path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let document: Value = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or_else(|error| {
            wbs_log::warn("receivers", &format!("{} is not JSON (JavaScript Object Notation), no receiver is restored: {error}", path.display()));
            Value::Null
        })
    };
    let mut kept = BTreeMap::new();
    for (name, entry) in document["receivers"].as_object().into_iter().flatten() {
        let (Some(kind), Some(reference)) = (entry["kind"].as_str(), entry["ref"].as_str()) else { continue };
        let label = entry["label"].as_str().unwrap_or_default().to_string();
        kept.insert(name.clone(), Kept { kind: kind.to_string(), reference: reference.to_string(), label });
    }
    let pending = kept.keys().cloned().collect();
    Memory { kept, pending, not_before: Instant::now() + SETTLE }
}

/// Gives the memory, read from the file at the first use. Why: one for the whole process.
fn memory() -> MutexGuard<'static, Memory> {
    static MEMORY: OnceLock<Mutex<Memory>> = OnceLock::new();
    lock(MEMORY.get_or_init(|| Mutex::new(load())))
}

/// Writes the file: first to a second file, which then takes its place. Why: a request changes what must survive.
fn persist(memory: &Memory) {
    let entries: Map<String, Value> = memory.kept.iter().map(|(name, entry)| (name.clone(), json!({"kind": entry.kind, "ref": entry.reference, "label": entry.label}))).collect();
    let path = file_path();
    let partial = path.with_extension("json.partial");
    let text = json!({ "receivers": entries }).to_string();
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&partial, &text)).and_then(|()| std::fs::rename(&partial, &path));
    if let Err(error) = result {
        wbs_log::warn("receivers", &format!("{} not saved: {error}", path.display()));
    }
}

/// Remembers what a request put on the receiver of slot `slot`. A sound card or PipeWire source takes the slot out
/// of the file. Why: it starts again after a restart.
pub(crate) fn remember(slot: usize, kind: &str, reference: &str, label: &str) {
    if slot == TEST_POINT {
        return;
    }
    let name = SLOTS[slot].name;
    let mut memory = memory();
    memory.pending.remove(name);
    if matches!(kind, "aoip" | "gst" | "mxl") && !reference.is_empty() {
        memory.kept.insert(name.to_string(), Kept { kind: kind.to_string(), reference: reference.to_string(), label: label.to_string() });
    } else {
        memory.kept.remove(name);
    }
    persist(&memory);
}

/// Forgets the receiver of slot `slot`, stopped on request. Why: what was switched off stays off.
pub(crate) fn forget(slot: usize) {
    let mut memory = memory();
    memory.pending.remove(SLOTS[slot].name);
    if memory.kept.remove(SLOTS[slot].name).is_some() {
        persist(&memory);
    }
}

/// Queues every remembered receiver for a restore. Why: a teardown stopped them, and no request asked for that.
pub(crate) fn queue_again() {
    let mut memory = memory();
    memory.pending = memory.kept.keys().cloned().collect();
    memory.not_before = Instant::now() + SETTLE;
}

/// Gives each receiver that waits for its restore to `start`. A slot that already has a point keeps it. A network
/// stream that the install profile does not receive stays remembered for a later start of the Tap.
/// Why: the restart matches what was on before it. The memory stays locked, so that a request cannot come between.
pub(crate) fn restore_pending(mut start: impl FnMut(usize, &Kept)) {
    let mut memory = memory();
    for name in std::mem::take(&mut memory.pending) {
        let Some(slot) = slot_named(&name).filter(|slot| *slot != TEST_POINT) else { continue };
        let Some(entry) = memory.kept.get(&name) else { continue };
        if current_in(slot).is_some() || around_receivers(&entry.kind, &entry.reference).is_err() {
            continue;
        }
        if entry.kind != "mxl" && !wbs_common::profile::receive() {
            wbs_log::information(&name, "was on: not allowed now");
            continue;
        }
        wbs_log::information(&name, "was on: started again");
        start(slot, entry);
    }
}

/// Starts the thread that restores: it looks two times each second for a receiver that waits.
/// Why: the restore must come after the teardown of the patchbay, with no page open.
pub(crate) fn start_restore_thread() {
    wbs_common::spawn_named("receivers-restore", || loop {
        std::thread::sleep(Duration::from_millis(500));
        if wbs_common::is_shutting_down() {
            return;
        }
        let due = {
            let memory = memory();
            !memory.pending.is_empty() && Instant::now() >= memory.not_before
        };
        if due {
            restore_pending(|slot, entry| {
                if entry.kind == "mxl" {
                    // The source first: a generator that sleeps makes its flow.
                    wbs_plugin::services::mxl().wake_generator(&entry.reference);
                }
                launch_in(slot, &entry.kind, &entry.reference, &entry.label, true);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{plugin::receivers_post, stop_receivers};
    use wbs_common::profile::{self, Profile};

    /// An SDP (Session Description Protocol) description of one stream.
    const DESCRIPTION: &str = "v=0\r\ns=Studio desk\r\nc=IN IP4 239.69.1.1/16\r\nm=audio 5004 RTP/AVP 96\r\na=rtpmap:96 L24/48000/2";

    /// Reads the file again, as a new start does, and gives what the restore would start. Why: a restart in one process.
    fn restart() -> Vec<(&'static str, Kept)> {
        let loaded = load();
        *memory() = loaded;
        let mut started = Vec::new();
        restore_pending(|slot, entry| started.push((SLOTS[slot].name, entry.clone())));
        started
    }

    /// Checks save and restore over the route: the same source after a restart and after a teardown, a stopped one
    /// off, a sound card not kept. The profile Local only receives nothing, so no socket opens.
    /// Why: Ward-Beck-Audio-Tap#133.
    #[test]
    fn what_was_on_is_on_after_a_restart() {
        let _serial_guard = profile::serial();
        profile::set_unsaved(Profile::Local);

        receivers_post(json!({"slot": "rx13", "kind": "aoip", "ref": DESCRIPTION, "label": "Desk"}).as_object().unwrap()).unwrap();
        receivers_post(json!({"slot": "rx14", "kind": "hw", "ref": "card1"}).as_object().unwrap()).unwrap();
        assert!(restart().is_empty(), "a running point is not replaced, and Local only starts no network receiver");

        // A teardown stops and keeps: nothing under Local only, the same request under Full.
        assert!(stop_receivers());
        assert!(restart().is_empty());
        profile::set_unsaved(Profile::Full);
        let desk = Kept { kind: "aoip".into(), reference: DESCRIPTION.into(), label: "Desk".into() };
        assert_eq!(restart(), vec![("rx13", desk)]);

        // Stopped on request: off after a restart.
        receivers_post(json!({"slot": "rx13", "stop": true}).as_object().unwrap()).unwrap();
        assert!(restart().is_empty());
        assert!(!std::fs::read_to_string(file_path()).unwrap().contains("rx13"));
    }
}
