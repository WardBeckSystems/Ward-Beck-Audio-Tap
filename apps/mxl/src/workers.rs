// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The threads of the engine: the capture bridge, the POD-33 tones, the Bit Spitter and the meters, with the stop of
//! the capture child.
//!
//! Why a separate file: the worker loops are one job (they write and meter the engine flows in real time). The
//! engine's state and switches are in lib.rs. Users: lib.rs (`start`, `stop`, `set_source`, `start_generator`).

use super::*;
use crate::burst::{off_clock, Burst, Hold};

/// Sends SIGTERM (the terminate signal) to the capture child. Why: `stop` and `set_source` end the capture; the bridge reaps the child.
pub(crate) fn terminate(child: &Child) {
    wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
}

/// Registers the edge bridge's capture, from the selected source `source` into the master flow `flow_id`, as a link of
/// the paths (wbs_plugin::path::link). Err: the capture would close a loop (the source is fed by the master flow).
///
/// Why: the SDP (Session Description Protocol) contract (user, 2026-12-19): every PipeWire connection is signalled on the paths, and one that would
/// be feedback is never made.
pub(crate) fn bridge_link(source: &str, flow_id: &str) -> Result<wbs_plugin::path::Link, String> {
    wbs_plugin::path::link(source, &format!("flow:{flow_id}"), "edge bridge: parec into the master flow")
}

/// Sends SIGTERM, then reaps the child (SIGKILL, the kill signal, after 1 second).
/// Why: no zombie parec process must stay.
fn terminate_and_reap(mut child: Child) {
    terminate(&child);
    let signalled_at = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) if signalled_at.elapsed() > Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// The six channels of a POD-33 flow from its left and right. A 5.1 chain is aligned in one step: L on L, C and Ls,
/// R on R, LFE (Low-Frequency Effects) and Rs. Under an identity pattern only L and R carry the tone, and the other
/// four are silent (XTM (Ward-Beck XTM console) issue 434): folded to stereo, C must not fill a gap of the right.
fn six_channels(left: &[f64], right: &[f64], identity: bool) -> Vec<Vec<f64>> {
    if identity {
        let silence = vec![0.0f64; left.len()];
        return vec![left.to_vec(), right.to_vec(), silence.clone(), silence.clone(), silence.clone(), silence];
    }
    vec![left.to_vec(), right.to_vec(), left.to_vec(), right.to_vec(), left.to_vec(), right.to_vec()]
}

impl Inner {
    /// Runs the edge bridge: it captures the selected source into the master flow. It reads a 5.1 point (the meter
    /// tap) whole, all six channels. It reads all other sources as stereo, on L / R. It captures with parec on Linux,
    /// with the WASAPI (Windows Audio Session Application Programming Interface) loopback on Windows, and with a Core Audio process tap on macOS (both stereo, what plays).
    ///
    /// Why: the master flow carries what the computer plays to the router and the meters.
    pub(crate) fn edge_bridge_worker(self: Arc<Self>) {
        // The last refusal of the link, logged once. Why: the loop retries every 500 milliseconds.
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut refused: Option<String> = None;
        while self.running() {
            // While the Tap sleeps (wbs_common::demand): no capture and no parec, until something needs the Tap.
            util::demand::wait_awake();
            if !self.running() {
                break;
            }
            let source = self.active_source.lock().unwrap().clone();
            // Windows: what the computer plays, through the WASAPI loopback (wbs_sys::loopback), stereo. macOS: the
            // same through a Core Audio process tap (wbs_sys::process_tap). Linux: parec on the selected source.
            #[cfg(not(target_os = "linux"))]
            let channel_count = {
                let _ = &source;
                2usize
            };
            #[cfg(target_os = "linux")]
            let channel_count = source_channels(&source);
            #[cfg(windows)]
            let opened: Option<(Box<dyn Read>, Option<Child>)> =
                wbs_sys::loopback::open(channel_count).map(|link_or_loopback| (Box::new(link_or_loopback) as Box<dyn Read>, None));
            #[cfg(target_os = "macos")]
            let opened: Option<(Box<dyn Read>, Option<Child>)> =
                wbs_sys::process_tap::open(channel_count).map(|process_tap| (Box::new(process_tap) as Box<dyn Read>, None));
            // Linux: the capture is a link of the paths, made only when it is not a loop, held while parec lives.
            #[cfg(not(any(windows, target_os = "macos")))]
            let held = match bridge_link(&source, &self.master().flow_id) {
                Ok(link_or_loopback) => {
                    refused = None;
                    link_or_loopback
                }
                Err(refusal) => {
                    if refused.as_deref() != Some(refusal.as_str()) {
                        eprintln!("[MXL] edge bridge not started: {refusal}");
                        refused = Some(refusal);
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            #[cfg(not(any(windows, target_os = "macos")))]
            let opened: Option<(Box<dyn Read>, Option<Child>)> = {
                let mut command = Command::new("parec");
                command.arg(format!("--device={}", source))
                    .arg("--format=s16le")
                    .arg("--rate=48000")
                    .arg(format!("--channels={channel_count}"));
                if channel_count == 6 {
                    command.arg(format!("--channel-map={}", wbs_plugin::buses::MAP_51));
                }
                command
                    // 10 milliseconds here sets the whole PipeWire graph to a 256-sample cycle, and the speakers underrun.
                    // With 40 milliseconds, parec gives its audio in bursts of about 40 milliseconds (see Burst).
                    .arg("--latency-msec=40")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
                    .and_then(|mut child| child.stdout.take().map(|standard_output| (Box::new(standard_output) as Box<dyn Read>, Some(child))))
            };
            if let Some((out, child)) = opened {
                let mut out = Some(out);
                *self.bridge_child.lock().unwrap() = child;
                if let Some(out) = out.as_mut() {
                    let mut burst = Burst::new(channel_count);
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
                if let Some(bridge_child) = child {
                    terminate_and_reap(bridge_child);
                }
            }
            // The capture has ended: its link leaves the paths.
            #[cfg(not(any(windows, target_os = "macos")))]
            drop(held);
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Runs the tones: the POD-33's four reference tones, each with its own setting, into its own flow (reftones.rs:
    /// reference 1 into the tone flow, references 2 … 4 into the flows after the Bit Spitter's), and the 400 / 100 hertz
    /// low tone, and the M446 OT157 oscillator (ot157.rs).
    ///
    /// Why: the router and the meters need the reference tones as live flows.
    pub(crate) fn tone_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000.0f64;
        let mut generators: Vec<reftones::ToneGenerator> = (0..reftones::REFERENCE_TONES).map(|_| reftones::ToneGenerator::new()).collect();
        let (mut left, mut right) = (vec![0.0f64; QUANTUM], vec![0.0f64; QUANTUM]);
        let mut oscillator = reftones::ToneGenerator::new();
        let mut low_hertz = low_tone_hertz();
        let mut low = wbs_generators::Tone::new(low_hertz as f64, -18.0, sample_rate);
        let interval = QUANTUM as f64 / sample_rate;
        let mut start = Instant::now();
        let mut block_index = 0u64;
        let mut low_samples = vec![0.0f64; QUANTUM];
        while self.running() && self.tone_enabled.load(Ordering::Acquire) {
            for (tone_index, generator) in generators.iter_mut().enumerate() {
                generator.fill(tone_index, &mut left, &mut right);
                let six = six_channels(&left, &right, generator.identity() != wbs_generators::identity::StereoIdentity::None);
                let flow = if tone_index == 0 { Some(self.tone()) } else { self.flows.get(3 + tone_index) };
                if let Some(tone_flow) = flow { write_planar(tone_flow, &six); }
            }
            if let Some(oscillator_flow) = self.oscillator() {
                oscillator.fill_with(ot157::settings(), &mut left, &mut right);
                write_planar(oscillator_flow, &vec![left.clone(); 6]);
            }
            if low_tone_hertz() != low_hertz {
                low_hertz = low_tone_hertz();
                low = wbs_generators::Tone::new(low_hertz as f64, -18.0, sample_rate);
            }
            low.fill(&mut low_samples);
            write_planar(self.low_tone(), &vec![low_samples.clone(); 6]);
            block_index += 1;
            sleep_until(&mut start, &mut block_index, interval);
        }
    }

    /// Runs the M452S walking 1s (Ward-Beck Generators crate): one bit each second, a 1 kilohertz bipolar square at the
    /// bit's weight (−6, −12 … −60 dBFS). The steps are locked to the ring position.
    ///
    /// Why: the Bit Spitter flow tests the bit path of each receiver.
    pub(crate) fn bit_spitter_worker(self: Arc<Self>) {
        const QUANTUM: usize = 256;
        let sample_rate = 48000usize;
        let mut walk = wbs_generators::WalkingOnes::new(sample_rate, 10);
        let interval = QUANTUM as f64 / sample_rate as f64;
        let mut start = Instant::now();
        let mut block_index = 0u64;
        let mut samples = vec![0.0f64; QUANTUM];
        let flow = self.bit_spitter().clone();
        while self.running() && self.bit_enabled.load(Ordering::Acquire) {
            walk.fill(&mut samples, flow.write_head(), flow.buffer_length);
            write_planar(&flow, &vec![samples.clone(); 6]);
            block_index += 1;
            sleep_until(&mut start, &mut block_index, interval);
        }
    }

    /// Runs the meters: it meters the engine flows and the registered flows 30 times each second. While the Tap
    /// sleeps, it gives the ring pages back (two times) and waits.
    ///
    /// Why: the API (Application Programming Interface) sends meter values without a read of the rings at each request.
    pub(crate) fn meter_worker(self: Arc<Self>) {
        while self.running() {
            // While the Tap sleeps, no ring is written and there is nothing to meter. The rings' pages go back two
            // times, because a pass can write while the Tap goes to sleep.
            if !util::demand::awake() {
                for round in 0..2 {
                    for flow in self.flows.iter().chain(registered_flows().iter()).chain(spitters::live_flows().iter()).chain(batch::live_flows().iter()) {
                        if !flow.flow_id.starts_with("wbs-ltc") {
                            flow.release_pages();
                        }
                    }
                    if round == 0 {
                        std::thread::sleep(Duration::from_secs(3));
                    }
                }
                util::demand::wait_awake();
            }
            for flow in self.flows.iter().chain(registered_flows().iter()) {
                flow.meter_read(4800);
            }
            std::thread::sleep(Duration::from_secs_f64(1.0 / 30.0));
        }
    }
}

#[cfg(test)]
mod link_tests {
    /// Checks the six channels of a POD-33 flow: under a pattern only L and R carry the tone, so a fold to stereo keeps the gaps.
    #[test]
    fn under_a_pattern_only_left_and_right_carry_the_tone() {
        let (left, right) = (vec![0.5, 0.0, 0.5], vec![0.25, 0.25, 0.0]);
        let plain = super::six_channels(&left, &right, false);
        assert_eq!(plain, vec![left.clone(), right.clone(), left.clone(), right.clone(), left.clone(), right.clone()]);
        let pattern = super::six_channels(&left, &right, true);
        assert_eq!(pattern[..2], [left.clone(), right.clone()]);
        assert!(pattern[2..].iter().all(|channel| channel == &vec![0.0; 3]) && pattern.len() == 6);
        // folded to stereo (C at 0.707 on both sides, each surround on its side): the gap of each side stays silent
        let fold = |main: &[f64], centre: &[f64], surround: &[f64], frame: usize| main[frame] + 0.707 * centre[frame] + 0.707 * surround[frame];
        assert_eq!(fold(&pattern[1], &pattern[2], &pattern[5], 2), 0.0, "the gap of the right");
        assert_eq!(fold(&pattern[0], &pattern[2], &pattern[4], 1), 0.0, "the gap of the left");
        assert!(fold(&plain[1], &plain[2], &plain[5], 2) > 0.0, "with no pattern C fills a gap of the right");
    }

    use super::bridge_link;

    #[test]
    fn the_bridge_is_a_link_and_refuses_a_loop() {
        let link = bridge_link("wbs_test_bridge_sink.monitor", "wbs-test-bridge-master").expect("a link");
        assert!(wbs_plugin::path::links().iter().any(|listed| listed.to == "wbs-test-bridge-master" && listed.from == "pw:wbs_test_bridge_sink"));
        // The master flow as its own source (the bridge reading the master into itself) is refused: feedback.
        assert!(bridge_link("flow:wbs-test-bridge-master", "wbs-test-bridge-master").is_err());
        drop(link);
        assert!(!wbs_plugin::path::links().iter().any(|listed| listed.to == "wbs-test-bridge-master"));
    }
}
