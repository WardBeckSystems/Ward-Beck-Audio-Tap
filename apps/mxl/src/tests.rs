// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The unit tests of the MXL (Media eXchange Layer) application: the ring format, the engine, the Test Signals, the scan and the
//! external flows.
//!
//! Why a separate file: the tests are one job, apart from the code that they test. plugin.rs uses `scratch` and
//! `fake_cbc_flow` (`crate::tests::...`).

/// Gives true when the JSON (JavaScript Object Notation) path is `want`, with any separator (Windows joins with '\\', the tests' format! with '/').
/// Why: the tests run on Windows too.
fn same_path(value: &serde_json::Value, want: &str) -> bool {
    value.as_str().map(|path| path.replace('\\', "/") == want.replace('\\', "/")).unwrap_or(false)
}
use super::*;
use crate::scan::mark_home_domains;

/// Checks that `shown_age` steps in the unit that it shows. Why: the stream sends an answer only when it changes.
#[test]
fn shown_age_steps_in_the_unit_shown() {
    assert_eq!((shown_age(12.7), shown_age(89.9)), (12.0, 89.0));
    assert_eq!((shown_age(90.0), shown_age(4004.1), shown_age(4019.9)), (60.0, 3960.0, 3960.0));
    assert_eq!((shown_age(5400.0), shown_age(7199.0)), (3600.0, 3600.0));
    assert_eq!(shown_age(200000.0), 172800.0);
}

/// Checks that `devices` lists every generator, all off before `start`. Why: GET /api/plugins depends on it.
#[test]
fn devices_every_generator() {
    let base = scratch("devices");
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let devices = test_engine.devices();
    let ids: Vec<&str> = devices.iter().map(|device| device.id.as_str()).collect();
    let mut want = vec!["ref-tone", "ref-tone-2", "ref-tone-3", "ref-tone-4", "ref-tone-low", "bit-spitter", "ot157", "8ch-id", "8ch-diagonal"];
    want.extend(["bit-spitter-1", "bit-spitter-2", "bit-spitter-4", "bit-spitter-8", "bit-spitter-16", "bit-spitter-8-44k1", "bit-spitter-4-88k2", "bit-spitter-4-96k", "bit-spitter-arp", "shepard-up", "shepard-down"]);
    assert_eq!(&ids[..want.len()], &want[..]);
    assert_eq!(ids.len(), want.len() + wbs_plugin::batch::FLOWS.len());
    assert!(ids[want.len()..].iter().all(|id| id.starts_with("batch-")));
    assert!(devices.iter().all(|device| device.kind == "generator" && device.writes.len() == 1 && !device.on), "nothing runs before start()");
    assert_eq!(devices[0].writes, ["wbs-flow-ref-tone"]);
    let _ = fs::remove_dir_all(&base);
}

/// Gives a new empty scratch folder for one test (under WBS_TEST_SCRATCH, else the temporary folder).
/// Why: each test writes its own domains and flows.
pub(crate) fn scratch(name: &str) -> String {
    let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    let folder = Path::new(&root).join(format!("mxl-unit-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder.to_string_lossy().into_owned()
}

/// Checks the ring.header bytes against bytes from the Python engine. Why: the layout must stay byte-identical.
#[test]
fn header_packing() {
    let header = pack_header(7936, 22531, 0x18ea_8926_2f5b_5000, 0, 0, 256, 48000, 2, 480000);
    assert_eq!(header.len(), 64);
    assert_eq!(&header[0..4], b"1LXM");
    // The bytes captured from the Python ring.header.
    let want: [u8; 56] = [
        0x31, 0x4c, 0x58, 0x4d, 0x01, 0, 0, 0, 0x00, 0x1f, 0, 0, 0, 0, 0, 0, 0x03, 0x58, 0, 0, 0, 0, 0, 0, 0x00, 0x50,
        0x5b, 0x2f, 0x26, 0x89, 0xea, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x01, 0, 0, 0x80, 0xbb, 0, 0, 0x02, 0, 0, 0,
        0x00, 0x53, 0x07, 0x00,
    ];
    assert_eq!(&header[..56], &want[..]);
    assert_eq!(&header[56..], &[0u8; 8]);
    let unpacked = unpack_header(&header);
    assert_eq!(unpacked.magic, HEADER_MAGIC);
    assert_eq!(unpacked.write_head, 7936);
    assert_eq!(unpacked.write_sequence, 22531);
    assert_eq!(unpacked.buffer_length, 480000);
}

/// Checks the fields of the 2064-byte MXL data header. Why: CBC (Canadian Broadcasting Corporation) and EBU (European
/// Broadcasting Union) DMF (Dynamic Media Facility) readers read these offsets.
#[test]
fn data_header_layout() {
    let data_header = create_mxl_data_header("25030044-0440-4416-8000-000000000001", 2, 48000, 480, 19456);
    assert_eq!(data_header.len(), 2064);
    assert_eq!(&data_header[0..8], &[1, 0, 0, 0, 0, 8, 0, 0]);
    assert_eq!(&data_header[8..24], &[0x25, 0x03, 0x00, 0x44, 0x04, 0x40, 0x44, 0x16, 0x80, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(&data_header[0x18..0x20], &2u64.to_le_bytes());
    assert_eq!(&data_header[0x20..0x30], &[0x80, 0xbb, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&data_header[0x30..0x40], &[0xe0, 1, 0, 0, 0xe0, 1, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    assert_eq!(&data_header[0x88..0x90], &[2, 0, 0, 0, 0, 0x4c, 0, 0]);
    assert_eq!(&data_header[0xd0..0xd8], &data_header[0xd8..0xe0]);
    assert!(data_header[0x800..].iter().all(|&byte| byte == 0));
}

/// Checks the form of the Ward-Beck Test Signal UUIDs. Why: the ids must stay the same as the Python ids.
#[test]
fn uuid_format() {
    assert_eq!(wbs_uuid(1, "192.168.1.50"), "25030192-1680-0105-0000-000000000001");
    assert_eq!(wbs_uuid(0, "44.44.44.8"), "25030044-0440-4400-8000-000000000000");
    assert_eq!(wbs_uuid(9, "bogus"), "25030127-0000-0000-1000-000000000009");
    assert_eq!(wbs_uuid(3, "1.2.3.256"), wbs_uuid(3, "127.0.0.1"));
    let catalog = test_signals_catalog_for("44.44.16.8");
    assert_eq!(catalog.len(), 9);
    assert_eq!(catalog[7].uuid, "25030044-0440-1600-8000-000000000008");
    assert_eq!(catalog[0].flow_id, "wbs-abb1-bit-spitter");
}

/// Checks the Test Signals grains (size, form, first samples, the Python grain when present). Why: readers compare them.
#[test]
fn test_signal_synthesis() {
    let frame_count = TEST_SIGNAL_FRAMES;
    for signal_type in ["sine_1000", "sine_400", "sine_100", "silence", "pink_noise", "sweep", "bitbuddy", "master", "demarc"] {
        let buffer = synthesize_test_signal_buffer(signal_type, frame_count, 48000);
        assert_eq!(buffer.len(), 155_648, "{}", signal_type);
        let floats = bytes_to_samples(&buffer);
        // Interleaved stereo, with the two channels identical.
        assert!(floats.chunks(2).all(|pair| pair[0].to_bits() == pair[1].to_bits()), "{}", signal_type);
        assert!(floats.iter().all(|sample| sample.abs() <= 0.1 + 1e-6), "{}", signal_type);
    }
    let samples = bytes_to_samples(&synthesize_test_signal_buffer("sine_1000", 64, 48000));
    assert_eq!(samples[0], 0.0);
    assert_eq!(samples[2], (0.1 * (2.0 * std::f64::consts::PI * 1000.0 / 48000.0).sin()) as f32);
    let bit_buddy_samples = bytes_to_samples(&synthesize_test_signal_buffer("bitbuddy", 4, 48000));
    // LFSR (linear-feedback shift register) 0x7ACE: bit 0 XOR bit 1 = 0 XOR 1 = 1 -> plus the amplitude.
    assert_eq!(bit_buddy_samples[0], 0.1f32);
    // It is the same as the grain that Python wrote on this host, when that grain is there.
    let python_domain = "/dev/shm/mxl/domain-wbs-test-signals";
    for (catalog_number, signal_type) in [(1, "bitbuddy"), (2, "sine_1000"), (7, "sweep"), (5, "silence")] {
        if let Ok(entries) = fs::read_dir(python_domain) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(&format!("{:015}.mxl-flow", catalog_number)) {
                    let got = fs::read(entry.path().join("channels")).unwrap();
                    assert_eq!(got, synthesize_test_signal_buffer(signal_type, frame_count, 48000), "{}", signal_type);
                }
            }
        }
    }
}

/// Checks the ring writes, the reads at the ring end, the slices, the bins and the meters of a flow. Why: all readers use them.
#[test]
fn flow_ring_bins_and_slices() {
    let base = scratch("flow");
    let flow = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 4800, 256, "program");
    assert_eq!(fs::metadata(format!("{}/dom/fl/ring.data", base)).unwrap().len(), 38400);
    assert_eq!(fs::read(format!("{}/dom/fl/ring.header", base)).unwrap().len(), 64);
    let definition: Value = serde_json::from_str(&fs::read_to_string(format!("{}/dom/fl/flow_def.json", base)).unwrap()).unwrap();
    assert_eq!(definition["grain_duration_ns"], 5333333);
    let keys: Vec<_> = definition.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys[0], "domain_id");
    assert_eq!(keys[11], "created_at_tai_ns");

    let first_channel: Vec<f64> = (0..4000).map(|index| (index as f64) / 8000.0).collect();
    let second_channel: Vec<f64> = first_channel.iter().map(|sample| -sample).collect();
    flow.write_frames(&first_channel, &second_channel);
    flow.write_frames(&first_channel[..1000], &second_channel[..1000]); // It wraps: head 4000 -> 200.
    assert_eq!(flow.write_head(), 200);
    assert_eq!(flow.write_sequence(), 2);
    let header = flow.header();
    assert_eq!((header.write_head, header.write_sequence), (200, 2));

    // A planar read at the ring end: frames 4790..4810 -> ch0[790..800] of the 2nd write, then ch0[800..810].
    let planar = flow.read_planar(4790, 20);
    assert_eq!(planar.len(), 2);
    assert_eq!(planar[0][0], (790.0f64 / 8000.0) as f32);
    assert_eq!(planar[0][10], (800.0f64 / 8000.0) as f32);
    assert_eq!(planar[1][10], (-800.0f64 / 8000.0) as f32);

    let samples = flow.get_samples(4790, 20);
    assert_eq!(samples["is_wrapped"], true);
    assert_eq!(samples["slice1"], json!({"start": 4790, "length": 10}));
    assert_eq!(samples["slice2"], json!({"start": 0, "length": 10}));
    assert_eq!(samples["lead_frames"], 210);
    let samples = flow.get_samples(-10, 5);
    assert_eq!(samples["tail_index"], 4790);
    assert_eq!(samples["slice2"], Value::Null);

    // The waveform bins: frames_per_bin = 6.666… The wrap write refreshed bin 0 last.
    let waveform = flow.get_waveform_bins();
    assert_eq!(waveform["bins"], 720);
    assert_eq!(waveform["duration_sec"].as_f64(), Some(0.1));
    let first_channel_maxima = waveform["ch0_max"].as_array().unwrap();
    assert_eq!(first_channel_maxima[0].as_f64(), Some(wbs_values::round_to_places(806.0 / 8000.0, 5)));
    assert_eq!(waveform["ch1_max"][0].as_f64(), Some(0.0));

    // The meter reader integrates the newest window.
    flow.meter_read(4800);
    let (peak, _) = flow.meter_levels();
    assert!(peak[0] > 0.12 && peak[0] < 0.126);
    // A short pause holds the level; a writer that stopped lets the meters go dark.
    flow.meter_read(4800);
    assert!(flow.meter_levels().0[0] > 0.12);
    std::thread::sleep(wbs_mxl::METER_STALL);
    flow.meter_read(4800);
    assert_eq!(flow.meter_levels().0[0], 0.0);
    let ring_snapshot = flow.ring_snapshot(60);
    assert_eq!(ring_snapshot["channels"][0]["min"].as_array().unwrap().len(), 60);
    assert_eq!(ring_snapshot["meter_head"], 200);

    flow.clear();
    assert!(flow.read_planar(0, 4800)[0].iter().all(|&sample| sample == 0.0));
    let _ = fs::remove_dir_all(&base);
}

/// Checks the Test Signals publish, the home domains and the PCM (Pulse-Code Modulation) cursors of the engine. Why: the listen stream depends on them.
#[test]
fn engine_publish_and_pcm_cursor() {
    let base = scratch("engine");
    fs::create_dir_all(format!("{}/domain_1", base)).unwrap();
    fs::write(format!("{}/domain_1/domain_def.json", base), "{\"id\":\"x-id\",\"label\":\"exercise-4\"}").unwrap();
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let domain_folder = format!("{}/{}", base, WBS_TEST_SIGNALS_DOMAIN_FOLDER);
    assert_eq!(fs::read_to_string(format!("{}/options.json", domain_folder)).unwrap(),
               "{\n  \"urn:x-mxl:option:history_duration/v1.0\": 405333333\n}");
    let uuid1 = &test_signals_catalog()[0].uuid;
    for folder in [domain_folder.clone(), format!("{}/domain_1", base), format!("{}/domain_1/{}", base, WBS_TEST_SIGNALS_DOMAIN_FOLDER)] {
        let flow_folder = format!("{}/{}.mxl-flow", folder, uuid1);
        assert_eq!(fs::metadata(format!("{}/data", flow_folder)).unwrap().len(), 2064);
        assert_eq!(fs::metadata(format!("{}/channels", flow_folder)).unwrap().len(), 155_648);
    }
    let cbc: Value = serde_json::from_str(&fs::read_to_string(format!("{}/domain_1/{}.mxl-flow/flow_def.json", base, uuid1)).unwrap()).unwrap();
    assert_eq!(cbc["domain_id"], "x-id");

    // A CBC container (MXL root = domain_1) that writes into the nested test-signals domain.
    let clip = format!("{}/domain_1/{}/d72362ef-aec9-5b0f-a18d-91210871703d.mxl-flow", base, WBS_TEST_SIGNALS_DOMAIN_FOLDER);
    fs::create_dir_all(&clip).unwrap();
    fs::write(format!("{}/flow_def.json", clip),
              "{\"id\":\"d72362ef-aec9-5b0f-a18d-91210871703d\",\"label\":\"clip-player-audio\",\"format\":\"urn:x-nmos:format:audio\",\"channel_count\":1}").unwrap();

    let domains = test_engine.scan_all_domains();
    assert!(domains.get("Ward-Beck Test Signals").is_some());
    let test_signal_flows = domains["Ward-Beck Test Signals"]["flows"].as_array().unwrap();
    assert!(test_signal_flows.iter().any(|flow| flow["flow_id"] == "d72362ef-aec9-5b0f-a18d-91210871703d" && same_path(&flow["path"], &clip)));
    assert_eq!(test_signal_flows.iter().filter(|flow| flow["flow_id"] == uuid1.as_str()).count(), 1);
    assert!(domains.get("exercise-4").is_some());
    // The Test Signals in two domains: the home is the Test Signals domain, and the domain_1 copy points there.
    let home = test_signal_flows.iter().find(|flow| flow["flow_id"] == uuid1.as_str()).unwrap();
    assert_eq!(home["home"], true);
    assert_eq!(home["also_in"], json!(["exercise-4"]));
    assert!(home.get("_depth").is_none() && home.get("_def_domain_id").is_none());
    let exercise_flows = domains["exercise-4"]["flows"].as_array().unwrap();
    let away = exercise_flows.iter().find(|flow| flow["flow_id"] == uuid1.as_str()).unwrap();
    assert_eq!((away["home"].clone(), away["home_domain"].clone()), (json!(false), json!("Ward-Beck Test Signals")));
    assert!(exercise_flows.iter().all(|flow| flow["home"] == false));
    assert_eq!(test_engine.find_external(uuid1).unwrap()["domain_label"], "Ward-Beck Test Signals");
    assert_eq!(domains["domain-wbs-dmf-01"]["flows"].as_array().unwrap().len(), test_engine.flow_ids().len());

    // The cursor arithmetic of an engine flow.
    let master = test_engine.master_flow();
    let chunk = test_engine.get_flow_pcm("wbs-flow-master-stereo", -1, 9600).unwrap();
    assert_eq!((chunk.cursor, chunk.frames, chunk.payload.len()), (0, 0, 0));
    let samples: Vec<f64> = (0..1000).map(|index| index as f64 / 1000.0).collect();
    master.write_frames(&samples, &samples);
    let chunk = test_engine.get_flow_pcm("wbs-flow-master-stereo", 0, 9600).unwrap();
    assert_eq!((chunk.cursor, chunk.frames, chunk.channels, chunk.payload.len()), (1000, 1000, 6, 24000), "X67-1 is 5.1");
    assert_eq!(&chunk.payload[4..8], &(0.001f64 as f32).to_le_bytes());
    let chunk = test_engine.get_flow_pcm("wbs-flow-master-stereo", 1000, 9600).unwrap();
    assert_eq!(chunk.frames, 0);
    let chunk = test_engine.get_flow_pcm("wbs-flow-master-stereo", 0, 10).unwrap(); // The maximum is at least 256.
    assert_eq!(chunk.frames, 256);
    assert_eq!(&chunk.payload[0..4], &(0.744f64 as f32).to_le_bytes());

    // Test Signals: a wall-clock cursor in absolute frames.
    let id = test_signals_catalog()[1].uuid.clone();
    let chunk = test_engine.get_flow_pcm(&id, -1, 9600).unwrap();
    assert_eq!(chunk.frames, 0);
    assert!(chunk.cursor > 0);
    let second_chunk = test_engine.get_flow_pcm(&id, chunk.cursor - 480, 9600).unwrap();
    assert!(second_chunk.frames >= 480 && second_chunk.frames < 9600);
    assert_eq!(second_chunk.payload.len(), second_chunk.frames * 2 * 4);
    let third_chunk = test_engine.get_flow_pcm(&id, chunk.cursor - 1_000_000, 9600).unwrap();
    assert_eq!(third_chunk.frames, 9600);
    let fourth_chunk = test_engine.get_flow_pcm(&id, chunk.cursor + 100_000, 9600).unwrap();
    assert_eq!(fourth_chunk.frames, 0);
    assert!(test_engine.get_flow_pcm("nope", 0, 9600).is_none());

    let levels = test_engine.get_flow_levels(&id);
    assert_eq!(levels["label"], "POD-33-1kHz-Reference");
    assert_eq!(levels["channel_count"], 2);
    let waveform = test_engine.get_external_flow_waveform(&id);
    assert_eq!(waveform["buffer_length"], 19456);
    assert_eq!(waveform["duration_sec"].as_f64(), Some(0.405));
    assert_eq!(test_engine.get_flow_levels("nope")["error"], "flow not found");

    let telemetry = test_engine.get_telemetry();
    let keys: Vec<_> = telemetry.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["domain_id", "shm_base_dir", "active_source", "flows", "domains", "tai_epoch_ns", "ntp_sec", "second_of_10", "buffer_duration_sec"]);
    let rings = test_engine.get_rings(60);
    assert_eq!(rings["flows"].as_array().unwrap().len(), test_engine.flow_ids().len());
    assert_eq!(test_engine.stop_generators()[..2], ["wbs-flow-ref-tone", "wbs-flow-bit-spitter"]);
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Runs the real engine for 2 seconds (without parec when it is not available), to compare the files by hand.
/// Run it by hand: WBS_SHM_BASE=<folder> cargo test --lib mxl::tests::live_engine -- --ignored
/// Why: a check by hand against the Python engine's files.
#[test]
#[ignore]
fn live_engine() {
    let live = engine();
    live.start("wbs_meter_tap.monitor");
    std::thread::sleep(Duration::from_secs(2));
    println!("{}", live.get_rings(4));
    println!("{}", live.get_flow_levels("wbs-flow-ref-tone"));
    live.stop();
    std::thread::sleep(Duration::from_millis(700));
}

/// Checks each rule of `mark_home_domains`. Why: each flow must show one time, in its home domain.
#[test]
fn a_flow_in_several_domains_has_one_home() {
    let flow_entry = |id: &str, definition_domain_id: &str, grouphint: &str, depth: u64| {
        json!({"flow_id": id, "_def_domain_id": definition_domain_id, "grouphint": grouphint, "_depth": depth})
    };
    let mut domains = Map::new();
    domains.insert("exercise-4".into(), json!({"id": "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "label": "exercise-4", "flows": [
        flow_entry("25030044-0440-4415-8000-000000000002", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
        flow_entry("aaaaaaaa-0000-0000-0000-000000000001", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
        flow_entry("named", "", "Studio B", 0),
        flow_entry("only-here", "", "", 0),
    ]}));
    domains.insert("Studio B".into(), json!({"id": "b", "label": "Studio B", "flows": [
        flow_entry("aaaaaaaa-0000-0000-0000-000000000001", "b", "", 1),
        flow_entry("named", "", "Studio B", 0),
    ]}));
    domains.insert("Ward-Beck Test Signals".into(), json!({"id": "25030044-0440-4415-8000-000000000000", "label": "Ward-Beck Test Signals", "flows": [
        flow_entry("25030044-0440-4415-8000-000000000002", "25030044-0440-4415-8000-000000000000", "", 0),
    ]}));
    mark_home_domains(&mut domains);
    let get = |domain_key: &str, id: &str| domains[domain_key]["flows"].as_array().unwrap().iter().find(|flow| flow["flow_id"] == id).unwrap().clone();
    // Rule 1: the UUID (Universally Unique Identifier) namespace.
    let namespace_flow = "25030044-0440-4415-8000-000000000002";
    assert_eq!(get("Ward-Beck Test Signals", namespace_flow)["home"], true);
    assert_eq!(get("Ward-Beck Test Signals", namespace_flow)["also_in"], json!(["exercise-4"]));
    assert_eq!(get("exercise-4", namespace_flow)["home_domain"], "Ward-Beck Test Signals");
    // Rule 2: the grouphint names one domain.
    assert_eq!(get("Studio B", "named")["home"], true);
    assert_eq!(get("exercise-4", "named")["home"], false);
    // Rule 3: each copy names its own domain. The copy with the least nesting wins.
    let nested_flow = "aaaaaaaa-0000-0000-0000-000000000001";
    assert_eq!(get("exercise-4", nested_flow)["home"], true);
    assert_eq!(get("Studio B", nested_flow)["home_domain"], "exercise-4");
    // A flow in one domain is home. Nothing else is added.
    let only_here = get("exercise-4", "only-here");
    assert_eq!(only_here["home"], true);
    assert!(only_here.get("also_in").is_none() && only_here.get("_depth").is_none());
}

/// Checks that a locked write head follows `clock_position`. Why: the eye's spokes must stay on the TAI (International Atomic Time) seconds.
#[test]
fn the_write_head_is_phase_locked_to_tai() {
    // A 10-second ring at 48 kilohertz: TAI …0.000 seconds is position 0, …3.5 seconds is 3.5 × 48000.
    assert_eq!(clock_position(1_700_000_000_000_000_000, 48000, 480_000), 0);
    assert_eq!(clock_position(1_700_000_003_500_000_000, 48000, 480_000), 168_000);
    let base = scratch("clock");
    let flow = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 480_000, 256, "program");
    flow.set_clock_locked(true);
    let silence = vec![0.0f64; 480];
    flow.write_frames(&silence, &silence);
    let now = clock_position(current_tai_nanoseconds(), 48000, 480_000);
    let offset = (flow.write_head() as i64 - now as i64).rem_euclid(480_000);
    assert!(offset.min(480_000 - offset) < 2400, "head {} vs clock {}", flow.write_head(), now);
}

/// Makes a CBC MXL continuous flow that another writer owns:
/// `<domain folder>/<id>.mxl-flow/{flow_def.json, data, channels}`. `channels` is planar float32: sample
/// channel × ring_length + frame holds channel × 10000 + frame (exact in f32). The writer's absolute head index (a
/// 64-bit unsigned number at 0xC8) is set to `absolute_head`.
/// Why: the external-flow tests here and in plugin.rs need a flow of another writer.
pub(crate) fn fake_cbc_flow(domain_folder: &Path, id: &str, flow_definition: &str, header_channels: u32, ring_length: u32, absolute_head: u64) -> std::path::PathBuf {
    let flow_folder = domain_folder.join(format!("{}.mxl-flow", id));
    fs::create_dir_all(&flow_folder).unwrap();
    fs::write(flow_folder.join("flow_def.json"), flow_definition).unwrap();
    let mut data = create_mxl_data_header(id, header_channels, 48000, 480, ring_length);
    assert_eq!(data.len(), 2064);
    data[0xC8..0xD0].copy_from_slice(&absolute_head.to_le_bytes());
    fs::write(flow_folder.join("data"), data).unwrap();
    let mut samples = Vec::with_capacity(header_channels as usize * ring_length as usize * 4);
    for channel_index in 0..header_channels {
        for frame_index in 0..ring_length {
            samples.extend_from_slice(&((channel_index * 10000 + frame_index) as f32).to_le_bytes());
        }
    }
    fs::write(flow_folder.join("channels"), samples).unwrap();
    flow_folder
}

const CBC_ID: &str = "d72362ef-aec9-5b0f-a18d-91210871703d";

/// Checks the head and the reads of an external flow, and its cache. Why: the receivers read other writers' flows.
#[test]
fn external_flow_head_and_wrapping_planar_reads() {
    let base = scratch("extflow");
    let domain_folder = Path::new(&base).join("cbc-dom");
    fs::create_dir_all(&domain_folder).unwrap();
    fs::write(domain_folder.join("domain_def.json"), "{\"id\":\"cbc-id\",\"label\":\"CBC\"}").unwrap();
    let definition = format!("{{\"id\":\"{}\",\"label\":\"clip-player-audio\",\"channel_count\":2,\"sample_rate\":{{\"numerator\":44100,\"denominator\":1}}}}", CBC_ID);
    let flow_folder = fake_cbc_flow(&domain_folder, CBC_ID, &definition, 2, 1000, 7 * 1000 + 250);
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);

    let flow = test_engine.external_flow(CBC_ID).expect("external flow");
    assert_eq!((flow.channel_count, flow.sample_rate, flow.quantum, flow.buffer_length), (2, 44100, 480, 1000));
    assert_eq!((flow.label.as_str(), flow.domain_id.as_str()), ("clip-player-audio", "CBC"));
    assert_eq!(flow.folder, flow_folder);
    assert_eq!(flow.write_head(), Some(250)); // Absolute 7250 modulo 1000.

    // A plain read.
    let planar = flow.read_planar(10, 5);
    assert_eq!(planar, vec![vec![10.0, 11.0, 12.0, 13.0, 14.0], vec![10010.0, 10011.0, 10012.0, 10013.0, 10014.0]]);
    // A read at the ring end: 990..1000, then 0..10.
    let planar = flow.read_planar(990, 20);
    assert_eq!(planar.len(), 2);
    let first_wanted: Vec<f32> = (990..1000).chain(0..10).map(|index| index as f32).collect();
    let second_wanted: Vec<f32> = first_wanted.iter().map(|sample| sample + 10000.0).collect();
    assert_eq!(planar[0], first_wanted);
    assert_eq!(planar[1], second_wanted);
    // A start after the ring end wraps too. The count is limited to the ring.
    assert_eq!(flow.read_planar(1990, 20)[0], first_wanted);
    let all = flow.read_planar(500, 5000);
    assert_eq!(all[0].len(), 1000);
    assert_eq!((all[0][0], all[0][499], all[0][500], all[0][999]), (500.0, 999.0, 0.0, 499.0));

    // The head moves. The next read sees it (the head itself is not in the cache).
    let mut data = fs::read(flow_folder.join("data")).unwrap();
    data[0xC8..0xD0].copy_from_slice(&(8u64 * 1000 + 999).to_le_bytes());
    fs::write(flow_folder.join("data"), &data).unwrap();
    assert_eq!(flow.write_head(), Some(999));

    // The descriptor stays in the cache for 5 seconds. A changed header is not read again while the flow stays.
    let mut data = fs::read(flow_folder.join("data")).unwrap();
    data[0x8C..0x90].copy_from_slice(&500u32.to_le_bytes());
    fs::write(flow_folder.join("data"), &data).unwrap();
    assert_eq!(test_engine.external_flow(CBC_ID).unwrap().buffer_length, 1000);
    // A flow that its writer removed is looked up again (gone), and a held descriptor reads nothing.
    fs::remove_dir_all(&flow_folder).unwrap();
    assert!(test_engine.external_flow(CBC_ID).is_none());
    assert_eq!(flow.write_head(), None);
    assert!(flow.read_planar(0, 10).is_empty());
    assert!(test_engine.external_flow("no-such-flow").is_none());
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Checks the defaults of an external flow when flow_def.json gives less. Why: CBC flows do not always give all fields.
#[test]
fn external_flow_header_fallbacks() {
    let base = scratch("extflow-hdr");
    let domain_folder = Path::new(&base).join("cbc-dom");
    fs::create_dir_all(&domain_folder).unwrap();
    // No channel_count / sample_rate in flow_def.json: the channels come from 0x88, and the rate is 48 kilohertz.
    fake_cbc_flow(&domain_folder, "flow-a", "{\"id\":\"flow-a\",\"label\":\"A\"}", 3, 64, 64 + 5);
    // buffer_length 0 is not a ring that can be used.
    fake_cbc_flow(&domain_folder, "flow-z", "{\"id\":\"flow-z\"}", 2, 0, 0);
    // A flow folder without a `data` header (our own ring.* layout) is not an external flow.
    let no_data_folder = domain_folder.join("flow-n.mxl-flow");
    fs::create_dir_all(&no_data_folder).unwrap();
    fs::write(no_data_folder.join("flow_def.json"), "{\"id\":\"flow-n\"}").unwrap();
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let flow = test_engine.external_flow("flow-a").unwrap();
    assert_eq!((flow.channel_count, flow.sample_rate, flow.quantum, flow.buffer_length), (3, 48000, 480, 64));
    assert_eq!(flow.write_head(), Some(5));
    let planar = flow.read_planar(62, 4);
    assert_eq!(planar, vec![vec![62.0, 63.0, 0.0, 1.0], vec![10062.0, 10063.0, 10000.0, 10001.0], vec![20062.0, 20063.0, 20000.0, 20001.0]]);
    assert_eq!(flow.domain_id, "cbc-dom"); // No domain_def.json: the folder name is the label.
    assert!(test_engine.external_flow("flow-z").is_none());
    assert!(test_engine.external_flow("flow-n").is_none());
    // It is found by the folder name too.
    assert!(test_engine.external_flow("flow-a.mxl-flow").is_some());
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Checks the nested walk and the merge of domains with the same label. Why: CBC containers nest domains.
#[test]
fn scan_walks_nested_domains_and_merges_labels() {
    let base = scratch("scan");
    let base_path = Path::new(&base);
    let definition_of = |id: &str| format!("{{\"id\":\"{}\",\"label\":\"{}\"}}", id, id);
    // Nested 4 levels through plain folders (no domain_def.json, no flows).
    let deep = base_path.join("p0/p1/p2/p3/deep-dom");
    fake_cbc_flow(&deep, "deep-flow", &definition_of("deep-flow"), 1, 16, 0);
    // One more level is after the end of the walk.
    let too_deep = base_path.join("q0/q1/q2/q3/q4/too-deep-dom");
    fake_cbc_flow(&too_deep, "too-deep-flow", &definition_of("too-deep-flow"), 1, 16, 0);
    // Two folders with the same domain label: they merge, and the shared flow shows one time.
    for (domain_folder, own) in [("cbc-a", "only-a"), ("x/cbc-b", "only-b")] {
        let domain_path = base_path.join(domain_folder);
        fs::create_dir_all(&domain_path).unwrap();
        fs::write(domain_path.join("domain_def.json"), "{\"id\":\"cbc\",\"label\":\"CBC Shared\"}").unwrap();
        fake_cbc_flow(&domain_path, "shared-flow", &definition_of("shared-flow"), 1, 16, 0);
        fake_cbc_flow(&domain_path, own, &definition_of(own), 1, 16, 0);
    }
    // An empty domain counts when it has a domain_def.json.
    fs::create_dir_all(base_path.join("empty-dom")).unwrap();
    fs::write(base_path.join("empty-dom/domain_def.json"), "{\"label\":\"Empty\"}").unwrap();
    fs::create_dir_all(base_path.join("just-a-folder/sub")).unwrap();

    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let domains = test_engine.scan_all_domains();
    let domain_map = domains.as_object().unwrap();
    for plain in ["p0", "p1", "p2", "p3", "q0", "x", "just-a-folder", "sub", "too-deep-dom"] {
        assert!(domain_map.get(plain).is_none(), "{} should be skipped", plain);
    }
    assert!(domain_map.get("Empty").is_some());
    assert_eq!(domain_map["Empty"]["flows"].as_array().unwrap().len(), 0);
    let deep_domain = &domain_map["deep-dom"];
    assert!(same_path(&deep_domain["path"], &deep.to_string_lossy()), "{} vs {}", deep_domain["path"], deep.display());
    let deep_flow = &deep_domain["flows"][0];
    assert_eq!((deep_flow["flow_id"].as_str(), deep_flow["folder"].as_str()), (Some("deep-flow"), Some("deep-flow.mxl-flow")));
    assert_eq!(deep_flow["active"], false);
    assert!(deep_flow["started_at"].as_f64().unwrap() > 1.6e9);
    let age = deep_flow["age_sec"].as_f64().unwrap();
    assert!((0.0..60.0).contains(&age), "age {}", age);
    assert!(test_engine.external_flow("deep-flow").is_some());
    assert!(test_engine.external_flow("too-deep-flow").is_none());

    let shared = domain_map["CBC Shared"]["flows"].as_array().unwrap();
    let ids: Vec<&str> = shared.iter().filter_map(|flow| flow["flow_id"].as_str()).collect();
    assert_eq!(ids.iter().filter(|id| **id == "shared-flow").count(), 1, "{:?}", ids);
    assert!(ids.contains(&"only-a") && ids.contains(&"only-b"), "{:?}", ids);
    assert_eq!(ids.len(), 3);
    assert!(shared.iter().all(|flow| flow["domain_id"] == "cbc" && flow["domain_label"] == "CBC Shared"));
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}


/// Checks the channel count of the sources and the 5.1 fold-down. Why: the bridge reads 5.1 points whole.
#[test]
fn master_51_channels_and_fold() {
    use super::*;
    use wbs_plugin::buses::fold_51;
    assert_eq!(source_channels("wbs_meter_tap.monitor"), 6);
    assert_eq!(source_channels("alsa_input.usb.monitor"), 2);
    assert_eq!(fold_51(0.5, -0.25, 0.0, 0.0, 0.0), (0.5, -0.25));
    let (left, right) = fold_51(0.0, 0.0, 0.5, 0.0, 0.5);
    assert!((left - 0.3536).abs() < 1e-3 && (right - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
}

/// A read of the levels of a listed, unborn flow of another process asks its writer for the ring; a born ring asks
/// nothing. Why: in a split Tap the PL400 1 cart played into a flow that stayed unborn: its levels were empty and its
/// AES67 transmitter sent nothing (Self-Test stages 2-6 failed, 2026-12-18).
#[test]
fn levels_of_an_unborn_flow_of_another_process_want_its_ring() {
    static ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    wbs_mxl::provide_remote_birth(|id| ASKED.lock().unwrap().push(id.to_string()));
    let base = scratch("unborn-levels");
    let domain = "domain-wbs-dmf-01";
    // The writer is another process: its flows are not this engine's. A listing (WBS_RINGS_LISTED) has only
    // flow_def.json with "unborn": true.
    let other = wbs_mxl::MxlFlow::new(&base, domain, "wbs-other-unborn", "OTHER", 48000, 2, 4800, 256, "generator");
    let mut definition = other.flow_definition();
    definition["unborn"] = serde_json::Value::Bool(true);
    fs::create_dir_all(other.flow_folder()).unwrap();
    // (A test build may make every ring at once, WBS_RINGS_EAGER / unlocked-clock: take them away again.)
    for file_name in ["ring.header", "ring.data"] {
        let _ = fs::remove_file(Path::new(&other.flow_folder()).join(file_name));
    }
    fs::write(Path::new(&other.flow_folder()).join("flow_def.json"), serde_json::to_vec(&definition).unwrap()).unwrap();
    // A born ring of another process: read as it is, no ask.
    let born = wbs_mxl::MxlFlow::new(&base, domain, "wbs-other-born", "BORN", 48000, 2, 4800, 256, "generator");
    born.birth();
    let test_engine = MxlEngine::with_base(domain, &base);
    assert!(test_engine.flow("wbs-other-unborn").is_none() && test_engine.flow("wbs-other-born").is_none(), "flows of another process");
    let levels = test_engine.get_flow_levels("wbs-other-unborn");
    assert!(levels["peak_db"].as_array().unwrap().iter().all(|value| value.as_f64() <= Some(-120.0)), "no ring yet: no levels ({levels})");
    test_engine.get_flow_levels("wbs-other-born");
    let started = std::time::Instant::now();
    while !ASKED.lock().unwrap().iter().any(|asked_id| asked_id == "wbs-other-unborn") && started.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    let asked = ASKED.lock().unwrap().clone();
    assert!(asked.iter().any(|asked_id| asked_id == "wbs-other-unborn"), "the levels asked the writer for the ring: {asked:?}");
    assert!(!asked.iter().any(|asked_id| asked_id == "wbs-other-born"), "a born ring is not asked for: {asked:?}");
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// A level change in a flow that another process writes shows through the engine within 100 milliseconds: its levels and its
/// PCM read the writer's ring at the live edge (wbs_mxl RingMap). Why: Tap #82: the engine read such a flow from a copy
/// of the whole ring kept up to 5 seconds, so its meters and its AES67 (Audio Engineering Society standard 67)
/// transmitter could be 5 seconds late. The writer here is a
/// flow that is not the engine's (as a flow of another process is): the engine reads it by its folder only.
#[test]
fn a_level_change_of_another_process_shows_within_100_milliseconds() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let base = scratch("live-edge");
    let domain = "domain-wbs-dmf-01";
    let writer_flow = Arc::new(wbs_mxl::MxlFlow::new(&base, domain, "wbs-other-live", "OTHER", 48000, 2, 480_000, 256, "generator"));
    writer_flow.set_clock_locked(false);
    writer_flow.birth();
    let level = Arc::new(AtomicU32::new(0.1f32.to_bits()));
    let stop = Arc::new(AtomicBool::new(false));
    // The writer: 5-millisecond blocks at their real pace.
    let writer = {
        let (writer_flow, level, stop) = (writer_flow.clone(), level.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let value = f32::from_bits(level.load(Ordering::Acquire)) as f64;
                wbs_mxl::write_planar(&writer_flow, &[vec![value; 240], vec![-value; 240]]);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
    };
    let test_engine = MxlEngine::with_base(domain, &base);
    assert!(test_engine.flow("wbs-other-live").is_none(), "a flow of another process");
    let peak = |test_engine: &MxlEngine| test_engine.get_flow_levels("wbs-other-live")["peak_db"][0].as_f64().unwrap_or(-120.0);
    let started = std::time::Instant::now();
    while (peak(&test_engine) - -20.0).abs() > 0.1 && started.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!((peak(&test_engine) - -20.0).abs() <= 0.1, "the first level is read ({})", peak(&test_engine));
    let cursor = test_engine.get_flow_pcm("wbs-other-live", -1, 9600).unwrap().cursor;
    // The change: -20 dBFS → -6.02 dBFS.
    level.store(0.5f32.to_bits(), Ordering::Release);
    let started = std::time::Instant::now();
    let (mut seen_level, mut seen_pcm) = (None, None);
    while (seen_level.is_none() || seen_pcm.is_none()) && started.elapsed().as_millis() < 1000 {
        if seen_level.is_none() && (peak(&test_engine) - -6.02).abs() <= 0.1 {
            seen_level = Some(started.elapsed());
        }
        if seen_pcm.is_none() {
            let chunk = test_engine.get_flow_pcm("wbs-other-live", cursor, 48000).unwrap();
            let frame_count = chunk.frames;
            let last = (frame_count > 0).then(|| f32::from_le_bytes(chunk.payload[(frame_count - 1) * 4..frame_count * 4].try_into().unwrap()));
            if last == Some(0.5) {
                seen_pcm = Some(started.elapsed());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    stop.store(true, Ordering::Release);
    writer.join().unwrap();
    println!("level change seen: levels after {seen_level:?}, PCM after {seen_pcm:?}");
    assert!(seen_level.is_some_and(|elapsed| elapsed.as_millis() < 100), "the levels show the change within 100 ms: {seen_level:?}");
    assert!(seen_pcm.is_some_and(|elapsed| elapsed.as_millis() < 100), "the PCM carries the change within 100 ms: {seen_pcm:?}");
    // A writer that stopped is silent after 1 second, not its last level for ever. A meter of it is still a reader:
    // its place reads the mark and starts again.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mark = Path::new(writer_flow.flow_folder()).join("read.stamp");
    let _ = fs::remove_file(&mark);
    assert!(peak(&test_engine) <= -120.0, "a stopped writer reads silent ({})", peak(&test_engine));
    assert!(mark.exists(), "a meter read of a stopped writer marks the flow");
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Commits `frames` more frames on a libmxl continuous flow: its head index (at 0xC8 of `data`) moves, in place.
/// Why: a libmxl writer advances only this at a commit.
fn commit_to_cbc_flow(flow_folder: &Path, frames: u64) {
    use std::io::{Seek, SeekFrom, Write};
    let mut data_file = fs::OpenOptions::new().read(true).write(true).open(flow_folder.join("data")).unwrap();
    let mut bytes = [0u8; 8];
    data_file.seek(SeekFrom::Start(0xC8)).unwrap();
    data_file.read_exact(&mut bytes).unwrap();
    data_file.seek(SeekFrom::Start(0xC8)).unwrap();
    data_file.write_all(&(u64::from_le_bytes(bytes) + frames).to_le_bytes()).unwrap();
}

/// A libmxl writer that died leaves its ring behind: its levels read silent and it gives no PCM (Pulse-Code
/// Modulation) frames; both come back with its next commit. Why: Ward-Beck-Audio-Tap#135: the old ring was read on the
/// wall clock for ever, so an AES67 (Audio Engineering Society standard 67) transmitter kept sending it.
#[test]
fn a_dead_libmxl_writer_reads_silent_and_gives_no_frames() {
    let base = scratch("dead-writer");
    let domain_folder = Path::new(&base).join("cbc-dom");
    fs::create_dir_all(&domain_folder).unwrap();
    fs::write(domain_folder.join("domain_def.json"), "{\"id\":\"cbc-id\",\"label\":\"CBC\"}").unwrap();
    let definition = format!("{{\"id\":\"{CBC_ID}\",\"label\":\"clip\",\"channel_count\":2,\"sample_rate\":{{\"numerator\":48000,\"denominator\":1}}}}");
    let flow_folder = fake_cbc_flow(&domain_folder, CBC_ID, &definition, 2, 48000, 0);
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let peak = || test_engine.get_flow_levels(CBC_ID)["peak_db"][0].as_f64().unwrap_or(-120.0);
    let wait = |milliseconds: u64| std::thread::sleep(std::time::Duration::from_millis(milliseconds));
    // The frames of one read, 20 milliseconds after the cursor was taken.
    let frames_after_a_moment = || {
        let cursor = test_engine.get_flow_pcm(CBC_ID, -1, 9600).unwrap().cursor;
        wait(20);
        test_engine.get_flow_pcm(CBC_ID, cursor, 9600).unwrap().frames
    };

    // The writer lives: it commits between the looks.
    peak();
    commit_to_cbc_flow(&flow_folder, 480);
    assert!(peak() > -120.0, "a live writer has levels ({})", peak());
    assert!(frames_after_a_moment() > 0, "a live writer gives frames");
    // A short pause does not blink the meters.
    wait(100);
    assert!(peak() > -120.0, "a short pause is not a stop ({})", peak());

    // The writer died: no commit for longer than the limit of the meters.
    wait(700);
    assert_eq!(peak(), -120.0, "a dead writer reads silent");
    assert_eq!(frames_after_a_moment(), 0, "a dead writer gives no frames");

    // It writes again.
    commit_to_cbc_flow(&flow_folder, 480);
    assert!(peak() > -120.0, "it comes back ({})", peak());
    assert!(frames_after_a_moment() > 0, "its frames come back");
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}

/// The Test Signals are fixed grains with no live writer, played in a loop: they keep their levels and their frames.
/// Why: Ward-Beck-Audio-Tap#135: their head never moves, and they are not dead.
#[test]
fn test_signals_play_on_with_a_still_head() {
    let base = scratch("looped");
    let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let tone = test_signals_catalog()[1].uuid.clone();
    let cursor = test_engine.get_flow_pcm(&tone, -1, 9600).unwrap().cursor;
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(test_engine.get_flow_levels(&tone)["peak_db"][0].as_f64().unwrap() > -30.0);
    assert!(test_engine.get_flow_pcm(&tone, cursor, 9600).unwrap().frames > 0);
    test_engine.stop();
    let _ = fs::remove_dir_all(&base);
}
