// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The unit tests of the MXL application: the ring format, the engine, the Test Signals, the scan and the
//! external flows.
//!
//! Why a separate file: the tests are one job, apart from the code that they test. plugin.rs uses `scratch` and
//! `fake_cbc_flow` (`crate::tests::...`).

/// Gives true when the JSON path is `want`, with any separator (Windows joins with '\\', the tests' format! with '/').
/// Why: the tests run on Windows too.
fn same_path(v: &serde_json::Value, want: &str) -> bool {
    v.as_str().map(|p| p.replace('\\', "/") == want.replace('\\', "/")).unwrap_or(false)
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
    let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let d = e.devices();
    let ids: Vec<&str> = d.iter().map(|x| x.id.as_str()).collect();
    let mut want = vec!["ref-tone", "ref-tone-2", "ref-tone-3", "ref-tone-4", "ref-tone-low", "bit-spitter", "8ch-id", "8ch-diagonal"];
    want.extend(["bit-spitter-1", "bit-spitter-2", "bit-spitter-4", "bit-spitter-8", "bit-spitter-16", "bit-spitter-8-44k1", "bit-spitter-4-88k2", "bit-spitter-4-96k", "bit-spitter-arp", "shepard-up", "shepard-down"]);
    assert_eq!(&ids[..want.len()], &want[..]);
    assert_eq!(ids.len(), want.len() + wbs_plugin::batch::FLOWS.len());
    assert!(ids[want.len()..].iter().all(|i| i.starts_with("batch-")));
    assert!(d.iter().all(|x| x.kind == "generator" && x.writes.len() == 1 && !x.on), "nothing runs before start()");
    assert_eq!(d[0].writes, ["wbs-flow-ref-tone"]);
    let _ = fs::remove_dir_all(&base);
}

/// Gives a new empty scratch folder for one test (under WBS_TEST_SCRATCH, else the temp folder).
/// Why: each test writes its own domains and flows.
pub(crate) fn scratch(name: &str) -> String {
    let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    let p = Path::new(&root).join(format!("mxl-unit-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p.to_string_lossy().into_owned()
}

/// Checks the ring.header bytes against bytes from the Python engine. Why: the layout must stay byte-identical.
#[test]
fn header_packing() {
    let h = pack_header(7936, 22531, 0x18ea_8926_2f5b_5000, 0, 0, 256, 48000, 2, 480000);
    assert_eq!(h.len(), 64);
    assert_eq!(&h[0..4], b"1LXM");
    // The bytes captured from the Python ring.header.
    let want: [u8; 56] = [
        0x31, 0x4c, 0x58, 0x4d, 0x01, 0, 0, 0, 0x00, 0x1f, 0, 0, 0, 0, 0, 0, 0x03, 0x58, 0, 0, 0, 0, 0, 0, 0x00, 0x50,
        0x5b, 0x2f, 0x26, 0x89, 0xea, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0x00, 0x01, 0, 0, 0x80, 0xbb, 0, 0, 0x02, 0, 0, 0,
        0x00, 0x53, 0x07, 0x00,
    ];
    assert_eq!(&h[..56], &want[..]);
    assert_eq!(&h[56..], &[0u8; 8]);
    let u = unpack_header(&h);
    assert_eq!(u.magic, HEADER_MAGIC);
    assert_eq!(u.write_head, 7936);
    assert_eq!(u.write_seq, 22531);
    assert_eq!(u.buffer_length, 480000);
}

/// Checks the fields of the 2064-byte MXL data header. Why: CBC and EBU DMF readers read these offsets.
#[test]
fn data_header_layout() {
    let d = create_mxl_data_header("25030044-0440-4416-8000-000000000001", 2, 48000, 480, 19456);
    assert_eq!(d.len(), 2064);
    assert_eq!(&d[0..8], &[1, 0, 0, 0, 0, 8, 0, 0]);
    assert_eq!(&d[8..24], &[0x25, 0x03, 0x00, 0x44, 0x04, 0x40, 0x44, 0x16, 0x80, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(&d[0x18..0x20], &2u64.to_le_bytes());
    assert_eq!(&d[0x20..0x30], &[0x80, 0xbb, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&d[0x30..0x40], &[0xe0, 1, 0, 0, 0xe0, 1, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    assert_eq!(&d[0x88..0x90], &[2, 0, 0, 0, 0, 0x4c, 0, 0]);
    assert_eq!(&d[0xd0..0xd8], &d[0xd8..0xe0]);
    assert!(d[0x800..].iter().all(|&b| b == 0));
}

/// Checks the form of the Ward-Beck Test Signal UUIDs. Why: the ids must stay the same as the Python ids.
#[test]
fn uuid_format() {
    assert_eq!(wbs_uuid(1, "192.168.1.50"), "25030192-1680-0105-0000-000000000001");
    assert_eq!(wbs_uuid(0, "44.44.44.8"), "25030044-0440-4400-8000-000000000000");
    assert_eq!(wbs_uuid(9, "bogus"), "25030127-0000-0000-1000-000000000009");
    assert_eq!(wbs_uuid(3, "1.2.3.256"), wbs_uuid(3, "127.0.0.1"));
    let cat = test_signals_catalog_for("44.44.16.8");
    assert_eq!(cat.len(), 9);
    assert_eq!(cat[7].uuid, "25030044-0440-1600-8000-000000000008");
    assert_eq!(cat[0].flow_id, "wbs-abb1-bit-spitter");
}

/// Checks the Test Signals grains (size, form, first samples, the Python grain when present). Why: readers compare them.
#[test]
fn test_signal_synthesis() {
    let n = TEST_SIGNAL_FRAMES;
    for t in ["sine_1000", "sine_400", "sine_100", "silence", "pink_noise", "sweep", "bitbuddy", "master", "demarc"] {
        let b = synthesize_test_signal_buffer(t, n, 48000);
        assert_eq!(b.len(), 155_648, "{}", t);
        let f = bytes_to_f32(&b);
        // Interleaved stereo, with the two channels identical.
        assert!(f.chunks(2).all(|p| p[0].to_bits() == p[1].to_bits()), "{}", t);
        assert!(f.iter().all(|v| v.abs() <= 0.1 + 1e-6), "{}", t);
    }
    let s = bytes_to_f32(&synthesize_test_signal_buffer("sine_1000", 64, 48000));
    assert_eq!(s[0], 0.0);
    assert_eq!(s[2], (0.1 * (2.0 * std::f64::consts::PI * 1000.0 / 48000.0).sin()) as f32);
    let bb = bytes_to_f32(&synthesize_test_signal_buffer("bitbuddy", 4, 48000));
    // LFSR 0x7ACE: bit0^bit1 = 0^1 = 1 -> +amp.
    assert_eq!(bb[0], 0.1f32);
    // It is the same as the grain that Python wrote on this host, when that grain is there.
    let py = "/dev/shm/mxl/domain-wbs-test-signals";
    for (i, t) in [(1, "bitbuddy"), (2, "sine_1000"), (7, "sweep"), (5, "silence")] {
        if let Ok(rd) = fs::read_dir(py) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(&format!("{:015}.mxl-flow", i)) {
                    let got = fs::read(e.path().join("channels")).unwrap();
                    assert_eq!(got, synthesize_test_signal_buffer(t, n, 48000), "{}", t);
                }
            }
        }
    }
}

/// Checks that the JSON numbers are formatted as in Python. Why: the API answers must be the same as the Python answers.
#[test]
fn python_formatting() {
    assert_eq!(py_float_repr(0.0), "0.0");
    assert_eq!(py_float_repr(-0.0), "-0.0");
    assert_eq!(py_float_repr(10.0), "10.0");
    assert_eq!(py_float_repr(1e-5), "1e-05");
    assert_eq!(py_float_repr(0.0001), "0.0001");
    assert_eq!(py_float_repr(1e16), "1e+16");
    assert_eq!(py_float_repr(1795398043.5198543), "1795398043.5198543");
    assert_eq!(py_float_repr(-0.10902614146471024), "-0.10902614146471024");
    assert_eq!(py_round(0.125, 2), 0.12);
    assert_eq!(py_round(-0.00001, 4).to_bits(), (-0.0f64).to_bits());
    assert_eq!(py_round(2.6453333, 4), 2.6453);
    let v = json!({"a": [1, 2.5, "x\u{b7}"], "b": {}, "c": []});
    assert_eq!(py_json_dumps(&v, None), "{\"a\": [1, 2.5, \"x\\u00b7\"], \"b\": {}, \"c\": []}");
    assert_eq!(py_json_dumps(&json!({"k": [1]}), Some(2)), "{\n  \"k\": [\n    1\n  ]\n}");
}

/// Checks the ring writes, the reads at the ring end, the slices, the bins and the meters of a flow. Why: all readers use them.
#[test]
fn flow_ring_bins_and_slices() {
    let base = scratch("flow");
    let f = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 4800, 256, "program");
    assert_eq!(fs::metadata(format!("{}/dom/fl/ring.data", base)).unwrap().len(), 38400);
    assert_eq!(fs::read(format!("{}/dom/fl/ring.header", base)).unwrap().len(), 64);
    let def: Value = serde_json::from_str(&fs::read_to_string(format!("{}/dom/fl/flow_def.json", base)).unwrap()).unwrap();
    assert_eq!(def["grain_duration_ns"], 5333333);
    let keys: Vec<_> = def.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys[0], "domain_id");
    assert_eq!(keys[11], "created_at_tai_ns");

    let ch0: Vec<f64> = (0..4000).map(|i| (i as f64) / 8000.0).collect();
    let ch1: Vec<f64> = ch0.iter().map(|v| -v).collect();
    f.write_frames(&ch0, &ch1);
    f.write_frames(&ch0[..1000], &ch1[..1000]); // It wraps: head 4000 -> 200.
    assert_eq!(f.write_head(), 200);
    assert_eq!(f.write_seq(), 2);
    let h = f.header();
    assert_eq!((h.write_head, h.write_seq), (200, 2));

    // A planar read at the ring end: frames 4790..4810 -> ch0[790..800] of the 2nd write, then ch0[800..810].
    let p = f.read_planar(4790, 20);
    assert_eq!(p.len(), 2);
    assert_eq!(p[0][0], (790.0f64 / 8000.0) as f32);
    assert_eq!(p[0][10], (800.0f64 / 8000.0) as f32);
    assert_eq!(p[1][10], (-800.0f64 / 8000.0) as f32);

    let s = f.get_samples(4790, 20);
    assert_eq!(s["is_wrapped"], true);
    assert_eq!(s["slice1"], json!({"start": 4790, "length": 10}));
    assert_eq!(s["slice2"], json!({"start": 0, "length": 10}));
    assert_eq!(s["lead_frames"], 210);
    let s = f.get_samples(-10, 5);
    assert_eq!(s["tail_index"], 4790);
    assert_eq!(s["slice2"], Value::Null);

    // The waveform bins: frames_per_bin = 6.666… The wrap write refreshed bin 0 last.
    let wf = f.get_waveform_bins();
    assert_eq!(wf["bins"], 720);
    assert_eq!(wf["duration_sec"].as_f64(), Some(0.1));
    let max0 = wf["ch0_max"].as_array().unwrap();
    assert_eq!(max0[0].as_f64(), Some(py_round(806.0 / 8000.0, 5)));
    assert_eq!(wf["ch1_max"][0].as_f64(), Some(0.0));

    // The meter reader integrates the newest window.
    f.meter_read(4800);
    let (pk, _) = f.meter_levels();
    assert!(pk[0] > 0.12 && pk[0] < 0.126);
    let rs = f.ring_snapshot(60);
    assert_eq!(rs["channels"][0]["min"].as_array().unwrap().len(), 60);
    assert_eq!(rs["meter_head"], 200);

    f.clear();
    assert!(f.read_planar(0, 4800)[0].iter().all(|&v| v == 0.0));
    let _ = fs::remove_dir_all(&base);
}

/// Checks the Test Signals publish, the home domains and the PCM cursors of the engine. Why: the listen stream depends on them.
#[test]
fn engine_publish_and_pcm_cursor() {
    let base = scratch("engine");
    fs::create_dir_all(format!("{}/domain_1", base)).unwrap();
    fs::write(format!("{}/domain_1/domain_def.json", base), "{\"id\":\"x-id\",\"label\":\"exercise-4\"}").unwrap();
    let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let dom = format!("{}/{}", base, WBS_TEST_SIGNALS_DOMAIN_DIR);
    assert_eq!(fs::read_to_string(format!("{}/options.json", dom)).unwrap(),
               "{\n  \"urn:x-mxl:option:history_duration/v1.0\": 405333333\n}");
    let uuid1 = &test_signals_catalog()[0].uuid;
    for d in [dom.clone(), format!("{}/domain_1", base), format!("{}/domain_1/{}", base, WBS_TEST_SIGNALS_DOMAIN_DIR)] {
        let fd = format!("{}/{}.mxl-flow", d, uuid1);
        assert_eq!(fs::metadata(format!("{}/data", fd)).unwrap().len(), 2064);
        assert_eq!(fs::metadata(format!("{}/channels", fd)).unwrap().len(), 155_648);
    }
    let cbc: Value = serde_json::from_str(&fs::read_to_string(format!("{}/domain_1/{}.mxl-flow/flow_def.json", base, uuid1)).unwrap()).unwrap();
    assert_eq!(cbc["domain_id"], "x-id");

    // A CBC container (MXL root = domain_1) that writes into the nested test-signals domain.
    let clip = format!("{}/domain_1/{}/d72362ef-aec9-5b0f-a18d-91210871703d.mxl-flow", base, WBS_TEST_SIGNALS_DOMAIN_DIR);
    fs::create_dir_all(&clip).unwrap();
    fs::write(format!("{}/flow_def.json", clip),
              "{\"id\":\"d72362ef-aec9-5b0f-a18d-91210871703d\",\"label\":\"clip-player-audio\",\"format\":\"urn:x-nmos:format:audio\",\"channel_count\":1}").unwrap();

    let doms = e.scan_all_domains();
    assert!(doms.get("Ward-Beck Test Signals").is_some());
    let tsf = doms["Ward-Beck Test Signals"]["flows"].as_array().unwrap();
    assert!(tsf.iter().any(|f| f["flow_id"] == "d72362ef-aec9-5b0f-a18d-91210871703d" && same_path(&f["path"], &clip)));
    assert_eq!(tsf.iter().filter(|f| f["flow_id"] == uuid1.as_str()).count(), 1);
    assert!(doms.get("exercise-4").is_some());
    // The Test Signals in two domains: the home is the Test Signals domain, and the domain_1 copy points there.
    let home = tsf.iter().find(|f| f["flow_id"] == uuid1.as_str()).unwrap();
    assert_eq!(home["home"], true);
    assert_eq!(home["also_in"], json!(["exercise-4"]));
    assert!(home.get("_depth").is_none() && home.get("_def_domain_id").is_none());
    let ex = doms["exercise-4"]["flows"].as_array().unwrap();
    let away = ex.iter().find(|f| f["flow_id"] == uuid1.as_str()).unwrap();
    assert_eq!((away["home"].clone(), away["home_domain"].clone()), (json!(false), json!("Ward-Beck Test Signals")));
    assert!(ex.iter().all(|f| f["home"] == false));
    assert_eq!(e.find_external(uuid1).unwrap()["domain_label"], "Ward-Beck Test Signals");
    assert_eq!(doms["domain-wbs-dmf-01"]["flows"].as_array().unwrap().len(), e.flow_ids().len());

    // The cursor arithmetic of an engine flow.
    let m = e.master_flow();
    let c = e.get_flow_pcm("wbs-flow-master-stereo", -1, 9600).unwrap();
    assert_eq!((c.cursor, c.frames, c.payload.len()), (0, 0, 0));
    let ch: Vec<f64> = (0..1000).map(|i| i as f64 / 1000.0).collect();
    m.write_frames(&ch, &ch);
    let c = e.get_flow_pcm("wbs-flow-master-stereo", 0, 9600).unwrap();
    assert_eq!((c.cursor, c.frames, c.channels, c.payload.len()), (1000, 1000, 6, 24000), "X67-1 is 5.1");
    assert_eq!(&c.payload[4..8], &(0.001f64 as f32).to_le_bytes());
    let c = e.get_flow_pcm("wbs-flow-master-stereo", 1000, 9600).unwrap();
    assert_eq!(c.frames, 0);
    let c = e.get_flow_pcm("wbs-flow-master-stereo", 0, 10).unwrap(); // The maximum is at least 256.
    assert_eq!(c.frames, 256);
    assert_eq!(&c.payload[0..4], &(0.744f64 as f32).to_le_bytes());

    // Test Signals: a wall-clock cursor in absolute frames.
    let id = test_signals_catalog()[1].uuid.clone();
    let c = e.get_flow_pcm(&id, -1, 9600).unwrap();
    assert_eq!(c.frames, 0);
    assert!(c.cursor > 0);
    let c2 = e.get_flow_pcm(&id, c.cursor - 480, 9600).unwrap();
    assert!(c2.frames >= 480 && c2.frames < 9600);
    assert_eq!(c2.payload.len(), c2.frames * 2 * 4);
    let c3 = e.get_flow_pcm(&id, c.cursor - 1_000_000, 9600).unwrap();
    assert_eq!(c3.frames, 9600);
    let c4 = e.get_flow_pcm(&id, c.cursor + 100_000, 9600).unwrap();
    assert_eq!(c4.frames, 0);
    assert!(e.get_flow_pcm("nope", 0, 9600).is_none());

    let lv = e.get_flow_levels(&id);
    assert_eq!(lv["label"], "POD-33-1kHz-Reference");
    assert_eq!(lv["channel_count"], 2);
    let wf = e.get_external_flow_waveform(&id);
    assert_eq!(wf["buffer_length"], 19456);
    assert_eq!(wf["duration_sec"].as_f64(), Some(0.405));
    assert_eq!(e.get_flow_levels("nope")["error"], "flow not found");

    let t = e.get_telemetry();
    let keys: Vec<_> = t.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["domain_id", "shm_base_dir", "active_source", "flows", "domains", "tai_epoch_ns", "ntp_sec", "second_of_10", "buffer_duration_sec"]);
    let r = e.get_rings(60);
    assert_eq!(r["flows"].as_array().unwrap().len(), e.flow_ids().len());
    assert_eq!(e.stop_generators()[..2], ["wbs-flow-ref-tone", "wbs-flow-bit-spitter"]);
    e.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Runs the real engine for 2 s (without parec when it is not available), to compare the files by hand.
/// Run it by hand: WBS_SHM_BASE=<dir> cargo test --lib mxl::tests::live_engine -- --ignored
/// Why: a check by hand against the Python engine's files.
#[test]
#[ignore]
fn live_engine() {
    let e = engine();
    e.start("wbs_meter_tap.monitor");
    std::thread::sleep(Duration::from_secs(2));
    println!("{}", py_json_dumps(&e.get_rings(4), None));
    println!("{}", py_json_dumps(&e.get_flow_levels("wbs-flow-ref-tone"), None));
    e.stop();
    std::thread::sleep(Duration::from_millis(700));
}

/// Checks each rule of `mark_home_domains`. Why: each flow must show one time, in its home domain.
#[test]
fn a_flow_in_several_domains_has_one_home() {
    let fl = |id: &str, def: &str, gh: &str, depth: u64| {
        json!({"flow_id": id, "_def_domain_id": def, "grouphint": gh, "_depth": depth})
    };
    let mut d = Map::new();
    d.insert("exercise-4".into(), json!({"id": "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "label": "exercise-4", "flows": [
        fl("25030044-0440-4415-8000-000000000002", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
        fl("aaaaaaaa-0000-0000-0000-000000000001", "61ef9b5c-98c1-4f98-9def-1d61ee9a4fdb", "", 0),
        fl("named", "", "Studio B", 0),
        fl("only-here", "", "", 0),
    ]}));
    d.insert("Studio B".into(), json!({"id": "b", "label": "Studio B", "flows": [
        fl("aaaaaaaa-0000-0000-0000-000000000001", "b", "", 1),
        fl("named", "", "Studio B", 0),
    ]}));
    d.insert("Ward-Beck Test Signals".into(), json!({"id": "25030044-0440-4415-8000-000000000000", "label": "Ward-Beck Test Signals", "flows": [
        fl("25030044-0440-4415-8000-000000000002", "25030044-0440-4415-8000-000000000000", "", 0),
    ]}));
    mark_home_domains(&mut d);
    let get = |dom: &str, id: &str| d[dom]["flows"].as_array().unwrap().iter().find(|f| f["flow_id"] == id).unwrap().clone();
    // Rule 1: the UUID namespace.
    let w = "25030044-0440-4415-8000-000000000002";
    assert_eq!(get("Ward-Beck Test Signals", w)["home"], true);
    assert_eq!(get("Ward-Beck Test Signals", w)["also_in"], json!(["exercise-4"]));
    assert_eq!(get("exercise-4", w)["home_domain"], "Ward-Beck Test Signals");
    // Rule 2: the grouphint names one domain.
    assert_eq!(get("Studio B", "named")["home"], true);
    assert_eq!(get("exercise-4", "named")["home"], false);
    // Rule 3: each copy names its own domain. The copy with the least nesting wins.
    let a = "aaaaaaaa-0000-0000-0000-000000000001";
    assert_eq!(get("exercise-4", a)["home"], true);
    assert_eq!(get("Studio B", a)["home_domain"], "exercise-4");
    // A flow in one domain is home. Nothing else is added.
    let o = get("exercise-4", "only-here");
    assert_eq!(o["home"], true);
    assert!(o.get("also_in").is_none() && o.get("_depth").is_none());
}

/// Checks that a locked write head follows `clock_position`. Why: the eye's spokes must stay on the TAI seconds.
#[test]
fn the_write_head_is_phase_locked_to_tai() {
    // A 10 s ring at 48 kHz: TAI ...0.000 s is position 0, ...3.5 s is 3.5 × 48000.
    assert_eq!(clock_position(1_700_000_000_000_000_000, 48000, 480_000), 0);
    assert_eq!(clock_position(1_700_000_003_500_000_000, 48000, 480_000), 168_000);
    let base = scratch("clock");
    let f = MxlFlow::new(&base, "dom", "fl", "Flow", 48000, 2, 480_000, 256, "program");
    f.set_clock_locked(true);
    let ch = vec![0.0f64; 480];
    f.write_frames(&ch, &ch);
    let now = clock_position(current_tai_ns(), 48000, 480_000);
    let off = (f.write_head() as i64 - now as i64).rem_euclid(480_000);
    assert!(off.min(480_000 - off) < 2400, "head {} vs clock {}", f.write_head(), now);
}

/// Makes a CBC MXL continuous flow that another writer owns: `<dom>/<id>.mxl-flow/{flow_def.json, data, channels}`.
/// `channels` is planar float32: ch × len + i holds ch·10000 + i (exact in f32).
/// The writer's absolute head index (u64 at 0xC8) is set to `head_abs`.
/// Why: the external-flow tests here and in plugin.rs need a flow of another writer.
pub(crate) fn fake_cbc_flow(dom: &Path, id: &str, flow_def: &str, hdr_channels: u32, len: u32, head_abs: u64) -> std::path::PathBuf {
    let fd = dom.join(format!("{}.mxl-flow", id));
    fs::create_dir_all(&fd).unwrap();
    fs::write(fd.join("flow_def.json"), flow_def).unwrap();
    let mut data = create_mxl_data_header(id, hdr_channels, 48000, 480, len);
    assert_eq!(data.len(), 2064);
    data[0xC8..0xD0].copy_from_slice(&head_abs.to_le_bytes());
    fs::write(fd.join("data"), data).unwrap();
    let mut ch = Vec::with_capacity(hdr_channels as usize * len as usize * 4);
    for c in 0..hdr_channels {
        for i in 0..len {
            ch.extend_from_slice(&((c * 10000 + i) as f32).to_le_bytes());
        }
    }
    fs::write(fd.join("channels"), ch).unwrap();
    fd
}

const CBC_ID: &str = "d72362ef-aec9-5b0f-a18d-91210871703d";

/// Checks the head and the reads of an external flow, and its cache. Why: the receivers read other writers' flows.
#[test]
fn ext_flow_head_and_wrapping_planar_reads() {
    let base = scratch("extflow");
    let dom = Path::new(&base).join("cbc-dom");
    fs::create_dir_all(&dom).unwrap();
    fs::write(dom.join("domain_def.json"), "{\"id\":\"cbc-id\",\"label\":\"CBC\"}").unwrap();
    let def = format!("{{\"id\":\"{}\",\"label\":\"clip-player-audio\",\"channel_count\":2,\"sample_rate\":{{\"numerator\":44100,\"denominator\":1}}}}", CBC_ID);
    let fd = fake_cbc_flow(&dom, CBC_ID, &def, 2, 1000, 7 * 1000 + 250);
    let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);

    let f = e.external_flow(CBC_ID).expect("external flow");
    assert_eq!((f.channel_count, f.sample_rate, f.quantum, f.buffer_length), (2, 44100, 480, 1000));
    assert_eq!((f.label.as_str(), f.domain_id.as_str()), ("clip-player-audio", "CBC"));
    assert_eq!(f.dir, fd);
    assert_eq!(f.write_head(), Some(250)); // Absolute 7250 mod 1000.

    // A plain read.
    let p = f.read_planar(10, 5);
    assert_eq!(p, vec![vec![10.0, 11.0, 12.0, 13.0, 14.0], vec![10010.0, 10011.0, 10012.0, 10013.0, 10014.0]]);
    // A read at the ring end: 990..1000, then 0..10.
    let p = f.read_planar(990, 20);
    assert_eq!(p.len(), 2);
    let want0: Vec<f32> = (990..1000).chain(0..10).map(|i| i as f32).collect();
    let want1: Vec<f32> = want0.iter().map(|v| v + 10000.0).collect();
    assert_eq!(p[0], want0);
    assert_eq!(p[1], want1);
    // A start after the ring end wraps too. The count is limited to the ring.
    assert_eq!(f.read_planar(1990, 20)[0], want0);
    let all = f.read_planar(500, 5000);
    assert_eq!(all[0].len(), 1000);
    assert_eq!((all[0][0], all[0][499], all[0][500], all[0][999]), (500.0, 999.0, 0.0, 499.0));

    // The head moves. The next read sees it (the head itself is not in the cache).
    let mut data = fs::read(fd.join("data")).unwrap();
    data[0xC8..0xD0].copy_from_slice(&(8u64 * 1000 + 999).to_le_bytes());
    fs::write(fd.join("data"), &data).unwrap();
    assert_eq!(f.write_head(), Some(999));

    // The descriptor stays in the cache for 5 s. A changed header is not read again while the flow stays.
    let mut data = fs::read(fd.join("data")).unwrap();
    data[0x8C..0x90].copy_from_slice(&500u32.to_le_bytes());
    fs::write(fd.join("data"), &data).unwrap();
    assert_eq!(e.external_flow(CBC_ID).unwrap().buffer_length, 1000);
    // A flow that its writer removed is looked up again (gone), and a held descriptor reads nothing.
    fs::remove_dir_all(&fd).unwrap();
    assert!(e.external_flow(CBC_ID).is_none());
    assert_eq!(f.write_head(), None);
    assert!(f.read_planar(0, 10).is_empty());
    assert!(e.external_flow("no-such-flow").is_none());
    e.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Checks the defaults of an external flow when flow_def.json gives less. Why: CBC flows do not always give all fields.
#[test]
fn ext_flow_header_fallbacks() {
    let base = scratch("extflow-hdr");
    let dom = Path::new(&base).join("cbc-dom");
    fs::create_dir_all(&dom).unwrap();
    // No channel_count / sample_rate in flow_def: the channels come from 0x88, and the rate is 48 kHz.
    fake_cbc_flow(&dom, "flow-a", "{\"id\":\"flow-a\",\"label\":\"A\"}", 3, 64, 64 + 5);
    // buffer_length 0 is not a ring that can be used.
    fake_cbc_flow(&dom, "flow-z", "{\"id\":\"flow-z\"}", 2, 0, 0);
    // A flow folder without a `data` header (our own ring.* layout) is not an external flow.
    let nod = dom.join("flow-n.mxl-flow");
    fs::create_dir_all(&nod).unwrap();
    fs::write(nod.join("flow_def.json"), "{\"id\":\"flow-n\"}").unwrap();
    let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let a = e.external_flow("flow-a").unwrap();
    assert_eq!((a.channel_count, a.sample_rate, a.quantum, a.buffer_length), (3, 48000, 480, 64));
    assert_eq!(a.write_head(), Some(5));
    let p = a.read_planar(62, 4);
    assert_eq!(p, vec![vec![62.0, 63.0, 0.0, 1.0], vec![10062.0, 10063.0, 10000.0, 10001.0], vec![20062.0, 20063.0, 20000.0, 20001.0]]);
    assert_eq!(a.domain_id, "cbc-dom"); // No domain_def.json: the folder name is the label.
    assert!(e.external_flow("flow-z").is_none());
    assert!(e.external_flow("flow-n").is_none());
    // It is found by the folder name too.
    assert!(e.external_flow("flow-a.mxl-flow").is_some());
    e.stop();
    let _ = fs::remove_dir_all(&base);
}

/// Checks the nested walk and the merge of domains with the same label. Why: CBC containers nest domains.
#[test]
fn scan_walks_nested_domains_and_merges_labels() {
    let base = scratch("scan");
    let b = Path::new(&base);
    let def = |id: &str| format!("{{\"id\":\"{}\",\"label\":\"{}\"}}", id, id);
    // Nested 4 levels through plain folders (no domain_def.json, no flows).
    let deep = b.join("p0/p1/p2/p3/deep-dom");
    fake_cbc_flow(&deep, "deep-flow", &def("deep-flow"), 1, 16, 0);
    // One more level is after the end of the walk.
    let too_deep = b.join("q0/q1/q2/q3/q4/too-deep-dom");
    fake_cbc_flow(&too_deep, "too-deep-flow", &def("too-deep-flow"), 1, 16, 0);
    // Two folders with the same domain label: they merge, and the shared flow shows one time.
    for (d, own) in [("cbc-a", "only-a"), ("x/cbc-b", "only-b")] {
        let dp = b.join(d);
        fs::create_dir_all(&dp).unwrap();
        fs::write(dp.join("domain_def.json"), "{\"id\":\"cbc\",\"label\":\"CBC Shared\"}").unwrap();
        fake_cbc_flow(&dp, "shared-flow", &def("shared-flow"), 1, 16, 0);
        fake_cbc_flow(&dp, own, &def(own), 1, 16, 0);
    }
    // An empty domain counts when it has a domain_def.json.
    fs::create_dir_all(b.join("empty-dom")).unwrap();
    fs::write(b.join("empty-dom/domain_def.json"), "{\"label\":\"Empty\"}").unwrap();
    fs::create_dir_all(b.join("just-a-folder/sub")).unwrap();

    let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);
    let doms = e.scan_all_domains();
    let o = doms.as_object().unwrap();
    for plain in ["p0", "p1", "p2", "p3", "q0", "x", "just-a-folder", "sub", "too-deep-dom"] {
        assert!(o.get(plain).is_none(), "{} should be skipped", plain);
    }
    assert!(o.get("Empty").is_some());
    assert_eq!(o["Empty"]["flows"].as_array().unwrap().len(), 0);
    let d = &o["deep-dom"];
    assert!(same_path(&d["path"], &deep.to_string_lossy()), "{} vs {}", d["path"], deep.display());
    let df = &d["flows"][0];
    assert_eq!((df["flow_id"].as_str(), df["folder"].as_str()), (Some("deep-flow"), Some("deep-flow.mxl-flow")));
    assert_eq!(df["active"], false);
    assert!(df["started_at"].as_f64().unwrap() > 1.6e9);
    let age = df["age_sec"].as_f64().unwrap();
    assert!((0.0..60.0).contains(&age), "age {}", age);
    assert!(e.external_flow("deep-flow").is_some());
    assert!(e.external_flow("too-deep-flow").is_none());

    let shared = o["CBC Shared"]["flows"].as_array().unwrap();
    let ids: Vec<&str> = shared.iter().filter_map(|f| f["flow_id"].as_str()).collect();
    assert_eq!(ids.iter().filter(|i| **i == "shared-flow").count(), 1, "{:?}", ids);
    assert!(ids.contains(&"only-a") && ids.contains(&"only-b"), "{:?}", ids);
    assert_eq!(ids.len(), 3);
    assert!(shared.iter().all(|f| f["domain_id"] == "cbc" && f["domain_label"] == "CBC Shared"));
    e.stop();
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
    let (l, r) = fold_51(0.0, 0.0, 0.5, 0.0, 0.5);
    assert!((l - 0.3536).abs() < 1e-3 && (r - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-3);
}

/// A read of the levels of a listed, unborn flow of another process asks its writer for the ring; a born ring asks
/// nothing. Why: in a split Tap the PL400 1 cart played into a flow that stayed unborn: its levels were empty and its
/// AES67 transmitter sent nothing (Self-Test stages 2-6 failed, 2026-12-18).
#[test]
fn levels_of_an_unborn_flow_of_another_process_want_its_ring() {
    static ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    wbs_mxl::provide_remote_birth(|id| ASKED.lock().unwrap().push(id.to_string()));
    let base = scratch("unborn-levels");
    let dom = "domain-wbs-dmf-01";
    // The writer is another process: its flows are not this engine's. A listing (WBS_RINGS_LISTED) has only
    // flow_def.json with "unborn": true.
    let other = wbs_mxl::MxlFlow::new(&base, dom, "wbs-other-unborn", "OTHER", 48000, 2, 4800, 256, "generator");
    let mut def = other.flow_def();
    def["unborn"] = serde_json::Value::Bool(true);
    fs::create_dir_all(other.flow_dir()).unwrap();
    // (A test build may make every ring at once, WBS_RINGS_EAGER / unlocked-clock: take them away again.)
    for f in ["ring.header", "ring.data"] {
        let _ = fs::remove_file(Path::new(&other.flow_dir()).join(f));
    }
    fs::write(Path::new(&other.flow_dir()).join("flow_def.json"), serde_json::to_vec(&def).unwrap()).unwrap();
    // A born ring of another process: read as it is, no ask.
    let born = wbs_mxl::MxlFlow::new(&base, dom, "wbs-other-born", "BORN", 48000, 2, 4800, 256, "generator");
    born.birth();
    let e = MxlEngine::with_base(dom, &base);
    assert!(e.flow("wbs-other-unborn").is_none() && e.flow("wbs-other-born").is_none(), "flows of another process");
    let lv = e.get_flow_levels("wbs-other-unborn");
    assert!(lv["peak_db"].as_array().unwrap().iter().all(|v| v.as_f64() <= Some(-120.0)), "no ring yet: no levels ({lv})");
    e.get_flow_levels("wbs-other-born");
    let t = std::time::Instant::now();
    while !ASKED.lock().unwrap().iter().any(|x| x == "wbs-other-unborn") && t.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    let asked = ASKED.lock().unwrap().clone();
    assert!(asked.iter().any(|x| x == "wbs-other-unborn"), "the levels asked the writer for the ring: {asked:?}");
    assert!(!asked.iter().any(|x| x == "wbs-other-born"), "a born ring is not asked for: {asked:?}");
    e.stop();
    let _ = fs::remove_dir_all(&base);
}

/// A level change in a flow that another process writes shows through the engine within 100 ms: its levels and its
/// PCM read the writer's ring at the live edge (wbs_mxl RingMap). Why: Tap #82: the engine read such a flow from a copy
/// of the whole ring kept up to 5 s, so its meters and its AES67 transmitter could be 5 s late. The writer here is a
/// flow that is not the engine's (as a flow of another process is): the engine reads it by its folder only.
#[test]
fn a_level_change_of_another_process_shows_within_100_ms() {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let base = scratch("live-edge");
    let dom = "domain-wbs-dmf-01";
    let w = Arc::new(wbs_mxl::MxlFlow::new(&base, dom, "wbs-other-live", "OTHER", 48000, 2, 480_000, 256, "generator"));
    w.set_clock_locked(false);
    w.birth();
    let level = Arc::new(AtomicU32::new(0.1f32.to_bits()));
    let stop = Arc::new(AtomicBool::new(false));
    // The writer: 5 ms blocks at their real pace.
    let writer = {
        let (w, level, stop) = (w.clone(), level.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let v = f32::from_bits(level.load(Ordering::Acquire)) as f64;
                wbs_mxl::write_planar(&w, &[vec![v; 240], vec![-v; 240]]);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        })
    };
    let e = MxlEngine::with_base(dom, &base);
    assert!(e.flow("wbs-other-live").is_none(), "a flow of another process");
    let peak = |e: &MxlEngine| e.get_flow_levels("wbs-other-live")["peak_db"][0].as_f64().unwrap_or(-120.0);
    let t = std::time::Instant::now();
    while (peak(&e) - -20.0).abs() > 0.1 && t.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!((peak(&e) - -20.0).abs() <= 0.1, "the first level is read ({})", peak(&e));
    let cursor = e.get_flow_pcm("wbs-other-live", -1, 9600).unwrap().cursor;
    // The change: -20 dBFS → -6.02 dBFS.
    level.store(0.5f32.to_bits(), Ordering::Release);
    let t = std::time::Instant::now();
    let (mut seen_level, mut seen_pcm) = (None, None);
    while (seen_level.is_none() || seen_pcm.is_none()) && t.elapsed().as_millis() < 1000 {
        if seen_level.is_none() && (peak(&e) - -6.02).abs() <= 0.1 {
            seen_level = Some(t.elapsed());
        }
        if seen_pcm.is_none() {
            let c = e.get_flow_pcm("wbs-other-live", cursor, 48000).unwrap();
            let n = c.frames;
            let last = (n > 0).then(|| f32::from_le_bytes(c.payload[(n - 1) * 4..n * 4].try_into().unwrap()));
            if last == Some(0.5) {
                seen_pcm = Some(t.elapsed());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    stop.store(true, Ordering::Release);
    writer.join().unwrap();
    println!("level change seen: levels after {seen_level:?}, PCM after {seen_pcm:?}");
    assert!(seen_level.is_some_and(|d| d.as_millis() < 100), "the levels show the change within 100 ms: {seen_level:?}");
    assert!(seen_pcm.is_some_and(|d| d.as_millis() < 100), "the PCM carries the change within 100 ms: {seen_pcm:?}");
    // A writer that stopped is silent after 1 s, not its last level for ever.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(peak(&e) <= -120.0, "a stopped writer reads silent ({})", peak(&e));
    e.stop();
    let _ = fs::remove_dir_all(&base);
}
