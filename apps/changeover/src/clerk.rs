// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The work of the changeover that is not for its audio thread: the labels, the output flow, the log and the save of an
//! automatic take, and the tallies. It runs on the opener thread (wbs_rackio opener.rs), when the worker asks for it.
//!
//! Why a separate file: worker.rs is the audio loop, which opens no file and allocates nothing
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64).

use crate::engine::{Condition, Side};
use crate::worker::RATE;
use crate::{lock, State, OUTPUT_FLOW};
use serde_json::json;
use std::sync::{Arc, Mutex, MutexGuard};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::opener::{Clerk, Tried};
use wbs_rackio::{MAXIMUM_CHANNELS, RING_SECONDS};

/// Locks the output flow. The worker writes it under this lock, so it never writes a flow that was taken out here.
pub(crate) fn output() -> MutexGuard<'static, Option<Arc<MxlFlow>>> {
    static OUTPUT: Mutex<Option<Arc<MxlFlow>>> = Mutex::new(None);
    OUTPUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The clerk of the changeover.
pub(crate) struct ChangeoverClerk;

impl Clerk for ChangeoverClerk {
    fn settle(&mut self, tried: &mut [Tried]) {
        for entry in tried.iter_mut().filter(|entry| entry.is_new) {
            settle_input(entry);
        }
        make_output(tried);
        let take = lock().automatic_take.take();
        if let Some(take) = take {
            let [primary, secondary] = take.severity;
            wbs_log::log(wbs_log::Level::Warn, "changeover", &format!("automatic take of {} (severity PRIMARY {primary}, SECONDARY {secondary})", take.side.word()));
            crate::save();
        }
        publish();
    }
}

/// Takes the flow of a source that was opened, or notes that it is missing.
fn settle_input(entry: &mut Tried) {
    entry.reader.take_if(|opened| opened.rate() != RATE || !(1..=MAXIMUM_CHANNELS).contains(&opened.channels()));
    let label = entry.reader.as_ref().map(|opened| opened.label());
    let mut guard = lock();
    let state = &mut *guard;
    if state.configuration.sources[entry.place].audio != entry.source {
        return; // the operator picked another flow meanwhile
    }
    let seen = &mut state.seen[entry.place];
    seen.is_missing = label.is_none();
    if let Some(label) = label {
        seen.label = label;
    }
}

/// Makes (again) the output flow when the worker wants another width. The first one is as wide as the source that was
/// just opened, PRIMARY before SECONDARY, or stereo.
fn make_output(tried: &[Tried]) {
    let has = output().as_ref().map(|flow| flow.channel_count);
    let width = match (lock().wanted_width, has) {
        (0, None) if tried.is_empty() => return,
        (0, None) => tried.iter().find_map(|entry| entry.reader.as_ref()).map_or(2, |opened| opened.channels()),
        (0, Some(_)) => return,
        (wanted, _) => wanted,
    };
    if has == Some(width) {
        return;
    }
    let old = output().take();
    if let Some(flow) = old {
        wbs_mxl::unregister_flow(&flow.flow_id);
        flow.close();
    }
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), OUTPUT_FLOW, "CHANGEOVER", RATE, width, RATE as usize * RING_SECONDS, 256, "rack"));
    wbs_mxl::register_flow(flow.clone());
    wbs_log::information("changeover", &format!("writing {OUTPUT_FLOW} ({width} channels)"));
    *output() = Some(flow);
}

/// The tallies of the state: (path under `changeover/`, what the label says, value).
pub(crate) fn tally_values(state: &State) -> Vec<(String, String, bool)> {
    let secondary = state.selector.active == Side::Secondary;
    let in_use = !state.configuration.sources[0].audio.is_empty();
    let faulty = state.seen.iter().zip(&state.configuration.sources).any(|(seen, flows)| !flows.audio.is_empty() && seen.severity > 0);
    let mut values = vec![
        ("primary".to_string(), "PRIMARY ON AIR".to_string(), in_use && !secondary),
        ("secondary".to_string(), "SECONDARY ON AIR".to_string(), secondary),
        ("automatic".to_string(), "AUTOMATIC".to_string(), state.selector.automatic),
        ("return_ready".to_string(), "PRIMARY READY".to_string(), state.selector.return_ready),
        ("alarm".to_string(), "ALARM".to_string(), in_use && (secondary || faulty || !state.follow_error.is_empty())),
    ];
    for side in Side::BOTH {
        for condition in Condition::ALL {
            let word = format!("{}/{}", side.word(), condition.word());
            let label = format!("{} {}", side.word(), condition.word()).to_uppercase().replace('_', " ");
            values.push((word, label, state.seen[side as usize].faults[condition as usize]));
        }
    }
    values
}

/// Sets the tallies (the store keeps a value that did not change). Why: every state is an IS-07 tally.
///
/// One caller at a time, so an older state is never set after a newer one. The lock of the state is not held meanwhile:
/// the audio thread waits for it.
pub(crate) fn publish() {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let values = tally_values(&lock());
    for (path, what, on) in values {
        wbs_tally::set(&format!("changeover/{path}"), &format!("M445 · {what}"), "CHANGEOVER", json!(on), "changeover");
    }
}
