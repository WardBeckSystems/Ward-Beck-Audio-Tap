// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The threads of the engine: the capture bridge, the POD-33 tones, the Bit Spitter and the meters, with the stop of
//! the capture child.
//!
//! Why a separate file: the worker loops are one job (they write and meter the engine flows in real time). The
//! engine's state and switches are in lib.rs. Users: lib.rs (`start`, `stop`, `set_source`, `start_generator`).

use super::*;
use crate::burst::{off_clock, Burst, Hold};

/// Sends SIGTERM to the capture child. Why: `stop` and `set_source` end the capture; the bridge reaps the child.
pub(crate) fn terminate(child: &Child) {
    wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
}

/// Registers the edge bridge's capture, from the selected source `src` into the master flow `flow_id`, as a link of
/// the paths (wbs_plugin::path::link). Err: the capture would close a loop (the source is fed by the master flow).
///
/// Why: the SDP contract (user, 2026-12-19): every PipeWire connection is signalled on the paths, and one that would
/// be feedback is never made.
pub(crate) fn bridge_link(src: &str, flow_id: &str) -> Result<wbs_plugin::path::Link, String> {
    wbs_plugin::path::link(src, &format!("flow:{flow_id}"), "edge bridge: parec into the master flow")
}

/// Sends SIGTERM, then reaps the child (SIGKILL after 1 s).
/// Why: no zombie parec process must stay.
fn terminate_and_reap(mut child: Child) {
    terminate(&child);
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if t0.elapsed() > Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

impl Inner {
    /// Runs the edge bridge: it captures the selected source into the master flow. It reads a 5.1 point (the meter
    /// tap) whole, all six channels. It reads all other sources as stereo, on L / R. It captures with parec on Linux,
    /// with the WASAPI loopback on Windows, and with a Core Audio process tap on macOS (both stereo, what plays).
    ///
    /// Why: the master flow carries what the computer plays to the router and the meters.
    pub(crate) fn edge_bridge_worker(self: Arc<Self>) {
        // The last refusal of the link, logged once. Why: the loop retries every 500 ms.
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut refused: Option<String> = None;
        while self.running() {
            // While the Tap sleeps (wbs_common::demand): no capture and no parec, until something needs the Tap.
            util::demand::wait_awake();
            if !self.running() {
                break;
            }
            let src = self.active_source.lock().unwrap().clone();
            // Windows: what the computer plays, through the WASAPI loopback (wbs_sys::loopback), stereo. macOS: the
            // same through a Core Audio process tap (wbs_sys::process_tap). Linux: parec on the selected source.
            #[cfg(not(target_os = "linux"))]
            let ch = {
                let _ = &src;
                2usize
            };
            #[cfg(target_os = "linux")]
            let ch = source_channels(&src);
            #[cfg(windows)]
            let opened: Option<(Box<dyn Read>, Option<Child>)> =
                wbs_sys::loopback::open(ch).map(|l| (Box::new(l) as Box<dyn Read>, None));
            #[cfg(target_os = "macos")]
            let opened: Option<(Box<dyn Read>, Option<Child>)> =
                wbs_sys::process_tap::open(ch).map(|t| (Box::new(t) as Box<dyn Read>, None));
            // Linux: the capture is a link of the paths, made only when it is not a loop, held while parec lives.
            #[cfg(not(any(windows, target_os = "macos")))]
            let held = match bridge_link(&src, &self.master().flow_id) {
                Ok(l) => {
                    refused = None;
                    l
                }
                Err(e) => {
                    if refused.as_deref() != Some(e.as_str()) {
                        eprintln!("[MXL] edge bridge not started: {e}");
                        refused = Some(e);
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            #[cfg(not(any(windows, target_os = "macos")))]
            let opened: Option<(Box<dyn Read>, Option<Child>)> = {
                let mut cmd = Command::new("parec");
                cmd.arg(format!("--device={}", src))
                    .arg("--format=s16le")
                    .arg("--rate=48000")
                    .arg(format!("--channels={ch}"));
                if ch == 6 {
                    cmd.arg(format!("--channel-map={}", wbs_plugin::buses::MAP_51));
                }
                cmd
                    // 10 ms here sets the whole PipeWire graph to a 256-sample cycle, and the speakers underrun.
                    // With 40 ms, parec gives its audio in bursts of approx. 40 ms (see Burst).
                    .arg("--latency-msec=40")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
                    .and_then(|mut child| child.stdout.take().map(|o| (Box::new(o) as Box<dyn Read>, Some(child))))
            };
            if let Some((out, child)) = opened {
                let mut out = Some(out);
                *self.bridge_child.lock().unwrap() = child;
                if let Some(out) = out.as_mut() {
                    let mut burst = Burst::new(ch);
                    let mut hold = Hold::default();
                    while self.running() && util::demand::awake() {
                        let Ok(six) = burst.read(out.as_mut()) else { break };
                        let six = hold.fit(six);
                        // The master flow carries all six channels. The readers that need stereo (headphones,
                        // meters) fold it on read (wbs_plugin::buses::fold_51).
                        let master = self.master();
                        write_planar(master, six);
                        hold.wrote(off_clock(master));
                    }
                }
                drop(out);
                let child = self.bridge_child.lock().unwrap().take();
                if let Some(c) = child {
                    terminate_and_reap(c);
                }
            }
            // The capture has ended: its link leaves the paths.
            #[cfg(not(any(windows, target_os = "macos")))]
            drop(held);
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Runs the tones: the POD-33's four REFs, each with its own setting, into its own flow (reftones.rs: REF 1 into
    /// the tone flow, REF 2 … 4 into the flows after the Bit Spitter's), and the 400 / 100 Hz low tone.
    ///
    /// Why: the router and the meters need the reference tones as live flows.
    pub(crate) fn tone_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000.0f64;
        let mut gens: Vec<reftones::Gen> = (0..reftones::REFS).map(|_| reftones::Gen::new()).collect();
        let (mut l, mut r) = (vec![0.0f64; QUANTUM], vec![0.0f64; QUANTUM]);
        let mut low_hz = low_tone_hz();
        let mut low = wbs_generators::Tone::new(low_hz as f64, -18.0, sample_rate);
        let interval = QUANTUM as f64 / sample_rate;
        let mut start = Instant::now();
        let mut k = 0u64;
        let mut lo = vec![0.0f64; QUANTUM];
        while self.running() && self.tone_enabled.load(Ordering::Acquire) {
            for (n, g) in gens.iter_mut().enumerate() {
                g.fill(n, &mut l, &mut r);
                // A 5.1 chain is aligned in one step: L on L C Ls, R on R LFE Rs.
                let six = vec![l.clone(), r.clone(), l.clone(), r.clone(), l.clone(), r.clone()];
                let flow = if n == 0 { Some(self.tone()) } else { self.flows.get(3 + n) };
                if let Some(f) = flow { write_planar(f, &six); }
            }
            if low_tone_hz() != low_hz {
                low_hz = low_tone_hz();
                low = wbs_generators::Tone::new(low_hz as f64, -18.0, sample_rate);
            }
            low.fill(&mut lo);
            write_planar(self.low_tone(), &vec![lo.clone(); 6]);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }

    /// Runs the M452S walking 1s (Ward-Beck Generators crate): one bit each second, a 1 kHz bipolar square at the
    /// bit's weight (−6, −12 … −60 dBFS). The steps are locked to the ring position.
    ///
    /// Why: the Bit Spitter flow tests the bit path of each receiver.
    pub(crate) fn bit_spitter_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000usize;
        let mut walk = wbs_generators::WalkingOnes::new(sample_rate, 10);
        let interval = QUANTUM as f64 / sample_rate as f64;
        let mut start = Instant::now();
        let mut k = 0u64;
        let mut ch = vec![0.0f64; QUANTUM];
        let flow = self.bit_spitter().clone();
        while self.running() && self.bit_enabled.load(Ordering::Acquire) {
            walk.fill(&mut ch, flow.write_head(), flow.buffer_length);
            write_planar(&flow, &vec![ch.clone(); 6]);
            k += 1;
            sleep_until(&mut start, &mut k, interval);
        }
    }

    /// Runs the meters: it meters the engine flows and the registered flows 30 times each second. While the Tap
    /// sleeps, it gives the ring pages back (two times) and waits.
    ///
    /// Why: the API sends meter values without a read of the rings at each request.
    pub(crate) fn meter_worker(self: Arc<Self>) {
        while self.running() {
            // While the Tap sleeps, no ring is written and there is nothing to meter. The rings' pages go back two
            // times, because a pass can write while the Tap goes to sleep.
            if !util::demand::awake() {
                for round in 0..2 {
                    for f in self.flows.iter().chain(registered_flows().iter()).chain(spitters::live_flows().iter()).chain(batch::live_flows().iter()) {
                        if !f.flow_id.starts_with("wbs-ltc") {
                            f.release_pages();
                        }
                    }
                    if round == 0 {
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
                util::demand::wait_awake();
            }
            for f in self.flows.iter().chain(registered_flows().iter()) {
                f.meter_read(4800);
            }
            std::thread::sleep(Duration::from_secs_f64(1.0 / 30.0));
        }
    }
}

#[cfg(test)]
mod link_tests {
    use super::bridge_link;

    #[test]
    fn the_bridge_is_a_link_and_refuses_a_loop() {
        let l = bridge_link("wbs_test_bridge_sink.monitor", "wbs-test-bridge-master").expect("a link");
        assert!(wbs_plugin::path::links().iter().any(|i| i.to == "wbs-test-bridge-master" && i.from == "pw:wbs_test_bridge_sink"));
        // The master flow as its own source (the bridge reading the master into itself) is refused: feedback.
        assert!(bridge_link("flow:wbs-test-bridge-master", "wbs-test-bridge-master").is_err());
        drop(l);
        assert!(!wbs_plugin::path::links().iter().any(|i| i.to == "wbs-test-bridge-master"));
    }
}
