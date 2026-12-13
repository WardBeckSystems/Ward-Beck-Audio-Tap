// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The eight-channel generator flows. They are engine flows like the POD-33 tone. While the engine runs, they write
//! continuously into their own 8-channel rings.
//! - They are on by default, so `start()` starts them.
//! - `stop_generators()` stops them with the other generators.
//! - `start_generator("8ch_id")` / `start_generator("8ch_diagonal")` starts them again.
//!
//! The flows:
//! - `wbs-flow-8ch-id`: channel n at n x 100 Hz, −18 dBFS.
//! - `wbs-flow-8ch-diagonal`: 1 kHz, −38 … −3 dBFS, rising across channels 1 … 8, mirrored every 2 s.
//!
//! The sample arithmetic is in the Ward-Beck Generators crate (`wbs_generators::multichannel`).
//!
//! Why a separate file: the 8-channel generators are one job, with their own switches and threads. Users: lib.rs.

use super::*;
use wbs_generators::multichannel::{ChannelId, Diagonal, CHANNELS};

/// The two generators: (generator name, flow id, label). Why: the switches, the flows and the API use these names.
pub(crate) const GENERATORS: [(&str, &str, &str); 2] = [
    ("8ch_id", "wbs-flow-8ch-id", "WBS 8-Channel ID 100\u{2013}800 Hz"),
    ("8ch_diagonal", "wbs-flow-8ch-diagonal", "WBS 8-Channel Diagonal"),
];


/// The on/off flag and the worker thread of each 8-channel generator. Why: `Inner` holds it for the engine.
pub(crate) struct Generators {
    on: [AtomicBool; 2],
    threads: [Mutex<Option<JoinHandle<()>>>; 2],
}

impl Generators {
    /// Makes the switches, both on, with no thread. Why: the generators are on by default.
    pub(crate) fn new() -> Self {
        Generators { on: [AtomicBool::new(true), AtomicBool::new(true)], threads: [Mutex::new(None), Mutex::new(None)] }
    }
}

/// Makes the two 8-channel engine flows (10 s rings at 48 kHz, like the others). Why: `with_base` adds them.
pub(crate) fn flows(shm_base: &str, domain_id: &str) -> Vec<Arc<MxlFlow>> {
    GENERATORS
        .iter()
        .map(|&(_, id, label)| Arc::new(MxlFlow::new(shm_base, domain_id, id, label, 48000, CHANNELS, 480000, 256, "generator")))
        .collect()
}

/// Gives the switches of the two generators by name. Why: `MxlEngine::generators_enabled` adds them.
pub(crate) fn generators_enabled(inner: &Inner) -> Vec<(String, bool)> {
    GENERATORS.iter().zip(&inner.multi.on).map(|(g, on)| (g.0.to_string(), on.load(Ordering::Acquire))).collect()
}

/// Gives true when 8-channel generator `k` is on and its worker runs. Why: the devices list shows it.
pub(crate) fn running(inner: &Inner, k: usize) -> bool {
    inner.multi.on[k].load(Ordering::Acquire) && alive(&inner.multi.threads[k])
}

/// Starts one 8-channel generator by name. Other names are ignored. Why: `MxlEngine::start_generator` calls it.
pub(crate) fn start_generator(inner: &Arc<Inner>, name: &str) {
    let Some(k) = GENERATORS.iter().position(|g| g.0 == name) else { return };
    inner.multi.on[k].store(true, Ordering::Release);
    if alive(&inner.multi.threads[k]) {
        return;
    }
    let i = inner.clone();
    *inner.multi.threads[k].lock().unwrap() = Some(wbs_common::spawn_named(&format!("mxl-multi-{}", k + 1), move || worker(i, k)));
}

/// Stops both 8-channel generators and silences their rings. Gives the ids of the cleared flows.
/// Why: `MxlEngine::stop_generators` stops all generators.
pub(crate) fn stop_generators(inner: &Inner) -> Vec<String> {
    for on in &inner.multi.on {
        on.store(false, Ordering::Release);
    }
    for slot in &inner.multi.threads {
        let t0 = Instant::now();
        while alive(slot) && t0.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let mut cleared = Vec::new();
    for &(_, id, _) in &GENERATORS {
        if let Some(f) = inner.flows.iter().find(|f| f.flow_id == id) {
            f.clear();
            cleared.push(f.flow_id.clone());
        }
    }
    cleared
}

/// Runs 8-channel generator `k` until it goes off or the engine stops: 256 frames for each pass, paced in real time.
/// Why: the flow must carry live audio on the MXL clock.
fn worker(inner: Arc<Inner>, k: usize) {
    const QUANTUM: usize = 256;
    let Some(flow) = inner.flows.iter().find(|f| f.flow_id == GENERATORS[k].1).cloned() else { return };
    let sr = flow.sample_rate;
    // Start at the TAI sample index, so that the diagonal turns on even TAI seconds.
    let at = ((current_tai_ns() as u128 * sr as u128) / 1_000_000_000u128) as u64;
    let mut id = ChannelId::new(sr);
    let mut diag = Diagonal::new(sr);
    id.set_position(at);
    diag.set_position(at);
    let interval = QUANTUM as f64 / sr as f64;
    let mut start = Instant::now();
    let mut n = 0u64;
    let mut bufs = vec![vec![0.0f64; QUANTUM]; CHANNELS];
    while inner.running() && inner.multi.on[k].load(Ordering::Acquire) {
        if k == 0 {
            id.fill(&mut bufs);
        } else {
            diag.fill(&mut bufs);
        }
        flow.write_planar(&bufs);
        n += 1;
        sleep_until(&mut start, &mut n, interval);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a new empty scratch folder for one test. Why: each test writes its own flows.
    fn scratch(name: &str) -> String {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let p = Path::new(&root).join(format!("mxl-unit-8ch-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// Checks that the two flows are 8-channel engine flows with rings. Why: the router and the eye read them.
    #[test]
    fn eight_channel_flows_are_engine_flows() {
        let base = scratch("engine");
        let e = MxlEngine::with_base("domain-test", &base);
        for &(name, id, label) in &GENERATORS {
            let f = e.flow(id).expect(id);
            assert_eq!(f.channel_count, 8);
            assert_eq!(f.label, label);
            let def = read_json_file(&Path::new(f.flow_dir()).join("flow_def.json")).unwrap();
            assert_eq!(def["channel_count"], 8);
            assert_eq!(fs::metadata(Path::new(f.flow_dir()).join("ring.data")).unwrap().len(), 8 * 480000 * 4);
            assert!(e.generators_enabled().contains(&(name.to_string(), true)));
        }
        let rings = e.get_rings(60);
        for &(_, id, _) in &GENERATORS {
            let r = rings["flows"].as_array().unwrap().iter().find(|r| r["flow_id"] == id).expect(id);
            assert_eq!(r["channel_count"], 8);
            assert_eq!(r["channels"].as_array().unwrap().len(), 8);
            assert_eq!(r["channels"][7]["min"].as_array().unwrap().len(), 60);
        }
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that the generators run and that `stop_generators` clears them. Why: the stop must silence them.
    #[test]
    fn generators_write_eight_channels_and_stop() {
        let base = scratch("run");
        let e = MxlEngine::with_base("domain-test", &base);
        e.start_generator("8ch_id");
        e.start_generator("8ch_diagonal");
        std::thread::sleep(Duration::from_millis(150));
        let cleared = e.stop_generators();
        for &(_, id, _) in &GENERATORS {
            assert!(cleared.iter().any(|c| c == id), "{id} not cleared");
        }
        assert!(e.generators_enabled().iter().all(|(_, on)| !on));
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that a planar write puts each channel in its own ring. Why: wide flows must keep their channels.
    #[test]
    fn planar_write_lands_per_channel() {
        let base = scratch("planar");
        let f = MxlFlow::new(&base, "dom", "fl8", "Flow", 48000, 8, 4800, 256, "generator");
        let mut g = ChannelId::new(48000);
        let mut bufs = vec![vec![0.0f64; 4800]; 8];
        g.fill(&mut bufs);
        f.write_planar(&bufs);
        assert_eq!(f.write_head(), 0);
        assert_eq!(f.header().channel_count, 8);
        let back = f.read_planar(0, 4800);
        assert_eq!(back.len(), 8);
        for ch in 0..8 {
            assert_eq!(back[ch][123], bufs[ch][123] as f32);
            let peak = back[ch].iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
            assert!((20.0 * peak.log10() + 18.0).abs() < 0.01, "ch{}", ch + 1);
        }
        // PCM: planar, all 8 channels.
        let c = f.read_planar(100, 10);
        assert_eq!(c.iter().map(|c| c.len()).sum::<usize>(), 80);
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that the diagonal rises, then falls, across the channels. Why: this is its test pattern.
    #[test]
    fn diagonal_ring_rises_then_falls() {
        let base = scratch("diag");
        let f = MxlFlow::new(&base, "dom", "fl8d", "Flow", 48000, 8, 480000, 256, "generator");
        let mut g = Diagonal::new(48000);
        let mut bufs = vec![vec![0.0f64; 4800]; 8];
        // 0.1 s into the rising half, then 0.1 s into the falling half.
        g.set_position(4800);
        g.fill(&mut bufs);
        f.write_planar(&bufs);
        g.set_position(96000 + 4800);
        g.fill(&mut bufs);
        f.write_planar(&bufs);
        let db = |v: &[f32]| 20.0 * (v.iter().fold(0.0f32, |m, x| m.max(x.abs())) as f64).log10();
        let a = f.read_planar(0, 4800);
        let b = f.read_planar(4800, 4800);
        for ch in 1..8 {
            assert!(db(&a[ch]) > db(&a[ch - 1]));
            assert!(db(&b[ch]) < db(&b[ch - 1]));
        }
        assert!((db(&a[0]) + 38.0).abs() < 0.01 && (db(&a[7]) + 3.0).abs() < 0.01);
        assert!((db(&b[0]) + 3.0).abs() < 0.01 && (db(&b[7]) + 38.0).abs() < 0.01);
        let _ = fs::remove_dir_all(&base);
    }
}
