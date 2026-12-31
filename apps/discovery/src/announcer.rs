// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! AUTO and the announcer: the thread that, each 1 s, makes and removes AUTO's wraps, keeps the DA outputs and the
//! saved wraps on the wire, and sends the SAP (Session Announcement Protocol) announcements again each 30 s.
//!
//! Why a separate file: the announcer is one job (the timing of the announcements), apart from the wraps (wrap.rs).
//! lib.rs starts `announcer`; owned.rs calls `started`.

use crate::owned::sync_owned;
use crate::sap::send_sap;
use crate::wrap::{add_wrapped, reconcile, remove_wrapped};
use crate::{state, Auto, Wild, Wrapped, SAP_INTERVAL, SAP_WAIT};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_seconds;

/// Gives what AUTO wants to wrap now: (wild key, sap, ravenna) for each source that is not wrapped yet.
///
/// Why: AUTO puts each RAVENNA (RAVENNA audio-over-IP technology) session on SAP (after SAP_WAIT) and each SAP session on RAVENNA. It never makes a
/// double: a stream that is already on the other side is not wrapped.
pub fn auto_wanted(wild: &[Wild], wrapped: &[Wrapped], auto: Auto, now: f64) -> Vec<(String, bool, bool)> {
    let on_sap: Vec<String> = wild.iter().filter(|wild_entry| wild_entry.protocol == "sap").filter_map(|wild_entry| wild_entry.stream()).collect();
    let on_ravenna: Vec<String> = wild.iter().filter(|wild_entry| wild_entry.protocol == "ravenna").filter_map(|wild_entry| wild_entry.stream()).collect();
    wild.iter()
        .filter(|wild_entry| wild_entry.sdp.is_some() && !wrapped.iter().any(|wrapped_entry| wrapped_entry.from == wild_entry.key))
        .filter_map(|wild_entry| {
            let stream = wild_entry.stream()?;
            match wild_entry.protocol {
                // RAVENNA -> SAP after the wait, but not when its device (or another device) has it on SAP.
                "ravenna" if auto.sap && now - wild_entry.first_seen >= SAP_WAIT && !on_sap.contains(&stream) => Some((wild_entry.key.clone(), true, false)),
                "sap" if auto.ravenna && !on_ravenna.contains(&stream) => Some((wild_entry.key.clone(), false, true)),
                _ => None,
            }
        })
        .collect()
}

/// The time when the announcer started. Why: the saved streams wait SAP_WAIT after it.
static STARTED: OnceLock<f64> = OnceLock::new();
/// Gives the time when the announcer started (None before). Why: `put_owned` announces only after SAP_WAIT.
pub(crate) fn started() -> Option<f64> {
    STARTED.get().copied()
}

/// Runs the announcer until shutdown, each 1 s.
///
/// Why: the wild list changes all the time. The announcer keeps AUTO, the DA outputs and the doubles in step, and
/// SAP needs an announcement each SAP_INTERVAL (30 s).
pub(crate) fn announcer() {
    let started = *STARTED.get_or_init(now_seconds);
    let mut last_sap = 0.0;
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_secs(1));
        let now = now_seconds();
        let mut st = state();
        // Keep the owned streams (DISTRIBUTION's DA outputs) on the wire as their owners last asked.
        sync_owned(&mut st, now - started >= SAP_WAIT);
        // AUTO: wrap what AUTO wants, and remove the AUTO wraps whose source went away.
        let want = auto_wanted(&st.wild, &st.wrapped, st.auto, now);
        for (key, sap, ravenna) in want {
            if let Some(source) = st.wild.iter().find(|wrapped_entry| wrapped_entry.key == key).cloned() {
                let _ = add_wrapped(&mut st, source.sdp.as_deref().unwrap_or(""), None, key, source.rtsp.clone(), sap, ravenna, true);
            }
        }
        let gone: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, wrapped_entry)| wrapped_entry.auto && !st.wild.iter().any(|wild_entry| wild_entry.key == wrapped_entry.from))
            .map(|(index, _)| index)
            .rev()
            .collect();
        for index in gone {
            remove_wrapped(&mut st, index);
        }
        // AUTO is off: remove its wraps.
        let (auto_sap, auto_ravenna) = (st.auto.sap, st.auto.ravenna);
        let off: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, wrapped_entry)| wrapped_entry.auto && ((wrapped_entry.sap && !auto_sap) || (wrapped_entry.ravenna && !auto_ravenna)))
            .map(|(index, _)| index)
            .rev()
            .collect();
        for index in off {
            remove_wrapped(&mut st, index);
        }
        // Doubles come and go with the wild list. The saved wraps wait one SAP round after the start.
        if now - started >= SAP_WAIT {
            for index in 0..st.wrapped.len() {
                reconcile(&mut st, index);
            }
        }
        if now - last_sap >= SAP_INTERVAL {
            last_sap = now;
            for wrapped_entry in st.wrapped.iter().filter(|wrapped_entry| wrapped_entry.sap_sent) {
                send_sap(wrapped_entry, false);
            }
        }
    }
}
