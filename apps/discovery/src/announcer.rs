// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! AUTO and the announcer: the thread that, each 1 s, makes and removes AUTO's wraps, keeps the DA outputs and the
//! saved wraps on the wire, and sends the SAP announcements again each 30 s.
//!
//! Why a separate file: the announcer is one job (the timing of the announcements), apart from the wraps (wrap.rs).
//! lib.rs starts `announcer`; owned.rs calls `started`.

use crate::owned::sync_owned;
use crate::sap::send_sap;
use crate::wrap::{add_wrapped, reconcile, remove_wrapped};
use crate::{state, Auto, Wild, Wrapped, SAP_INTERVAL, SAP_WAIT};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_f64;

/// Gives what AUTO wants to wrap now: (wild key, sap, ravenna) for each source that is not wrapped yet.
///
/// Why: AUTO puts each RAVENNA session on SAP (after SAP_WAIT) and each SAP session on RAVENNA. It never makes a
/// double: a stream that is already on the other side is not wrapped.
pub fn auto_wanted(wild: &[Wild], wrapped: &[Wrapped], auto: Auto, now: f64) -> Vec<(String, bool, bool)> {
    let on_sap: Vec<String> = wild.iter().filter(|w| w.protocol == "sap").filter_map(|w| w.stream()).collect();
    let on_rav: Vec<String> = wild.iter().filter(|w| w.protocol == "ravenna").filter_map(|w| w.stream()).collect();
    wild.iter()
        .filter(|w| w.sdp.is_some() && !wrapped.iter().any(|x| x.from == w.key))
        .filter_map(|w| {
            let s = w.stream()?;
            match w.protocol {
                // RAVENNA -> SAP after the wait, but not when its device (or another device) has it on SAP.
                "ravenna" if auto.sap && now - w.first_seen >= SAP_WAIT && !on_sap.contains(&s) => Some((w.key.clone(), true, false)),
                "sap" if auto.ravenna && !on_rav.contains(&s) => Some((w.key.clone(), false, true)),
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
    let started = *STARTED.get_or_init(now_f64);
    let mut last_sap = 0.0;
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_secs(1));
        let now = now_f64();
        let mut st = state();
        // Keep the owned streams (DISTRIBUTION's DA outputs) on the wire as their owners last asked.
        sync_owned(&mut st, now - started >= SAP_WAIT);
        // AUTO: wrap what AUTO wants, and remove the AUTO wraps whose source went away.
        let want = auto_wanted(&st.wild, &st.wrapped, st.auto, now);
        for (key, sap, rav) in want {
            if let Some(src) = st.wild.iter().find(|w| w.key == key).cloned() {
                let _ = add_wrapped(&mut st, src.sdp.as_deref().unwrap_or(""), None, key, src.rtsp.clone(), sap, rav, true);
            }
        }
        let gone: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, w)| w.auto && !st.wild.iter().any(|x| x.key == w.from))
            .map(|(i, _)| i)
            .rev()
            .collect();
        for i in gone {
            remove_wrapped(&mut st, i);
        }
        // AUTO is off: remove its wraps.
        let (a_sap, a_rav) = (st.auto.sap, st.auto.ravenna);
        let off: Vec<usize> = st
            .wrapped
            .iter()
            .enumerate()
            .filter(|(_, w)| w.auto && ((w.sap && !a_sap) || (w.ravenna && !a_rav)))
            .map(|(i, _)| i)
            .rev()
            .collect();
        for i in off {
            remove_wrapped(&mut st, i);
        }
        // Doubles come and go with the wild list. The saved wraps wait one SAP round after the start.
        if now - started >= SAP_WAIT {
            for i in 0..st.wrapped.len() {
                reconcile(&mut st, i);
            }
        }
        if now - last_sap >= SAP_INTERVAL {
            last_sap = now;
            for w in st.wrapped.iter().filter(|w| w.sap_sent) {
                send_sap(w, false);
            }
        }
    }
}
