// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The eight-channel generator flows. They are engine flows like the POD-33 tone. While the engine runs, they write
//! continuously into their own 8-channel rings.
//! - They are on by default, so `start()` starts them.
//! - `stop_generators()` stops them with the other generators.
//! - `start_generator("8ch_id")` / `start_generator("8ch_diagonal")` starts them again.
//!
//! The flows:
//! - `wbs-flow-8ch-id`: channel number N at N × 100 hertz, −18 dBFS (decibels relative to full scale).
//! - `wbs-flow-8ch-diagonal`: 1 kilohertz, −38 … −3 dBFS, rising across channels 1 … 8, mirrored every 2 seconds.
//!
//! The sample arithmetic is in the Ward-Beck Generators crate (`wbs_generators::multichannel`).
//!
//! Why a separate file: the 8-channel generators are one job, with their own switches and threads. Users: lib.rs.

use super::*;
use wbs_generators::multichannel::{ChannelId, Diagonal, CHANNELS};

/// The two generators: (generator name, flow id, label). Why: the switches, the flows and the API (Application Programming Interface) use these
/// names.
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

/// Makes the two 8-channel engine flows (10-second rings at 48 kilohertz, like the others). Why: `with_base` adds them.
pub(crate) fn flows(shared_memory_base: &str, domain_id: &str) -> Vec<Arc<MxlFlow>> {
    GENERATORS
        .iter()
        .map(|&(_, id, label)| Arc::new(MxlFlow::new(shared_memory_base, domain_id, id, label, 48000, CHANNELS, 480000, 256, "generator")))
        .collect()
}

/// Gives the switches of the two generators by name. Why: `MxlEngine::generators_enabled` adds them.
pub(crate) fn generators_enabled(inner: &Inner) -> Vec<(String, bool)> {
    GENERATORS.iter().zip(&inner.multi.on).map(|(generator, on)| (generator.0.to_string(), on.load(Ordering::Acquire))).collect()
}

/// Gives true when 8-channel generator `generator_index` is on and its worker runs. Why: the devices list shows it.
pub(crate) fn running(inner: &Inner, generator_index: usize) -> bool {
    inner.multi.on[generator_index].load(Ordering::Acquire) && alive(&inner.multi.threads[generator_index])
}

/// Starts one 8-channel generator by name. Other names are ignored. Why: `MxlEngine::start_generator` calls it.
pub(crate) fn start_generator(inner: &Arc<Inner>, name: &str) {
    let Some(generator_index) = GENERATORS.iter().position(|generator| generator.0 == name) else { return };
    inner.multi.on[generator_index].store(true, Ordering::Release);
    if alive(&inner.multi.threads[generator_index]) {
        return;
    }
    let inner_for_thread = inner.clone();
    *inner.multi.threads[generator_index].lock().unwrap() = Some(wbs_common::spawn_named(&format!("mxl-multi-{}", generator_index + 1), move || worker(inner_for_thread, generator_index)));
}

/// Stops both 8-channel generators and silences their rings. Gives the ids of the cleared flows.
/// Why: `MxlEngine::stop_generators` stops all generators.
pub(crate) fn stop_generators(inner: &Inner) -> Vec<String> {
    for on in &inner.multi.on {
        on.store(false, Ordering::Release);
    }
    for slot in &inner.multi.threads {
        let waited_since = Instant::now();
        while alive(slot) && waited_since.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let mut cleared = Vec::new();
    for &(_, id, _) in &GENERATORS {
        if let Some(flow) = inner.flows.iter().find(|flow| flow.flow_id == id) {
            flow.clear();
            cleared.push(flow.flow_id.clone());
        }
    }
    cleared
}

/// Runs 8-channel generator `generator_index` until it goes off or the engine stops: 256 frames for each pass, paced in real time.
/// Why: the flow must carry live audio on the MXL (Media eXchange Layer) clock.
fn worker(inner: Arc<Inner>, generator_index: usize) {
    const QUANTUM: usize = 256;
    let Some(flow) = inner.flows.iter().find(|candidate| candidate.flow_id == GENERATORS[generator_index].1).cloned() else { return };
    let sample_rate = flow.sample_rate;
    // Start at the TAI (International Atomic Time) sample index, so that the diagonal turns on even TAI seconds.
    let start_sample = ((current_tai_nanoseconds() as u128 * sample_rate as u128) / 1_000_000_000u128) as u64;
    let mut channel_identifier = ChannelId::new(sample_rate);
    let mut diagonal = Diagonal::new(sample_rate);
    channel_identifier.set_position(start_sample);
    diagonal.set_position(start_sample);
    let interval = QUANTUM as f64 / sample_rate as f64;
    let mut start = Instant::now();
    let mut block_index = 0u64;
    let mut channel_buffers = vec![vec![0.0f64; QUANTUM]; CHANNELS];
    while inner.running() && inner.multi.on[generator_index].load(Ordering::Acquire) {
        if generator_index == 0 {
            channel_identifier.fill(&mut channel_buffers);
        } else {
            diagonal.fill(&mut channel_buffers);
        }
        flow.write_planar(&channel_buffers);
        block_index += 1;
        sleep_until(&mut start, &mut block_index, interval);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a new empty scratch folder for one test. Why: each test writes its own flows.
    fn scratch(name: &str) -> String {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let folder = Path::new(&root).join(format!("mxl-unit-8ch-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder.to_string_lossy().into_owned()
    }

    /// Checks that the two flows are 8-channel engine flows with rings. Why: the router and the eye read them.
    #[test]
    fn eight_channel_flows_are_engine_flows() {
        let base = scratch("engine");
        let test_engine = MxlEngine::with_base("domain-test", &base);
        for &(name, id, label) in &GENERATORS {
            let flow = test_engine.flow(id).expect(id);
            assert_eq!(flow.channel_count, 8);
            assert_eq!(flow.label, label);
            let definition = read_json_file(&Path::new(flow.flow_folder()).join("flow_def.json")).unwrap();
            assert_eq!(definition["channel_count"], 8);
            assert_eq!(fs::metadata(Path::new(flow.flow_folder()).join("ring.data")).unwrap().len(), 8 * 480000 * 4);
            assert!(test_engine.generators_enabled().contains(&(name.to_string(), true)));
        }
        let rings = test_engine.get_rings(60);
        for &(_, id, _) in &GENERATORS {
            let ring_entry = rings["flows"].as_array().unwrap().iter().find(|ring_entry| ring_entry["flow_id"] == id).expect(id);
            assert_eq!(ring_entry["channel_count"], 8);
            assert_eq!(ring_entry["channels"].as_array().unwrap().len(), 8);
            assert_eq!(ring_entry["channels"][7]["min"].as_array().unwrap().len(), 60);
        }
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that the generators run and that `stop_generators` clears them. Why: the stop must silence them.
    #[test]
    fn generators_write_eight_channels_and_stop() {
        let base = scratch("run");
        let test_engine = MxlEngine::with_base("domain-test", &base);
        test_engine.start_generator("8ch_id");
        test_engine.start_generator("8ch_diagonal");
        std::thread::sleep(Duration::from_millis(150));
        let cleared = test_engine.stop_generators();
        for &(_, id, _) in &GENERATORS {
            assert!(cleared.iter().any(|cleared_id| cleared_id == id), "{id} not cleared");
        }
        assert!(test_engine.generators_enabled().iter().all(|(_, on)| !on));
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that a planar write puts each channel in its own ring. Why: wide flows must keep their channels.
    #[test]
    fn planar_write_lands_per_channel() {
        let base = scratch("planar");
        let flow = MxlFlow::new(&base, "dom", "fl8", "Flow", 48000, 8, 4800, 256, "generator");
        let mut generator = ChannelId::new(48000);
        let mut channel_buffers = vec![vec![0.0f64; 4800]; 8];
        generator.fill(&mut channel_buffers);
        flow.write_planar(&channel_buffers);
        assert_eq!(flow.write_head(), 0);
        assert_eq!(flow.header().channel_count, 8);
        let back = flow.read_planar(0, 4800);
        assert_eq!(back.len(), 8);
        for channel in 0..8 {
            assert_eq!(back[channel][123], channel_buffers[channel][123] as f32);
            let peak = back[channel].iter().fold(0.0f32, |maximum, sample| maximum.max(sample.abs())) as f64;
            assert!((20.0 * peak.log10() + 18.0).abs() < 0.01, "ch{}", channel + 1);
        }
        // PCM (Pulse-Code Modulation): planar, all 8 channels.
        let pcm_channels = flow.read_planar(100, 10);
        assert_eq!(pcm_channels.iter().map(|channel_samples| channel_samples.len()).sum::<usize>(), 80);
        let _ = fs::remove_dir_all(&base);
    }

    /// Checks that the diagonal rises, then falls, across the channels. Why: this is its test pattern.
    #[test]
    fn diagonal_ring_rises_then_falls() {
        let base = scratch("diag");
        let flow = MxlFlow::new(&base, "dom", "fl8d", "Flow", 48000, 8, 480000, 256, "generator");
        let mut generator = Diagonal::new(48000);
        let mut channel_buffers = vec![vec![0.0f64; 4800]; 8];
        // 0.1 second into the rising half, then 0.1 second into the falling half.
        generator.set_position(4800);
        generator.fill(&mut channel_buffers);
        flow.write_planar(&channel_buffers);
        generator.set_position(96000 + 4800);
        generator.fill(&mut channel_buffers);
        flow.write_planar(&channel_buffers);
        let peak_decibels = |samples: &[f32]| 20.0 * (samples.iter().fold(0.0f32, |maximum, sample| maximum.max(sample.abs())) as f64).log10();
        let rising = flow.read_planar(0, 4800);
        let falling = flow.read_planar(4800, 4800);
        for channel in 1..8 {
            assert!(peak_decibels(&rising[channel]) > peak_decibels(&rising[channel - 1]));
            assert!(peak_decibels(&falling[channel]) < peak_decibels(&falling[channel - 1]));
        }
        assert!((peak_decibels(&rising[0]) + 38.0).abs() < 0.01 && (peak_decibels(&rising[7]) + 3.0).abs() < 0.01);
        assert!((peak_decibels(&falling[0]) + 3.0).abs() < 0.01 && (peak_decibels(&falling[7]) + 38.0).abs() < 0.01);
        let _ = fs::remove_dir_all(&base);
    }
}
