// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The capture loop of the built-in PTP (Precision Time Protocol) sniffer: one reader thread for each socket.
//!
//! Why: the loop of the sniffer crate reads its sockets one after another, and a read of a quiet socket blocks for
//! 200 milliseconds. The datagrams of the other sockets then waited: they got a late arrival time, so the offset from
//! the grandmaster was wrong, and over five a second they queued without limit, so a grandmaster that stopped stayed
//! "heard" (XTM.WBSps.ca#280). Here each socket has its own reader, which takes the arrival time at once.
//!
//! Why a separate file: the threads of the capture are one job. ptp_apk.rs does what each message tells.

use apkaudio_ptp::flow::FlowTracker;
use apkaudio_ptp::monitor::{classify, Observation, Transports};
use apkaudio_ptp::net::Captured;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant, SystemTime};

/// The most datagrams that wait for the processing. Why: a flood must not grow the memory.
const QUEUE_LIMIT: usize = 1024;
/// The wait of the processing for a datagram, and of a reader after a socket error.
const PAUSE: Duration = Duration::from_millis(200);

/// One datagram with its arrival time.
type Arrival = (Captured, Instant, SystemTime);

/// Reads one socket until `done`, and sends each datagram with its arrival time.
///
/// Why: each reader blocks only on its own socket. `receive` comes back at least each 200 milliseconds.
fn read_socket(mut receive: impl FnMut(&mut [u8]) -> io::Result<Option<Captured>>, sender: SyncSender<Arrival>, done: &AtomicBool) {
    let mut buffer = vec![0u8; 2048];
    while !done.load(Ordering::Relaxed) {
        match receive(&mut buffer) {
            Ok(Some(captured)) => {
                // A full queue drops the datagram, as a full socket buffer does.
                let _ = sender.try_send((captured, Instant::now(), SystemTime::now()));
            }
            Ok(None) => {}
            Err(_) => std::thread::sleep(PAUSE),
        }
    }
}

/// Runs the capture until `should_stop` gives true: `on(Some(observation))` for each datagram, then `on(None)`, which
/// also comes each 200 milliseconds with no datagram.
///
/// Why: run_ptp_apk does its work of each second in the `None` call, also when all PTP stops.
pub(crate) fn run_captures(transports: &Transports, tracker: &mut FlowTracker, mut on: impl FnMut(Option<Observation>), should_stop: impl Fn() -> bool) {
    let done = AtomicBool::new(false);
    let (sender, receiver) = sync_channel::<Arrival>(QUEUE_LIMIT);
    std::thread::scope(|scope| {
        let done = &done;
        for udp_capture in &transports.udp {
            let sender = sender.clone();
            scope.spawn(move || read_socket(|buffer| udp_capture.receive(buffer), sender, done));
        }
        if let Some(layer_2) = &transports.layer_2 {
            let sender = sender.clone();
            let name_of = |index: u32| {
                transports.interfaces.iter().find(|(_, interface_index, _, _)| *interface_index == index).map_or_else(|| "?".to_string(), |(name, ..)| name.clone())
            };
            scope.spawn(move || read_socket(|buffer| layer_2.receive(buffer, &name_of), sender, done));
        }
        while !should_stop() {
            match receiver.recv_timeout(PAUSE) {
                Ok((captured, at, wall)) => on(Some(classify(&captured, tracker, at, wall))),
                Err(RecvTimeoutError::Timeout) => {}
                // `sender` lives until the end of this function, so the channel does not close.
                Err(RecvTimeoutError::Disconnected) => break,
            }
            on(None);
        }
        done.store(true, Ordering::Relaxed);
    });
}
