// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SAP (Session Announcement Protocol) announcer: one SAP packet for a transmitter, and the thread that announces each running transmitter.
//!
//! Why a separate file: to announce is one job, apart from the senders. control.rs, information.rs and the profile
//! changes call `send_sap`; control.rs starts `ensure_sap_thread`.

use crate::any_running;
use crate::sdp::sap_sdp;
use crate::transmitters::{state, Describer, State, Transmitter};
use crate::wire::{multicast_socket, sap_packet};
use crate::{dry_run, sap_on, SAP_GROUP, SAP_INTERVAL, SAP_PORT};
use std::net::SocketAddrV4;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// True while the goodbyes go out (the profile turned announcing off). The SAP deletions then pass the gate one time.
///
/// Why: the receivers must remove the streams of a Tap that stops announcing.
pub(crate) static GOODBYE: AtomicBool = AtomicBool::new(false);

/// Sends one SAP announcement (or deletion) of a transmitter, when SAP is on and it is not a dry run.
///
/// Why: a start, a stop, a rename, an information change and the announcer thread send through this one function.
pub(crate) fn send_sap(flow_id: &str, version: u32, sdp: &str, delete: bool) {
    let goodbye = delete && GOODBYE.load(Ordering::SeqCst);
    if dry_run() || !(sap_on() || goodbye) {
        return;
    }
    if let Ok(socket) = multicast_socket(wbs_net::Traffic::Announcement) {
        let _ = socket.send_to(&sap_packet(flow_id, version, &sap_sdp(sdp), delete), SocketAddrV4::new(SAP_GROUP, SAP_PORT));
    }
}

/// Starts the announcer thread when it does not run: one announcer for all running transmitters, each 30 s.
///
/// Why: SAP (RFC 2974) announces again at an interval; this crate uses a fixed 30 s. The thread ends when no
/// transmitter runs.
pub(crate) fn ensure_sap_thread(transmitter_state: &mut State) {
    if transmitter_state.sap_thread.as_ref().map(|handle| !handle.is_finished()).unwrap_or(false) {
        return;
    }
    transmitter_state.sap_thread = Some(wbs_common::spawn_named("aes67-sap", || loop {
        // The table is held for the copy only: each SDP (Session Description Protocol) description is made after it (transmitters.rs, `Describer`).
        let copies: Vec<Describer> = {
            let transmitter_state = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            transmitter_state.transmitters.iter().filter(|transmitter| transmitter.running.load(Ordering::Acquire)).map(Transmitter::describer).collect()
        };
        let live: Vec<(String, u32, String)> = copies.iter().map(|describer| (describer.id().to_string(), describer.version(), describer.sdp())).collect();
        if live.is_empty() || wbs_common::is_shutting_down() {
            return;
        }
        for (id, version, sdp) in &live {
            send_sap(id, *version, sdp, false);
        }
        let until = Instant::now() + SAP_INTERVAL;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
            if wbs_common::is_shutting_down() || !any_running() {
                return;
            }
        }
    }));
}
