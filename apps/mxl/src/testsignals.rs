// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Ward-Beck Test Signals domain: its catalog of flows, and the files that publish it.
//!
//! Why a separate file: the Test Signals domain is a set of fixed grains for MXL (Media eXchange Layer) readers (CBC (Canadian
//! Broadcasting Corporation), libmxl, mxl-info).
//! It is a different job from the engine's live flows (lib.rs). lib.rs re-exports the catalog. Users: lib.rs
//! (`with_base`, `start`, `stop`), plugin.rs.

use super::*;


/// One entry of WBS_TEST_SIGNALS_CATALOG: the UUID (Universally Unique Identifier), the id, the label, the group hint, the text and the signal.
/// Why: the publish writes one flow for each entry.
#[derive(Debug, Clone)]
pub struct TestSignalFlow {
    pub uuid: String,
    pub flow_id: &'static str,
    pub label: &'static str,
    pub grouphint: &'static str,
    pub description: &'static str,
    pub signal_type: &'static str,
}

/// The catalog without UUIDs: (flow id, label, grouphint, description, signal type).
/// Why: the UUIDs depend on the host IP (Internet Protocol) address, so `test_signals_catalog_for` adds them.
const CATALOG_SOURCE: [(&str, &str, &str, &str, &str); 9] = [
    ("wbs-abb1-bit-spitter", "ABB-1-Bit-Spitter", "Ward-Beck:Bit-Spitter",
     "Ward-Beck M452S Bit Spitter (Walking 1s / PRBS-15 / Polarity)", "bitbuddy"),
    ("wbs-pod33-1k-cal", "POD-33-1kHz-Reference", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 Calibrated 1 kHz Reference Tone (0 VU / -18 dBFS EBU / -20 dBFS SMPTE)", "sine_1000"),
    ("wbs-pod33-400-tone", "POD-33-400Hz-Alignment", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 400 Hz Console Alignment Tone", "sine_400"),
    ("wbs-pod33-100-tone", "POD-33-100Hz-LowEnd", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 100 Hz Low Frequency Reference Tone", "sine_100"),
    ("wbs-pod33-dars-silence", "POD-33-DARS-Silence", "Ward-Beck:POD-33",
     "Ward-Beck POD-33 DARS Digital Audio Reference Word Clock Silence", "silence"),
    ("wbs-pink-noise", "WBS-Pink-Noise", "Ward-Beck:Acoustic",
     "Ward-Beck Equal-Energy Per Octave Pink Noise Calibration Reference", "pink_noise"),
    ("wbs-frequency-sweep", "WBS-Frequency-Sweep", "Ward-Beck:Acoustic",
     "Ward-Beck 20 Hz to 20 kHz Logarithmic Precision Frequency Sweep", "sweep"),
    ("wbs-master-program", "WBS-Master-Audio", "Ward-Beck:Master",
     "Ward-Beck Systems Console Master Audio Program Flow", "master"),
    ("wbs-signal-tap", "WBS-Signal-Tap", "Ward-Beck:Demarc",
     "Ward-Beck Demarcation Signal Tap Point (Physical HW Tap)", "demarc"),
];

/// Gives the catalog with the UUIDs for the given host IP. Why: the tests use a fixed IP.
pub fn test_signals_catalog_for(host_address: &str) -> Vec<TestSignalFlow> {
    CATALOG_SOURCE
        .iter()
        .enumerate()
        .map(|(catalog_index, &(flow_id, label, grouphint, description, signal_type))| TestSignalFlow {
            uuid: wbs_uuid(catalog_index as u64 + 1, host_address),
            flow_id,
            label,
            grouphint,
            description,
            signal_type,
        })
        .collect()
}

/// Gives WBS_TEST_SIGNALS_CATALOG, with the UUIDs from the host IP found at start.
/// Why: the publish and the API (Application Programming Interface) use the same catalog for the life of the process.
pub fn test_signals_catalog() -> &'static [TestSignalFlow] {
    static CATALOG: OnceLock<Vec<TestSignalFlow>> = OnceLock::new();
    CATALOG.get_or_init(|| test_signals_catalog_for(wbs_host_ip()))
}

/// The Test Signals grains (sine, pink noise, sweep, PRBS-15, silence) come from the Ward-Beck Generators crate
/// (Generators/ submodule). Why: re-exported for the callers of this crate.
pub use wbs_generators::synthesize_test_signal_buffer;

/// Releases the flocks on the Test Signals data files. Why: the publish takes new locks, and `stop` releases them.
pub(crate) fn release_locks(locked_files: &mut Vec<File>) {
    for file in locked_files.drain(..) {
        wbs_sys::unlock(&file);
    }
}

impl MxlEngine {
    /// Makes and fills the 'Ward-Beck Test Signals' MXL domain: domain_def.json, options.json, and for each catalog
    /// flow flow_def.json, the 2064-byte data header and the channels. When the CBC domain_1 is there, it publishes
    /// into it too (and into a nested copy). It takes an advisory flock on each data file.
    ///
    /// Why: MXL readers on this machine can then read the test signals. With the flocks, libmxl and mxl-info show the
    /// flows as Active.
    pub fn publish_wbs_test_signals_domain(&self) {
        let inner = &self.inner;
        let mut locked_files = inner.lock_files.lock().unwrap();
        release_locks(&mut locked_files);

        let base = inner.base.as_str();
        let wbs_domain_directory = join(base, WBS_TEST_SIGNALS_DOMAIN_FOLDER);
        let _ = fs::create_dir_all(&wbs_domain_directory);

        let domain_id = wbs_test_signals_domain_id();
        let domain_definition = json!({
            "id": domain_id,
            "label": WBS_TEST_SIGNALS_DOMAIN_LABEL,
            "description": "Ward-Beck Systems Broadcast Calibration & Precision Test Signal Domain (POD-33, M452S Bit Spitter, Sweep, Noise, DARS)",
        });
        let options_definition = json!({
            "urn:x-mxl:option:history_duration/v1.0":
                ((TEST_SIGNAL_FRAMES as f64 / 48000.0) * 1_000_000_000.0) as u64,
        });
        let write_domain = |domain_directory: &str| {
            let _ = write_json_file(&Path::new(domain_directory).join("domain_def.json"), &domain_definition)
                .and_then(|_| write_json_file(&Path::new(domain_directory).join("options.json"), &options_definition));
        };
        write_domain(&wbs_domain_directory);

        // A symlink for ease of use: <base>/wbs-test-signals -> domain-wbs-test-signals.
        let symlink_path = join(base, "wbs-test-signals");
        if fs::metadata(&symlink_path).is_err() {
            let _ = wbs_sys::symlink(WBS_TEST_SIGNALS_DOMAIN_FOLDER, &symlink_path);
        }

        let mut targets: Vec<(String, Value, Value)> =
            vec![(wbs_domain_directory.clone(), domain_definition["id"].clone(), domain_definition["label"].clone())];
        let cbc_domain_directory = join(base, "domain_1");
        if is_folder(Path::new(&cbc_domain_directory)) {
            let mut cbc_id = json!("61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb");
            let mut cbc_label = json!("exercise-4");
            let cbc_domain_definition_path = join(&cbc_domain_directory, "domain_def.json");
            if is_file(Path::new(&cbc_domain_definition_path)) {
                if let Some(Value::Object(cbc_definition)) = read_json_file(Path::new(&cbc_domain_definition_path)) {
                    if let Some(value) = cbc_definition.get("id") {
                        cbc_id = value.clone();
                    }
                    if let Some(value) = cbc_definition.get("label") {
                        cbc_label = value.clone();
                    }
                }
            }
            targets.push((cbc_domain_directory.clone(), cbc_id, cbc_label));
            let nested = join(&cbc_domain_directory, WBS_TEST_SIGNALS_DOMAIN_FOLDER);
            let _ = fs::create_dir_all(&nested);
            write_domain(&nested);
            targets.push((nested, domain_definition["id"].clone(), domain_definition["label"].clone()));
        }

        // Remove old Ward-Beck flow folders (the old e4a78120-* ids, or 25030* ids from another IP).
        let catalog = test_signals_catalog();
        let current: Vec<String> = catalog.iter().map(|flow| format!("{}.mxl-flow", flow.uuid)).collect();
        for (directory, _, _) in &targets {
            for name in list_folder(Path::new(directory)) {
                if name.ends_with(".mxl-flow")
                    && (name.starts_with("e4a78120-") || name.starts_with(WBS_UUID_PREFIX))
                    && !current.contains(&name)
                {
                    let _ = fs::remove_dir_all(Path::new(directory).join(&name));
                }
            }
        }

        for flow in catalog {
            let audio = synthesize_test_signal_buffer(flow.signal_type, TEST_SIGNAL_FRAMES, 48000);
            for (directory, target_domain_id, target_domain_label) in &targets {
                let flow_directory = Path::new(directory).join(format!("{}.mxl-flow", flow.uuid));
                let _ = fs::create_dir_all(&flow_directory);
                let flow_definition = json!({
                    "id": flow.uuid,
                    "description": flow.description,
                    "tags": {"urn:x-nmos:tag:grouphint/v1.0": [flow.grouphint]},
                    "format": "urn:x-nmos:format:audio",
                    "label": flow.label,
                    "parents": [],
                    "media_type": "audio/float32",
                    "sample_rate": {"numerator": 48000, "denominator": 1},
                    "channel_count": 2,
                    "bit_depth": 32,
                    "domain_id": target_domain_id,
                    "domain_label": target_domain_label,
                    // A fixed grain with no writer: a reader plays it in a loop, and its still head is not a dead writer.
                    "wbs_looped": true,
                });
                let _ = write_json_file(&flow_directory.join("flow_def.json"), &flow_definition);
                let data_file = flow_directory.join("data");
                let _ = fs::write(&data_file, create_mxl_data_header(&flow.uuid, 2, 48000, 480, TEST_SIGNAL_FRAMES as u32));
                let _ = fs::write(flow_directory.join("channels"), &audio);
                if let Ok(data_handle) = OpenOptions::new().read(true).write(true).open(&data_file) {
                    if wbs_sys::try_lock_exclusive(&data_handle) {
                        locked_files.push(data_handle);
                    }
                }
            }
        }
    }
}
