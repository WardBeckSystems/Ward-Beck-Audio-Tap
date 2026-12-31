// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the MXL (Media eXchange Layer) engine to the Tap host: the /api/mxl* routes, the Bit Spitter, arpeggio and
//! low tone routes, and the start.
//!
//! The receivers' rings and audio go out on the same routes (through their service).
//!
//! Why a separate file: the routes are one job. The data plane service is in service.rs, and the graph and the
//! signal path are in graph.rs. lib.rs calls `plug` from its own `plug`, which the host calls.
//!
//! API (Application Programming Interface):
//! - GET /api/mxl: the telemetry (engine flows and all domains); `?fields=flow_id,label,…` keeps only those keys of
//!   each flow, in `flows` and in every domain's `flows` (XTM (Ward-Beck XTM console) #42).
//! - GET /api/mxl/rings?bins=<60…720>&full=<id>,…: the ring state of every flow.
//! - GET /api/graph: the signal map (graph.rs).
//! - GET /api/mxl/waveform, /api/mxl/flow/<id>/waveform | /pcm | /levels | /slice.
//! - GET, POST /api/bitspitters, /api/bitspitter/<n>, /api/arpeggio, /api/shepard.
//! - GET /api/shepard/settings: the Shepard settings alone, which gives no ring (shepard.rs).
//! - GET, POST /api/mxl/low_tone {"hz": 400 | 100} (the frequency in hertz; a POST takes it as text too).
//! - GET and POST /api/mxl/ot157 {"on", "freq", "level_db"}: the M446 OT157 oscillator's flow (ot157.rs).
use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_plugin::reply::{json_error, loads_object, path_segment, query_integer, refused};
use wbs_plugin::services;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

use crate::engine;
use crate::graph::{graph, hop};

/// The plugin and the `services::Mxl` service. Why: the host calls its routes, and the other plugins call its
/// service (service.rs).
pub(crate) struct Mxl;

/// Keeps only the asked keys (`fields=a,b`) of each flow, in `flows` and in every domain's `flows`; the rest of the
/// answer as it is. No `fields`: the whole answer.
///
/// Why: the router's MXL picker reads only the names of the domains' flows, but polled the whole /api/mxl through the
/// page's stream: 228 kilobytes, new on every tick for the write heads (2.27 megabytes each second on 2026-12-18,
/// XTM#42). With the names alone it is about 50 kilobytes and changes only when a flow comes, goes or ages.
fn lean_flows(mut answer: Value, query: &str) -> Value {
    let Some(raw) = query.split('&').find_map(|pair| pair.strip_prefix("fields=")) else {
        return answer;
    };
    let raw = wbs_plugin::reply::unquote_plus(raw);
    let keep: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .collect();
    if keep.is_empty() {
        return answer;
    }
    let trim = |flows: &mut Value| {
        if let Some(flow_list) = flows.as_array_mut() {
            for flow in flow_list.iter_mut() {
                if let Some(object) = flow.as_object_mut() {
                    object.retain(|key, _| keep.contains(&key.as_str()));
                }
            }
        }
    };
    if let Some(flow) = answer.get_mut("flows") {
        trim(flow);
    }
    if let Some(domains) = answer.get_mut("domains").and_then(|domain| domain.as_object_mut()) {
        for domain in domains.values_mut() {
            if let Some(flow) = domain.get_mut("flows") {
                trim(flow);
            }
        }
    }
    answer
}

/// Answers GET /api/mxl/rings. Why: the eye and the bars of the pages draw the rings.
fn rings(query: &str) -> RouteResult {
    rings_value(query).map(|rings_answer| json_reply(&rings_answer))
}

/// Gives the real ring state of every flow: the write head, the meter read head, the minimum / maximum bins and the peak /
/// RMS (root mean square) meters of each channel. The test point comes first, the receivers come after the TAP's own flows.
///
/// Why: GET /api/mxl/rings and GET /api/graph (graph.rs) use it.
pub(crate) fn rings_value(query: &str) -> Result<Value, String> {
    let bins = query_integer(query, "bins", 360)?.clamp(60, 720) as usize;
    birth_named(query);
    let mut reply = engine().get_rings(bins);
    let receivers = services::receivers();
    let (test_point, others) = receivers.rings(bins);
    if let Some(object) = reply.as_object_mut() {
        if let Some(test_point) = test_point.filter(wbs_values::is_switched_on) {
            let flows = object.entry("flows").or_insert_with(|| json!([]));
            match flows.as_array_mut() {
                Some(flow_list) => flow_list.insert(0, test_point),
                None => return Err("'flows' is not a list".into()),
            }
        }
        // The router's network / MoIP receivers come after the TAP's own flows.
        if let Some(flow_list) = object.get_mut("flows").and_then(|flow| flow.as_array_mut()) {
            flow_list.extend(others.into_iter().filter(wbs_values::is_switched_on));
            // A module's own flow (registered: the PL400 and PL800 players …) when a page names it in full=, for
            // its eye (user, 2026-12-17: "these all should have audio eyes"); never all of them, the answer stays small.
            if let Some(full) = query.split('&').find_map(|pair| pair.strip_prefix("full=")) {
                let named = wbs_plugin::reply::unquote_plus(full);
                let registered = wbs_mxl::registered_flows();
                for id in named.split(',').filter(|text| !text.is_empty()) {
                    if flow_list.iter().any(|candidate| candidate["flow_id"].as_str() == Some(id)) {
                        continue;
                    }
                    // in this process, else (a split Tap) its ring in shared memory, written by its own process
                    if let Some(flow) = registered.iter().find(|flow| flow.flow_id == id) {
                        flow_list.push(flow.ring_snapshot(bins));
                    } else if let Some(candidate) = engine()
                        .external_flow(id)
                        .filter(|candidate| candidate.flow_id.starts_with("wbs-"))
                    {
                        if let Some(snapshot) = external_snapshot(&candidate, bins) {
                            flow_list.push(snapshot);
                        }
                    }
                }
            }
        }
        // Lazy flow (user, 2026-12-07: "lazy load... = lazy flow", "the request for the flow has to be made").
        // With full=<id>,<id>…, only the named flows keep their minimum / maximum bins (the rings that an eye draws). All
        // other flows keep only their heads and peak / RMS (what the bars of a transmitter need). Without full=,
        // every flow is whole, as before.
        if let Some(full) = query.split('&').find_map(|pair| pair.strip_prefix("full=")) {
            let want: Vec<String> = wbs_plugin::reply::unquote_plus(full)
                .split(',')
                .filter(|text| !text.is_empty())
                .map(str::to_string)
                .collect();
            if let Some(flow_list) = object.get_mut("flows").and_then(|flow| flow.as_array_mut()) {
                for flow in flow_list.iter_mut() {
                    if want
                        .iter()
                        .any(|wanted| flow["flow_id"].as_str() == Some(wanted.as_str()))
                    {
                        continue;
                    }
                    if let Some(channel_list) = flow.get_mut("channels").and_then(|channel| channel.as_array_mut()) {
                        for channel in channel_list.iter_mut().filter_map(|channel| channel.as_object_mut()) {
                            channel.remove("min");
                            channel.remove("max");
                        }
                    }
                }
            }
        }
        object.insert("test_point".into(), receivers.test_point_status());
        object.insert("receivers".into(), receivers.receivers_status());
    }
    Ok(reply)
}

/// The eye bins of the rings of other processes, kept between polls: the head read last, and the minimum / maximum of each
/// channel in each bin of the ring.
struct ExternalBins {
    head: usize,
    bins: usize,
    minimum: Vec<Vec<f32>>,
    maximum: Vec<Vec<f32>>,
}

/// Gives the ring snapshot (the form of `MxlFlow::ring_snapshot`) of a Ward-Beck flow that another process writes: the
/// bins are kept here and updated with the frames written since the last poll (at most one ring), so that a poll reads
/// a tenth of a second of audio, not the whole ring. None while the ring is not born.
///
/// Why: in a split Tap a module player (PL400, PL800 …) writes its flow in its own process; its audio eye on the page
/// needs the rings of that flow (user, 2026-12-17: "these all should have audio eyes").
fn external_snapshot(external: &wbs_mxl::ExternalFlow, bins: usize) -> Option<Value> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static KEPT: Mutex<Option<HashMap<String, ExternalBins>>> = Mutex::new(None);
    if !external.exists() {
        return None;
    }
    let (ring_length, channel_count) = (external.buffer_length.max(1), external.channel_count);
    let head = external.write_head()?;
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = kept.get_or_insert_with(HashMap::new);
    let entry = kept.entry(external.flow_id.clone()).or_insert_with(|| ExternalBins {
        head,
        bins: 0,
        minimum: Vec::new(),
        maximum: Vec::new(),
    });
    let fresh = entry.bins != bins || entry.minimum.len() != channel_count;
    if fresh {
        *entry = ExternalBins {
            head: (head + 1) % ring_length,
            bins,
            minimum: vec![vec![0.0; bins]; channel_count],
            maximum: vec![vec![0.0; bins]; channel_count],
        };
    }
    let frame_count = (head + ring_length - entry.head) % ring_length; // the frames written since the last poll (a whole ring the first time)
    let frame_count = if fresh { ring_length } else { frame_count };
    let start = if fresh { (head + 1) % ring_length } else { entry.head };
    let audio = external.read_planar(start, frame_count);
    let (mut peak, mut sum_of_squares) = (vec![0f64; channel_count], vec![0f64; channel_count]);
    // the bins that these frames reach start again, then take each frame
    for frame_index in 0..frame_count {
        let bin = (start + frame_index) % ring_length * bins / ring_length;
        let first_in_bin = frame_index == 0 || (start + frame_index - 1) % ring_length * bins / ring_length != bin;
        for (channel_index, channel) in audio.iter().enumerate().take(channel_count) {
            let sample = channel.get(frame_index).copied().unwrap_or(0.0);
            if first_in_bin {
                entry.minimum[channel_index][bin] = sample;
                entry.maximum[channel_index][bin] = sample;
            } else {
                entry.minimum[channel_index][bin] = entry.minimum[channel_index][bin].min(sample);
                entry.maximum[channel_index][bin] = entry.maximum[channel_index][bin].max(sample);
            }
            peak[channel_index] = peak[channel_index].max(sample.abs() as f64);
            sum_of_squares[channel_index] += (sample as f64) * (sample as f64);
        }
    }
    entry.head = head;
    let list = |bin_values: &[f32]| {
        Value::Array(
            bin_values.iter()
                .map(|&value| json!((value as f64 * 1e4).round() / 1e4))
                .collect(),
        )
    };
    let decibels_of = |level: f64| {
        if level > 1e-6 {
            (20.0 * level.log10() * 10.0).round() / 10.0
        } else {
            -120.0
        }
    };
    let channels: Vec<Value> = (0..channel_count)
        .map(|channel_index| json!({"min": list(&entry.minimum[channel_index]), "max": list(&entry.maximum[channel_index]), "peak_db": decibels_of(peak[channel_index]), "rms_db": decibels_of((sum_of_squares[channel_index] / frame_count.max(1) as f64).sqrt())}))
        .collect();
    Some(json!({
        "flow_id": external.flow_id, "label": external.label, "kind": "module", "sample_rate": external.sample_rate, "channel_count": channel_count,
        "buffer_length": ring_length, "write_head": head, "meter_head": head, "born": true, "channels": channels,
    }))
}

/// Gives a ring to each engine flow that `full=<id>,<id>…` names (the rings that an eye draws). The bare list
/// births nothing: its bars are only a look.
///
/// Why: rings on want (XTM.WBSps.ca#62). A flow that a page draws must have audio in its ring.
fn birth_named(query: &str) {
    let Some(full) = query.split('&').find_map(|pair| pair.strip_prefix("full=")) else {
        return;
    };
    for id in wbs_plugin::reply::unquote_plus(full)
        .split(',')
        .filter(|text| !text.is_empty())
    {
        if let Some(flow) = engine().flow(id).or_else(|| {
            wbs_mxl::registered_flows()
                .into_iter()
                .find(|flow| flow.flow_id == id)
        }) {
            flow.birth();
        }
    }
}

/// Makes the reply of /pcm: planar Float32 little-endian with the cursor, channels, rate and frames in headers, or
/// 404. Why: the listen stream reads raw PCM (Pulse-Code Modulation), not JSON (JavaScript Object Notation).
fn pcm_reply(chunk: Option<PcmChunk>) -> Reply {
    match chunk {
        None => Reply::Empty(404),
        Some(pcm) => Reply::Raw(
            200,
            vec![
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Cache-Control".into(), "no-store".into()),
                ("X-Cursor".into(), pcm.cursor.to_string()),
                ("X-Channels".into(), pcm.channels.to_string()),
                ("X-Sample-Rate".into(), pcm.sample_rate.to_string()),
                ("X-Frames".into(), pcm.frames.to_string()),
                (
                    "Access-Control-Expose-Headers".into(),
                    "X-Cursor, X-Channels, X-Sample-Rate, X-Frames".into(),
                ),
            ],
            pcm.payload,
        ),
    }
}

/// Answers GET /api/mxl/flow/<flow_id>/slice?tail=479900&count=256: an MXL reader's slices, with a preview.
/// Why: the MXL page shows how a reader sees the ring end.
fn slice(path: &str, query: &str) -> RouteResult {
    let flow_id = path_segment(path, 4).unwrap_or("wbs-flow-master-stereo");
    let tail = query_integer(query, "tail", 479900)?;
    let count = query_integer(query, "count", 256)?.max(0) as usize;
    let media_engine = engine();
    let flow = media_engine.flow(flow_id).unwrap_or_else(|| media_engine.master_flow());
    // A reader's slice is a want: the flow gets its ring now (rings on want).
    flow.birth();
    let slice = flow.get_samples(tail, count);
    let Some(object) = slice.as_object() else {
        return Err("slice is not a dict".into());
    };
    let preview = |key: &str| -> Result<Value, String> {
        match object.get(key) {
            Some(Value::Array(samples)) => Ok(Value::Array(samples.iter().take(8).cloned().collect())),
            _ => Err(format!("KeyError: '{key}'")),
        }
    };
    // Keep only the first 8 samples in the JSON preview, so that it is easy to read.
    let first_preview = preview("samples_ch0")?;
    let second_preview = preview("samples_ch1")?;
    let mut output = Map::new();
    for (key, value) in object {
        if key != "samples_ch0"
            && key != "samples_ch1"
            && key != "samples_ch0_preview"
            && key != "samples_ch1_preview"
        {
            output.insert(key.clone(), value.clone());
        }
    }
    output.insert("samples_ch0_preview".into(), first_preview);
    output.insert("samples_ch1_preview".into(), second_preview);
    Ok(json_reply(&Value::Object(output)))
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

    /// Follows the transmit switch of the install profile and TEST MODE. Why: the synthesizers must stop when either goes
    /// off.
    fn start(&self) {
        // The sweep of idle flows (Tap #79): at start and each hour, the rings that no writer touched for a day and
        // that no process holds leave /dev/shm. Only the engine process has this plugin, so one sweep per Tap.
        if let Some(idle) = wbs_mxl::sweep_idle_from_environment() {
            let every = wbs_mxl::sweep_every_from_environment();
            let _ = std::thread::Builder::new()
                .name("mxl-sweep".into())
                .spawn(move || {
                    let stop = wbs_common::shutdown_flag();
                    loop {
                        let base = engine().shared_memory_base_directory();
                        let sweep_result = wbs_mxl::sweep_idle_flows(std::path::Path::new(&base), idle);
                        wbs_log::information("mxl", &wbs_mxl::sweep_line(&sweep_result, idle));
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
        let route = path;
        Some(match route {
            "/api/mxl" => Ok(json_reply(&lean_flows(engine().get_telemetry(), query))),
            "/api/mxl/rings" => rings(query),
            "/api/mxl/ot157" => Ok(json_reply(&crate::ot157::state())),
            "/api/mxl/low_tone" => Ok(json_reply(&json!({"hz": crate::low_tone_hertz()}))),
            "/api/graph" => graph(query),
            "/api/bitspitters" => Ok(json_reply(&crate::spitters::status_all())),
            "/api/arpeggio" => Ok(json_reply(&crate::arpeggio::status())),
            "/api/shepard" => Ok(json_reply(&crate::shepard::status())),
            "/api/shepard/settings" => Ok(json_reply(&crate::shepard::settings())),
            route if spitter_size(route).is_some() => {
                match crate::spitters::status(&spitter_size(route).unwrap()) {
                    Ok(answer) => Ok(json_reply(&answer)),
                    Err(error) => Ok(json_error(404, &error)),
                }
            }
            route if route == "/api/mxl/waveform"
                || (route.starts_with("/api/mxl/flow/") && route.contains("/waveform")) =>
            {
                let flow_id = match path_segment(route, 4) {
                    Some(segment) if segment != "waveform" => segment.to_string(),
                    _ => "wbs-flow-master-stereo".to_string(),
                };
                let media_engine = engine();
                Ok(json_reply(&match media_engine.flow(&flow_id) {
                    Some(flow) => {
                        // The eye wants the flow: it gets its ring now (rings on want).
                        flow.birth();
                        flow.get_waveform_bins()
                    }
                    None => media_engine.get_external_flow_waveform(&flow_id),
                }))
            }
            route if route.starts_with("/api/mxl/flow/") && route.ends_with("/pcm") => (|| {
                // /api/mxl/flow/<flow_id>/pcm?since=<cursor>&max=<frames> -> planar Float32 little-endian.
                let flow_id = path_segment(route, 4).unwrap_or("");
                let since = query_integer(query, "since", -1)?;
                let maximum_frames = query_integer(query, "max", 9600)?.max(0) as usize;
                let chunk = services::receivers()
                    .pcm(flow_id, since, maximum_frames)
                    .unwrap_or_else(|| engine().get_flow_pcm(flow_id, since, maximum_frames));
                Ok(pcm_reply(chunk))
            })(),
            route if route.starts_with("/api/mxl/flow/") && route.ends_with("/levels") => Ok(json_reply(
                &engine().get_flow_levels(path_segment(route, 4).unwrap_or("")),
            )),
            route if route.starts_with("/api/mxl/flow/") && route.contains("/slice") => slice(route, query),
            _ => return None,
        })
    }

    /// Answers the POST routes: the arpeggio, the Bit Spitters and the low tone. Why: the faces set them.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            // The Bit Spitter flows (1 / 2 / 4 / 8 / 16 channels) and the arpeggio:
            // {active, pairs: [{pattern, level_db, tone_hz, ch_b, fault} × pairs]}.
            "/api/arpeggio" => Some(loads_object(body).map(|fields| match refuse(&fields) {
                Some(refusal) => refusal,
                None => match crate::arpeggio::post(&fields) {
                    Ok(answer) => json_reply(&answer),
                    Err(error) => json_error(400, &error),
                },
            })),
            // The two Shepard diagonals: {"dir": "up" | "down", "active"?, "level_db"?, "octave_s"?}.
            "/api/shepard" => Some(loads_object(body).map(|fields| match refuse(&fields) {
                Some(refusal) => refusal,
                None => match crate::shepard::post(&fields) {
                    Ok(answer) => json_reply(&answer),
                    Err(error) => json_error(400, &error),
                },
            })),
            route if spitter_size(route).is_some() => Some(loads_object(body).map(|fields| match refuse(&fields) {
                Some(refusal) => refusal,
                None => match crate::spitters::post(&spitter_size(route).unwrap(), &fields) {
                    Ok(answer) => json_reply(&answer),
                    Err(error) => json_error(400, &error),
                },
            })),
            // The M446 OT157 oscillator: {"on"?: true or false, "freq"?: hertz, "level_db"?: dBFS}. Switching it on is a test
            // signal, so the install profile and TEST MODE can refuse it; off and the knobs always pass.
            "/api/mxl/ot157" => Some(loads_object(body).map(|fields| {
                let on = fields.get("on").and_then(Value::as_bool);
                match wbs_common::profile::refuse_test_signal().filter(|_| on == Some(true)) {
                    Some(why) => refused(&why),
                    None => {
                        crate::ot157::set(on, fields.get("freq").and_then(Value::as_f64), fields.get("level_db").and_then(Value::as_f64));
                        json_reply(&crate::ot157::state())
                    }
                }
            })),
            // The POD-33 low tone flow (X67-3): {"hz": 400 | 100}.
            "/api/mxl/low_tone" => Some(loads_object(body).map(|fields| {
                // As text too: a pick from a list, as the parameter of the registry sends it.
                let hertz = fields.get("hz").and_then(|given| given.as_u64().or_else(|| given.as_str()?.parse().ok())).and_then(|given| u32::try_from(given).ok()).unwrap_or(0);
                match crate::set_low_tone_hertz(hertz) {
                    Ok(accepted) => json_reply(&serde_json::json!({"hz": accepted})),
                    Err(error) => json_error(400, &error),
                }
            })),
            _ => None,
        }
    }
}

/// Gives 409 when this body starts a synthesizer and the install profile allows no transmitters, or TEST MODE is off. A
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
    let key = path.strip_prefix("/api/bitspitter/")?.trim_end_matches('/');
    (!key.is_empty() && key.chars().all(|character| character.is_ascii_alphanumeric() || character == '-'))
        .then(|| key.to_string())
}

/// The finder of the home domain for the ring library (wbs_mxl::engine()). The engine answers.
/// Why: the plugins find flows through wbs-mxl, without a dependency on this application.
struct Home;
impl wbs_mxl::Locate for Home {
    /// The engine answers. Why: see `Locate`.
    fn shared_memory_base_folder(&self) -> String {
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
    fn external_flow(&self, id: &str) -> Option<wbs_mxl::ExternalFlow> {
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
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP (Session Description Protocol)
/// contract).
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
    for application in [&APP, &BIT_SPITTER, &ARPEGGIO, &BATCH, &SHEPARD_UP, &SHEPARD_DOWN] {
        wbs_plugin::shape::declare(application);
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
        let of = |flow_id: &str| app_of(flow_id).map(|application| (application.name, application.model, application.domain));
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
        let answer = json!({"domain_id": "d", "flows": [{"flow_id": "a", "write_head": 9, "label": "A"}],
            "domains": {"d": {"label": "D", "flows": [{"flow_id": "b", "write_head": 7, "active": true}]}}});
        let lean = lean_flows(answer.clone(), "fields=flow_id,label,active");
        assert_eq!(lean["flows"][0], json!({"flow_id": "a", "label": "A"}));
        assert_eq!(
            lean["domains"]["d"]["flows"][0],
            json!({"flow_id": "b", "active": true})
        );
        assert_eq!(lean["domains"]["d"]["label"], "D");
        assert_eq!(lean["domain_id"], "d");
        assert_eq!(lean_flows(answer.clone(), ""), answer);
        assert_eq!(lean_flows(answer.clone(), "fields="), answer);
        assert_eq!(
            lean_flows(answer.clone(), "bins=1&fields=flow_id%2Clabel")["flows"][0],
            json!({"flow_id": "a", "label": "A"})
        );
    }
}
