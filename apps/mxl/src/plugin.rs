// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the MXL engine to the Tap host: the /api/mxl* routes, the Bit Spitter, arpeggio and
//! low tone routes, and the start.
//!
//! The receivers' rings and audio go out on the same routes (through their service).
//!
//! Why a separate file: the routes are one job. The data plane service is in service.rs, and the graph and the
//! signal path are in graph.rs. lib.rs re-exports `plug`; the host calls it.
//!
//! API:
//! - GET /api/mxl: the telemetry (engine flows and all domains); `?fields=flow_id,label,…` keeps only those keys of
//!   each flow, in `flows` and in every domain's `flows` (XTM#42).
//! - GET /api/mxl/rings?bins=<60…720>&full=<id>,…: the ring state of every flow.
//! - GET /api/graph: the signal map (graph.rs).
//! - GET /api/mxl/waveform, /api/mxl/flow/<id>/waveform | /pcm | /levels | /slice.
//! - GET, POST /api/bitspitters, /api/bitspitter/<n>, /api/arpeggio, /api/shepard.
//! - POST /api/mxl/low_tone {hz: 400 | 100}.
use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_plugin::reply::{json_error, loads_obj, qs_int, refused, seg};
use wbs_plugin::services;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

use crate::engine;
use crate::graph::{graph, hop};

/// The plugin and the `services::Mxl` service. Why: the host calls its routes, and the other plugins call its
/// service (service.rs).
pub(crate) struct Mxl;

/// Keeps only the asked keys (`fields=a,b`) of each flow, in `flows` and in every domain's `flows`; the rest of the
/// answer as it is. No `fields`: the whole answer.
///
/// Why: the router's MXL picker reads only the names of the domains' flows, but polled the whole /api/mxl through the
/// page's stream: 228 kB, new on every tick for the write heads (2.27 MB/s on 2026-12-18, XTM#42). With the names
/// alone it is about 50 kB and changes only when a flow comes, goes or ages.
fn lean_flows(mut v: Value, query: &str) -> Value {
    let Some(raw) = query.split('&').find_map(|kv| kv.strip_prefix("fields=")) else {
        return v;
    };
    let raw = wbs_plugin::reply::unquote_plus(raw);
    let keep: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .collect();
    if keep.is_empty() {
        return v;
    }
    let trim = |flows: &mut Value| {
        if let Some(a) = flows.as_array_mut() {
            for f in a.iter_mut() {
                if let Some(o) = f.as_object_mut() {
                    o.retain(|k, _| keep.contains(&k.as_str()));
                }
            }
        }
    };
    if let Some(f) = v.get_mut("flows") {
        trim(f);
    }
    if let Some(doms) = v.get_mut("domains").and_then(|d| d.as_object_mut()) {
        for d in doms.values_mut() {
            if let Some(f) = d.get_mut("flows") {
                trim(f);
            }
        }
    }
    v
}

/// Answers GET /api/mxl/rings. Why: the eye and the bars of the pages draw the rings.
fn rings(query: &str) -> RouteResult {
    rings_value(query).map(|v| json_reply(&v))
}

/// Gives the real ring state of every flow: the write head, the meter read head, the min/max bins and the peak/RMS
/// meters of each channel. The test point comes first, the receivers come after the TAP's own flows.
///
/// Why: GET /api/mxl/rings and GET /api/graph (graph.rs) use it.
pub(crate) fn rings_value(query: &str) -> Result<Value, String> {
    let bins = qs_int(query, "bins", 360)?.clamp(60, 720) as usize;
    birth_named(query);
    let mut rep = engine().get_rings(bins);
    let rx = services::receivers();
    let (tp, others) = rx.rings(bins);
    if let Some(o) = rep.as_object_mut() {
        if let Some(tp) = tp.filter(py::truthy) {
            let flows = o.entry("flows").or_insert_with(|| json!([]));
            match flows.as_array_mut() {
                Some(a) => a.insert(0, tp),
                None => return Err("'flows' is not a list".into()),
            }
        }
        // The router's network / MoIP receivers come after the TAP's own flows.
        if let Some(a) = o.get_mut("flows").and_then(|f| f.as_array_mut()) {
            a.extend(others.into_iter().filter(py::truthy));
            // A module's own flow (registered: the PL400 and PL800 players …) when a page names it in full=, for
            // its eye (user, 2026-12-17: "these all should have audio eyes"); never all of them, the answer stays small.
            if let Some(full) = query.split('&').find_map(|kv| kv.strip_prefix("full=")) {
                let named = wbs_plugin::reply::unquote_plus(full);
                let reg = wbs_mxl::registered_flows();
                for id in named.split(',').filter(|s| !s.is_empty()) {
                    if a.iter().any(|x| x["flow_id"].as_str() == Some(id)) {
                        continue;
                    }
                    // in this process, else (a split Tap) its ring in shared memory, written by its own process
                    if let Some(f) = reg.iter().find(|f| f.flow_id == id) {
                        a.push(f.ring_snapshot(bins));
                    } else if let Some(x) = engine()
                        .external_flow(id)
                        .filter(|x| x.flow_id.starts_with("wbs-"))
                    {
                        if let Some(v) = ext_snapshot(&x, bins) {
                            a.push(v);
                        }
                    }
                }
            }
        }
        // Lazy flow (user, 2026-12-07: "lazy load... = lazy flow", "the request for the flow has to be made").
        // With full=<id>,<id>…, only the named flows keep their min/max bins (the rings that an eye draws). All
        // other flows keep only their heads and peak / RMS (what the bars of a transmitter need). Without full=,
        // every flow is whole, as before.
        if let Some(full) = query.split('&').find_map(|kv| kv.strip_prefix("full=")) {
            let want: Vec<String> = wbs_plugin::reply::unquote_plus(full)
                .split(',')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if let Some(a) = o.get_mut("flows").and_then(|f| f.as_array_mut()) {
                for f in a.iter_mut() {
                    if want
                        .iter()
                        .any(|w| f["flow_id"].as_str() == Some(w.as_str()))
                    {
                        continue;
                    }
                    if let Some(chs) = f.get_mut("channels").and_then(|c| c.as_array_mut()) {
                        for c in chs.iter_mut().filter_map(|c| c.as_object_mut()) {
                            c.remove("min");
                            c.remove("max");
                        }
                    }
                }
            }
        }
        o.insert("test_point".into(), rx.test_point_status());
        o.insert("receivers".into(), rx.receivers_status());
    }
    Ok(rep)
}

/// The eye bins of the rings of other processes, kept between polls: the head read last, and the min / max of each
/// channel in each bin of the ring.
struct ExtBins {
    head: usize,
    bins: usize,
    min: Vec<Vec<f32>>,
    max: Vec<Vec<f32>>,
}

/// Gives the ring snapshot (the form of `MxlFlow::ring_snapshot`) of a Ward-Beck flow that another process writes: the
/// bins are kept here and updated with the frames written since the last poll (at most one ring), so that a poll reads
/// a tenth of a second of audio, not the whole ring. None while the ring is not born.
///
/// Why: in a split Tap a module player (PL400, PL800 …) writes its flow in its own process; its audio eye on the page
/// needs the rings of that flow (user, 2026-12-17: "these all should have audio eyes").
fn ext_snapshot(x: &wbs_mxl::ExtFlow, bins: usize) -> Option<Value> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static KEPT: Mutex<Option<HashMap<String, ExtBins>>> = Mutex::new(None);
    if !x.exists() {
        return None;
    }
    let (len, chs) = (x.buffer_length.max(1), x.channel_count);
    let head = x.write_head()?;
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = kept.get_or_insert_with(HashMap::new);
    let k = kept.entry(x.flow_id.clone()).or_insert_with(|| ExtBins {
        head,
        bins: 0,
        min: Vec::new(),
        max: Vec::new(),
    });
    let fresh = k.bins != bins || k.min.len() != chs;
    if fresh {
        *k = ExtBins {
            head: (head + 1) % len,
            bins,
            min: vec![vec![0.0; bins]; chs],
            max: vec![vec![0.0; bins]; chs],
        };
    }
    let n = (head + len - k.head) % len; // the frames written since the last poll (a whole ring the first time)
    let n = if fresh { len } else { n };
    let start = if fresh { (head + 1) % len } else { k.head };
    let audio = x.read_planar(start, n);
    let (mut peak, mut sq) = (vec![0f64; chs], vec![0f64; chs]);
    // the bins that these frames reach start again, then take each frame
    for i in 0..n {
        let b = (start + i) % len * bins / len;
        let first = i == 0 || (start + i - 1) % len * bins / len != b;
        for (c, ch) in audio.iter().enumerate().take(chs) {
            let v = ch.get(i).copied().unwrap_or(0.0);
            if first {
                k.min[c][b] = v;
                k.max[c][b] = v;
            } else {
                k.min[c][b] = k.min[c][b].min(v);
                k.max[c][b] = k.max[c][b].max(v);
            }
            peak[c] = peak[c].max(v.abs() as f64);
            sq[c] += (v as f64) * (v as f64);
        }
    }
    k.head = head;
    let list = |v: &[f32]| {
        Value::Array(
            v.iter()
                .map(|&x| json!((x as f64 * 1e4).round() / 1e4))
                .collect(),
        )
    };
    let db = |v: f64| {
        if v > 1e-6 {
            (20.0 * v.log10() * 10.0).round() / 10.0
        } else {
            -120.0
        }
    };
    let channels: Vec<Value> = (0..chs)
        .map(|c| json!({"min": list(&k.min[c]), "max": list(&k.max[c]), "peak_db": db(peak[c]), "rms_db": db((sq[c] / n.max(1) as f64).sqrt())}))
        .collect();
    Some(json!({
        "flow_id": x.flow_id, "label": x.label, "kind": "module", "sample_rate": x.sample_rate, "channel_count": chs,
        "buffer_length": len, "write_head": head, "meter_head": head, "born": true, "channels": channels,
    }))
}

/// Gives a ring to each engine flow that `full=<id>,<id>…` names (the rings that an eye draws). The bare list
/// births nothing: its bars are only a look.
///
/// Why: rings on want (XTM.WBSps.ca#62). A flow that a page draws must have audio in its ring.
fn birth_named(query: &str) {
    let Some(full) = query.split('&').find_map(|kv| kv.strip_prefix("full=")) else {
        return;
    };
    for id in wbs_plugin::reply::unquote_plus(full)
        .split(',')
        .filter(|s| !s.is_empty())
    {
        if let Some(f) = engine().flow(id).or_else(|| {
            wbs_mxl::registered_flows()
                .into_iter()
                .find(|f| f.flow_id == id)
        }) {
            f.birth();
        }
    }
}

/// Makes the reply of /pcm: planar Float32 LE with the cursor, channels, rate and frames in headers, or 404.
/// Why: the listen stream reads raw PCM, not JSON.
fn pcm_reply(res: Option<PcmChunk>) -> Reply {
    match res {
        None => Reply::Empty(404),
        Some(c) => Reply::Raw(
            200,
            vec![
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Cache-Control".into(), "no-store".into()),
                ("X-Cursor".into(), c.cursor.to_string()),
                ("X-Channels".into(), c.channels.to_string()),
                ("X-Sample-Rate".into(), c.sample_rate.to_string()),
                ("X-Frames".into(), c.frames.to_string()),
                (
                    "Access-Control-Expose-Headers".into(),
                    "X-Cursor, X-Channels, X-Sample-Rate, X-Frames".into(),
                ),
            ],
            c.payload,
        ),
    }
}

/// Answers GET /api/mxl/flow/<flow_id>/slice?tail=479900&count=256: an MXL reader's slices, with a preview.
/// Why: the MXL page shows how a reader sees the ring end.
fn slice(p: &str, query: &str) -> RouteResult {
    let flow_id = seg(p, 4).unwrap_or("wbs-flow-master-stereo");
    let tail = qs_int(query, "tail", 479900)?;
    let count = qs_int(query, "count", 256)?.max(0) as usize;
    let eng = engine();
    let flow = eng.flow(flow_id).unwrap_or_else(|| eng.master_flow());
    // A reader's slice is a want: the flow gets its ring now (rings on want).
    flow.birth();
    let slice = flow.get_samples(tail, count);
    let Some(o) = slice.as_object() else {
        return Err("slice is not a dict".into());
    };
    let preview = |k: &str| -> Result<Value, String> {
        match o.get(k) {
            Some(Value::Array(a)) => Ok(Value::Array(a.iter().take(8).cloned().collect())),
            _ => Err(format!("KeyError: '{k}'")),
        }
    };
    // Keep only the first 8 samples in the JSON preview, so that it is easy to read.
    let p0 = preview("samples_ch0")?;
    let p1 = preview("samples_ch1")?;
    let mut out = Map::new();
    for (k, v) in o {
        if k != "samples_ch0"
            && k != "samples_ch1"
            && k != "samples_ch0_preview"
            && k != "samples_ch1_preview"
        {
            out.insert(k.clone(), v.clone());
        }
    }
    out.insert("samples_ch0_preview".into(), p0);
    out.insert("samples_ch1_preview".into(), p1);
    Ok(json_reply(&Value::Object(out)))
}

impl Plugin for Mxl {
    wbs_plugin::endpoints!();
    /// Gives the plugin name, "mxl". Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "mxl"
    }

    /// Gives the engine generators as devices. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        engine().devices()
    }

    /// Follows the transmit switch of the install profile and TEST MODE. Why: the synths must stop when either goes
    /// off.
    fn start(&self) {
        // The sweep of idle flows (Tap #79): at start and each hour, the rings that no writer touched for a day and
        // that no process holds leave /dev/shm. Only the engine process has this plugin, so one sweep per Tap.
        if let Some(idle) = wbs_mxl::sweep_idle_from_env() {
            let every = wbs_mxl::sweep_every_from_env();
            let _ = std::thread::Builder::new()
                .name("mxl-sweep".into())
                .spawn(move || {
                    let stop = wbs_common::shutdown_flag();
                    loop {
                        let base = engine().shared_memory_base_directory();
                        let s = wbs_mxl::sweep_idle_flows(std::path::Path::new(&base), idle);
                        wbs_log::info("mxl", &wbs_mxl::sweep_line(&s, idle));
                        let next = std::time::Instant::now() + every;
                        while std::time::Instant::now() < next {
                            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(every.min(std::time::Duration::from_secs(5)));
                        }
                    }
                });
        }
        // The install profile switches transmit, or the user switches TEST MODE: the arpeggio, the Bit Spitters and
        // the batch stop, or play again as they were.
        wbs_common::profile::on_change(|old, new| {
            if old.test_signal() != new.test_signal() {
                crate::spitters::on_transmit(new.test_signal());
            }
        });
    }

    /// Answers the GET routes of the engine (see the file comment). Why: the pages read the flows.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        let p = path;
        Some(match p {
            "/api/mxl" => Ok(json_reply(&lean_flows(engine().get_telemetry(), query))),
            "/api/mxl/rings" => rings(query),
            "/api/graph" => graph(query),
            "/api/bitspitters" => Ok(json_reply(&crate::spitters::status_all())),
            "/api/arpeggio" => Ok(json_reply(&crate::arpeggio::status())),
            "/api/shepard" => Ok(json_reply(&crate::shepard::status())),
            p if spitter_size(p).is_some() => {
                match crate::spitters::status(&spitter_size(p).unwrap()) {
                    Ok(v) => Ok(json_reply(&v)),
                    Err(e) => Ok(json_error(404, &e)),
                }
            }
            p if p == "/api/mxl/waveform"
                || (p.starts_with("/api/mxl/flow/") && p.contains("/waveform")) =>
            {
                let flow_id = match seg(p, 4) {
                    Some(s) if s != "waveform" => s.to_string(),
                    _ => "wbs-flow-master-stereo".to_string(),
                };
                let eng = engine();
                Ok(json_reply(&match eng.flow(&flow_id) {
                    Some(f) => {
                        // The eye wants the flow: it gets its ring now (rings on want).
                        f.birth();
                        f.get_waveform_bins()
                    }
                    None => eng.get_external_flow_waveform(&flow_id),
                }))
            }
            p if p.starts_with("/api/mxl/flow/") && p.ends_with("/pcm") => (|| {
                // /api/mxl/flow/<flow_id>/pcm?since=<cursor>&max=<frames> -> planar Float32 LE.
                let flow_id = seg(p, 4).unwrap_or("");
                let since = qs_int(query, "since", -1)?;
                let max_frames = qs_int(query, "max", 9600)?.max(0) as usize;
                let res = services::receivers()
                    .pcm(flow_id, since, max_frames)
                    .unwrap_or_else(|| engine().get_flow_pcm(flow_id, since, max_frames));
                Ok(pcm_reply(res))
            })(),
            p if p.starts_with("/api/mxl/flow/") && p.ends_with("/levels") => Ok(json_reply(
                &engine().get_flow_levels(seg(p, 4).unwrap_or("")),
            )),
            p if p.starts_with("/api/mxl/flow/") && p.contains("/slice") => slice(p, query),
            _ => return None,
        })
    }

    /// Answers the POST routes: the arpeggio, the Bit Spitters and the low tone. Why: the faces set them.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            // The Bit Spitter flows (1 / 2 / 4 / 8 / 16 ch) and the arpeggio:
            // {active, pairs: [{pattern, level_db, tone_hz, ch_b, fault} × pairs]}.
            "/api/arpeggio" => Some(loads_obj(body).map(|m| match refuse(&m) {
                Some(r) => r,
                None => match crate::arpeggio::post(&m) {
                    Ok(v) => json_reply(&v),
                    Err(e) => json_error(400, &e),
                },
            })),
            // The two Shepard diagonals: {dir: "up" | "down", active?, level_db?, octave_s?}.
            "/api/shepard" => Some(loads_obj(body).map(|m| match refuse(&m) {
                Some(r) => r,
                None => match crate::shepard::post(&m) {
                    Ok(v) => json_reply(&v),
                    Err(e) => json_error(400, &e),
                },
            })),
            p if spitter_size(p).is_some() => Some(loads_obj(body).map(|m| match refuse(&m) {
                Some(r) => r,
                None => match crate::spitters::post(&spitter_size(p).unwrap(), &m) {
                    Ok(v) => json_reply(&v),
                    Err(e) => json_error(400, &e),
                },
            })),
            // The POD-33 low tone flow (X67-3): {hz: 400 | 100}.
            "/api/mxl/low_tone" => Some(loads_obj(body).map(|m| {
                let hz = m.get("hz").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                match crate::set_low_tone_hertz(hz) {
                    Ok(h) => json_reply(&serde_json::json!({"hz": h})),
                    Err(e) => json_error(400, &e),
                }
            })),
            _ => None,
        }
    }
}

/// Gives 409 when this body starts a synth and the install profile allows no transmitters, or TEST MODE is off. A
/// stop always passes.
/// Why: a Tap that must not transmit must not start a generator that the router can send.
fn refuse(body: &Map<String, Value>) -> Option<Reply> {
    wbs_common::profile::refuse_test_signal()
        .filter(|_| crate::spitters::would_start(body))
        .map(|why| refused(&why))
}

/// Gives the key of a Bit Spitter path: /api/bitspitter/<key>, where the key is a size ("8") or a size and an odd
/// rate ("8-44k1"). The old path /api/bitspitter8 gives "8".
/// Why: the GET and POST routes select the spitter with it.
fn spitter_size(path: &str) -> Option<String> {
    if path == "/api/bitspitter8" {
        return Some("8".into());
    }
    let k = path.strip_prefix("/api/bitspitter/")?.trim_end_matches('/');
    (!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| k.to_string())
}

/// The finder of the home domain for the ring library (wbs_mxl::engine()). The engine answers.
/// Why: the plugins find flows through wbs-mxl, without a dependency on this application.
struct Home;
impl wbs_mxl::Locate for Home {
    /// The engine answers. Why: see `Locate`.
    fn shm_base_dir(&self) -> String {
        crate::engine().shared_memory_base_directory()
    }
    /// The engine answers. Why: see `Locate`.
    fn domain_id(&self) -> String {
        crate::engine().domain_id()
    }
    /// The engine answers. Why: see `Locate`.
    fn flow(&self, id: &str) -> Option<std::sync::Arc<wbs_mxl::MxlFlow>> {
        crate::engine().flow(id)
    }
    /// The engine answers. Why: see `Locate`.
    fn external_flow(&self, id: &str) -> Option<wbs_mxl::ExtFlow> {
        crate::engine().external_flow(id)
    }
    /// The engine answers. Why: see `Locate`.
    fn scan_all_domains(&self) -> serde_json::Value {
        crate::engine().scan_all_domains()
    }
    /// The engine answers. Why: see `Locate`.
    fn flow_ids(&self) -> Vec<String> {
        crate::engine().flow_ids()
    }
}

/// The applications of the engine, as they declare themselves (plugin/src/shape.rs): the engine's own flows (the
/// master bus, the POD-33 reference tones, the 8-channel generators, the TAP CARD) and the generators that have
/// their own models.
///
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP contract).
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "MXL",
    model: "POD-33",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &["wbs-flow-master-stereo", "wbs-flow-ref-tone", "wbs-flow-8ch-", crate::tapcard::FLOW_ID],
};
static BIT_SPITTER: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "BIT SPITTER",
    model: "M452S",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &["wbs-flow-bit-spitter"],
};
static ARPEGGIO: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "ARPEGGIO",
    model: "M452M",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &[crate::arpeggio::FLOW_ID],
};
static BATCH: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "BIT FLOODING BATCH",
    model: "M452F",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &["wbs-flow-batch-"],
};
static SHEPARD_UP: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "SHEPARD UP",
    model: "POD-33A",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &["wbs-flow-shepard-up"],
};
static SHEPARD_DOWN: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "SHEPARD DOWN",
    model: "POD-33D",
    domain: wbs_plugin::shape::Domain::Mxl,
    flows: &["wbs-flow-shepard-down"],
};

/// Declares the engine's applications. Why: plug() and the test call it.
fn declare() {
    for a in [&APP, &BIT_SPITTER, &ARPEGGIO, &BATCH, &SHEPARD_UP, &SHEPARD_DOWN] {
        wbs_plugin::shape::declare(a);
    }
}

/// Registers the MXL engine with the host: the home finder, the plugin, the `services::Mxl` service and the signal
/// path.
///
/// Why: the host calls it at start (plug_all, made from host/Cargo.toml).
pub fn plug() {
    wbs_mxl::provide_home(Box::new(Home));
    wbs_plugin::register(&Mxl);
    services::provide_mxl(Box::new(Mxl));
    wbs_plugin::path::provide(hop);
    declare();
}

#[cfg(test)]
mod shape_tests {
    use wbs_plugin::shape::{app_of, Domain};

    /// The engine's flows are known by their applications, the longest prefix first.
    #[test]
    fn the_engine_declares_its_applications() {
        super::declare();
        let of = |f: &str| app_of(f).map(|a| (a.name, a.model, a.domain));
        assert_eq!(of("wbs-flow-master-stereo"), Some(("MXL", "POD-33", Domain::Mxl)));
        assert_eq!(of(&crate::reftones::flow_id(2)), Some(("MXL", "POD-33", Domain::Mxl)));
        assert_eq!(of("wbs-tap-card"), Some(("MXL", "POD-33", Domain::Mxl)));
        assert_eq!(of(&crate::spitters::flow_id(8)), Some(("BIT SPITTER", "M452S", Domain::Mxl)));
        assert_eq!(of(crate::arpeggio::FLOW_ID), Some(("ARPEGGIO", "M452M", Domain::Mxl)));
        assert_eq!(of("wbs-flow-batch-239-255"), Some(("BIT FLOODING BATCH", "M452F", Domain::Mxl)));
        assert_eq!(of("wbs-flow-shepard-down"), Some(("SHEPARD DOWN", "POD-33D", Domain::Mxl)));
    }
}
#[cfg(test)]
mod lean_tests {
    use super::*;

    #[test]
    fn fields_keep_only_those_keys_of_every_flow() {
        let v = json!({"domain_id": "d", "flows": [{"flow_id": "a", "write_head": 9, "label": "A"}],
            "domains": {"d": {"label": "D", "flows": [{"flow_id": "b", "write_head": 7, "active": true}]}}});
        let lean = lean_flows(v.clone(), "fields=flow_id,label,active");
        assert_eq!(lean["flows"][0], json!({"flow_id": "a", "label": "A"}));
        assert_eq!(
            lean["domains"]["d"]["flows"][0],
            json!({"flow_id": "b", "active": true})
        );
        assert_eq!(lean["domains"]["d"]["label"], "D");
        assert_eq!(lean["domain_id"], "d");
        assert_eq!(lean_flows(v.clone(), ""), v);
        assert_eq!(lean_flows(v.clone(), "fields="), v);
        assert_eq!(
            lean_flows(v.clone(), "bins=1&fields=flow_id%2Clabel")["flows"][0],
            json!({"flow_id": "a", "label": "A"})
        );
    }
}
