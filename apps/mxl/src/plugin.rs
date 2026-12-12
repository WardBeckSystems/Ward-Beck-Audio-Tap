// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL engine plugs in /api/mxl* and offers the shared-memory data plane to the others.
//! The receivers' rings and audio ride along on the same routes (through their service).

use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_plugin::reply::{json_error, loads_obj, qs_int, refused, seg};
use wbs_plugin::services::{self, FlowInfo};
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

use crate::{engine, MxlEngine};

struct Mxl;

fn rings(query: &str) -> RouteResult {
    rings_value(query).map(|v| json_reply(&v))
}

fn rings_value(query: &str) -> Result<Value, String> {
    // Real ring-buffer state of every flow: write head, meter read head,
    // per-channel min/max bins and peak/RMS meters
    let bins = qs_int(query, "bins", 360)?.clamp(60, 720) as usize;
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
        // The router's network / MoIP receivers ride after the TAP's own flows.
        if let Some(a) = o.get_mut("flows").and_then(|f| f.as_array_mut()) {
            a.extend(others.into_iter().filter(py::truthy));
        }
        // Lazy flow (user, 2026-12-07: "lazy load... = lazy flow", "the request for the flow has to be made"): with
        // full=<id>,<id>… only the flows named carry their min/max bins (the rings an eye draws); every other flow
        // keeps its heads and peak / RMS only (what a transmitter's bars need). No full=: every flow whole, as before.
        if let Some(full) = query.split('&').find_map(|kv| kv.strip_prefix("full=")) {
            let want: Vec<String> = wbs_plugin::reply::unquote_plus(full).split(',').filter(|s| !s.is_empty()).map(str::to_string).collect();
            if let Some(a) = o.get_mut("flows").and_then(|f| f.as_array_mut()) {
                for f in a.iter_mut() {
                    if want.iter().any(|w| f["flow_id"].as_str() == Some(w.as_str())) {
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
                ("Access-Control-Expose-Headers".into(), "X-Cursor, X-Channels, X-Sample-Rate, X-Frames".into()),
            ],
            c.payload,
        ),
    }
}

fn slice(p: &str, query: &str) -> RouteResult {
    // Query slice: /api/mxl/flow/<flow_id>/slice?tail=479900&count=256
    let flow_id = seg(p, 4).unwrap_or("wbs-flow-master-stereo");
    let tail = qs_int(query, "tail", 479900)?;
    let count = qs_int(query, "count", 256)?.max(0) as usize;
    let eng = engine();
    let flow = eng.flow(flow_id).unwrap_or_else(|| eng.master_flow());
    let slice = flow.get_samples(tail, count);
    let Some(o) = slice.as_object() else { return Err("slice is not a dict".into()) };
    let preview = |k: &str| -> Result<Value, String> {
        match o.get(k) {
            Some(Value::Array(a)) => Ok(Value::Array(a.iter().take(8).cloned().collect())),
            _ => Err(format!("KeyError: '{k}'")),
        }
    };
    // Truncate samples in JSON preview to first 8 for readability
    let p0 = preview("samples_ch0")?;
    let p1 = preview("samples_ch1")?;
    let mut out = Map::new();
    for (k, v) in o {
        if k != "samples_ch0" && k != "samples_ch1" && k != "samples_ch0_preview" && k != "samples_ch1_preview" {
            out.insert(k.clone(), v.clone());
        }
    }
    out.insert("samples_ch0_preview".into(), p0);
    out.insert("samples_ch1_preview".into(), p1);
    Ok(json_reply(&Value::Object(out)))
}

/// GET /api/graph (XTM #25, first step: "just the map, no fault logic yet"): every flow the TAP holds (its own, the
/// test point, the receivers) with its live level and its hop (what feeds it, what it does on the way: the same
/// hops the transmitters print in their SDP), and the edges between them. An input from outside the TAP is a node of
/// its own (`origin:<words>`). No min/max bins: one read of the rings, peak and RMS per channel only.
fn graph() -> RouteResult {
    // full= with no flow named: no min/max bins, heads and meters only
    let rep = rings_value("bins=60&full=")?;
    let flows = rep["flows"].as_array().cloned().unwrap_or_default();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut origins: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for f in &flows {
        let Some(id) = f["flow_id"].as_str() else { continue };
        if ids.iter().any(|x| x == id) {
            continue;
        }
        ids.push(id.to_string());
        let chans = f["channels"].as_array().cloned().unwrap_or_default();
        let peak = chans.iter().filter_map(|c| c["peak_db"].as_f64()).fold(-120.0f64, f64::max);
        let rms = chans.iter().filter_map(|c| c["rms_db"].as_f64()).fold(-120.0f64, f64::max);
        let hop = wbs_plugin::path::hop(id);
        let (inputs, steps) = match &hop {
            Some(h) => (
                h.inputs
                    .iter()
                    .map(|i| match i {
                        wbs_plugin::path::Input::Flow(x) => json!({"flow": x}),
                        wbs_plugin::path::Input::Origin(o) => json!({"origin": o}),
                    })
                    .collect::<Vec<_>>(),
                h.steps
                    .iter()
                    .map(|st| json!({"what": wbs_plugin::path::text_of(st), "control": wbs_plugin::path::control_of(st)}))
                    .collect::<Vec<_>>(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        if let Some(h) = &hop {
            for i in &h.inputs {
                let from = match i {
                    wbs_plugin::path::Input::Flow(x) => x.clone(),
                    wbs_plugin::path::Input::Origin(o) => {
                        if !origins.contains(o) {
                            origins.push(o.clone());
                        }
                        format!("origin:{o}")
                    }
                };
                edges.push(json!({"from": from, "to": id}));
            }
        }
        nodes.push(json!({
            "id": id,
            "label": f["label"],
            "kind": f.get("kind").cloned().unwrap_or(json!("flow")),
            "channel_count": f["channel_count"],
            "peak_db": peak,
            "rms_db": rms,
            "write_seq": f["write_seq"],
            "inputs": inputs,
            "steps": steps,
        }));
    }
    for o in &origins {
        nodes.push(json!({"id": format!("origin:{o}"), "label": o, "kind": "origin"}));
    }
    Ok(json_reply(&json!({"nodes": nodes, "edges": edges, "flows": ids.len(), "origins": origins.len()})))
}

impl Plugin for Mxl {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "mxl"
    }

    fn devices(&self) -> Vec<wbs_plugin::Device> {
        engine().devices()
    }

    fn start(&self) {
        // the install profile switches transmit: the arpeggio and the Bit Spitters stop, or play again as left
        wbs_common::profile::on_change(|old, new| {
            if old.transmit != new.transmit {
                crate::spitters::on_transmit(new.transmit);
            }
        });
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        let p = path;
        Some(match p {
            "/api/mxl" => Ok(json_reply(&engine().get_telemetry())),
            "/api/mxl/rings" => rings(query),
            "/api/graph" => graph(),
            "/api/bitspitters" => Ok(json_reply(&crate::spitters::status_all())),
            "/api/arpeggio" => Ok(json_reply(&crate::arpeggio::status())),
            p if spitter_size(p).is_some() => match crate::spitters::status(&spitter_size(p).unwrap()) {
                Ok(v) => Ok(json_reply(&v)),
                Err(e) => Ok(json_error(404, &e)),
            },
            p if p == "/api/mxl/waveform" || (p.starts_with("/api/mxl/flow/") && p.contains("/waveform")) => {
                let flow_id = match seg(p, 4) {
                    Some(s) if s != "waveform" => s.to_string(),
                    _ => "wbs-flow-master-stereo".to_string(),
                };
                let eng = engine();
                Ok(json_reply(&match eng.flow(&flow_id) {
                    Some(f) => f.get_waveform_bins(),
                    None => eng.get_external_flow_waveform(&flow_id),
                }))
            }
            p if p.starts_with("/api/mxl/flow/") && p.ends_with("/pcm") => (|| {
                // /api/mxl/flow/<flow_id>/pcm?since=<cursor>&max=<frames> -> planar Float32 LE
                let flow_id = seg(p, 4).unwrap_or("");
                let since = qs_int(query, "since", -1)?;
                let max_frames = qs_int(query, "max", 9600)?.max(0) as usize;
                let res = services::receivers()
                    .pcm(flow_id, since, max_frames)
                    .unwrap_or_else(|| engine().get_flow_pcm(flow_id, since, max_frames));
                Ok(pcm_reply(res))
            })(),
            p if p.starts_with("/api/mxl/flow/") && p.ends_with("/levels") => {
                Ok(json_reply(&engine().get_flow_levels(seg(p, 4).unwrap_or(""))))
            }
            p if p.starts_with("/api/mxl/flow/") && p.contains("/slice") => slice(p, query),
            _ => return None,
        })
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            // Bit Spitter flows (1 / 2 / 4 / 8 / 16 ch): {active, pairs: [{pattern, level_db, tone_hz, ch_b, fault} × pairs]}
            "/api/arpeggio" => Some(loads_obj(body).map(|m| match refuse(&m) {
                Some(r) => r,
                None => match crate::arpeggio::post(&m) {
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
            // POD-33 low tone flow (MXL67-3): {hz: 400 | 100}
            "/api/mxl/low_tone" => Some(loads_obj(body).map(|m| {
                let hz = m.get("hz").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                match crate::set_low_tone_hz(hz) {
                    Ok(h) => json_reply(&serde_json::json!({"hz": h})),
                    Err(e) => json_error(400, &e),
                }
            })),
            _ => None,
        }
    }
}

/// 409 when this body would start a synth and the install profile allows no transmitters (stops always pass).
fn refuse(body: &Map<String, Value>) -> Option<Reply> {
    wbs_common::profile::refuse_transmit().filter(|_| crate::spitters::would_start(body)).map(|why| refused(&why))
}

/// /api/bitspitter/<key> -> key: a size ("8") or an odd rate ("8-44k1"); the older
/// /api/bitspitter8 is "8".
fn spitter_size(path: &str) -> Option<String> {
    if path == "/api/bitspitter8" {
        return Some("8".into());
    }
    let k = path.strip_prefix("/api/bitspitter/")?.trim_end_matches('/');
    (!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| k.to_string())
}

/// A flow this engine does not write, read by the MXL reader (the official SDK) when that one is in play.
fn sdk_reads(eng: &MxlEngine, flow_id: &str) -> bool {
    eng.flow(flow_id).is_none() && services::mxl_sdk().reader_in_play()
}

fn flow_info_in(eng: &MxlEngine, flow_id: &str) -> Option<FlowInfo> {
    if sdk_reads(eng, flow_id) {
        if let Some(i) = services::mxl_sdk().flow_info(flow_id) {
            return Some(i);
        }
    }
    if let Some(f) = eng.flow(flow_id) {
        return Some(FlowInfo {
            flow_id: f.flow_id.clone(),
            label: f.label.clone(),
            domain_id: f.domain_id.clone(),
            channel_count: f.channel_count,
            sample_rate: f.sample_rate,
            quantum: f.quantum,
            buffer_length: f.buffer_length,
        });
    }
    eng.external_flow(flow_id).map(|f| FlowInfo {
        flow_id: f.flow_id,
        label: f.label,
        domain_id: f.domain_id,
        channel_count: f.channel_count,
        sample_rate: f.sample_rate,
        quantum: f.quantum,
        buffer_length: f.buffer_length,
    })
}

fn write_head_in(eng: &MxlEngine, flow_id: &str) -> Option<usize> {
    if sdk_reads(eng, flow_id) {
        return services::mxl_sdk().write_head(flow_id);
    }
    match eng.flow(flow_id) {
        Some(f) => Some(f.write_head()),
        None => eng.external_flow(flow_id)?.write_head(),
    }
}

fn read_planar_in(eng: &MxlEngine, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
    if sdk_reads(eng, flow_id) {
        return services::mxl_sdk().read_planar(flow_id, start, count);
    }
    match eng.flow(flow_id) {
        Some(f) => f.read_planar(start, count),
        None => eng.external_flow(flow_id).map(|f| f.read_planar(start, count)).unwrap_or_default(),
    }
}

impl services::Mxl for Mxl {
    fn start(&self, source: &str) {
        engine().start(source)
    }
    fn stop(&self) {
        engine().stop()
    }
    fn set_source(&self, source: &str) {
        engine().set_source(source)
    }
    fn start_generator(&self, name: &str) {
        engine().start_generator(name)
    }
    fn set_ref_tone(&self, n: usize, spec: Option<Value>) {
        crate::reftones::set(n, spec)
    }
    fn stop_generators(&self) -> Vec<String> {
        engine().stop_generators()
    }
    fn telemetry(&self) -> Value {
        engine().get_telemetry()
    }
    fn scan_all_domains(&self) -> Value {
        engine().scan_all_domains()
    }
    fn domain_id(&self) -> String {
        engine().domain_id()
    }
    fn external_waveform(&self, flow_id: &str) -> Value {
        engine().get_external_flow_waveform(flow_id)
    }
    fn flow_ids(&self) -> Vec<String> {
        engine().flow_ids()
    }
    // Engine flows first, then a flow in any other domain (e.g. a CBC file player's), so the
    // receivers can take anything under the MXL root (util::shm_base(): /dev/shm/mxl on Linux,
    // <temp>/mxl on macOS / Windows).
    fn flow_info(&self, flow_id: &str) -> Option<FlowInfo> {
        flow_info_in(engine(), flow_id)
    }
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        write_head_in(engine(), flow_id)
    }
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        if sdk_reads(engine(), flow_id) {
            return services::mxl_sdk().write_index(flow_id);
        }
        match engine().flow(flow_id) {
            Some(_) => None,
            None => engine().external_flow(flow_id)?.write_index(),
        }
    }
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        read_planar_in(engine(), flow_id, start, count)
    }
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        match engine().flow(flow_id) {
            Some(f) => Some(f.write_head()),
            None => engine().external_flow(flow_id)?.write_head(),
        }
    }
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        match engine().flow(flow_id) {
            Some(f) => f.read_planar(start, count),
            None => engine().external_flow(flow_id).map(|f| f.read_planar(start, count)).unwrap_or_default(),
        }
    }
    fn flow_pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<PcmChunk> {
        engine().get_flow_pcm(flow_id, since, max_frames)
    }
    fn master_head(&self) -> (usize, u64) {
        let mf = engine().master_flow();
        (mf.write_head(), mf.write_seq())
    }
    fn set_batch(&self, on: bool) {
        crate::batch::set(on)
    }
    fn batch_active(&self) -> bool {
        crate::batch::active()
    }
    fn wake_generator(&self, flow_id: &str) {
        crate::spitters::wake(flow_id)
    }
    fn describe(&self, flow_id: &str) -> Option<services::FlowDesc> {
        crate::spitters::describe(flow_id).or_else(|| crate::batch::describe(flow_id)).or_else(|| crate::arpeggio::describe(flow_id))
    }
}

/// Plug the MXL engine into the host.
/// The home domain's finder for the ring library (wbs_mxl::engine()): the engine answers.
struct Home;
impl wbs_mxl::Locate for Home {
    fn shm_base_dir(&self) -> String { crate::engine().shm_base_dir() }
    fn domain_id(&self) -> String { crate::engine().domain_id() }
    fn flow(&self, id: &str) -> Option<std::sync::Arc<wbs_mxl::MxlFlow>> { crate::engine().flow(id) }
    fn external_flow(&self, id: &str) -> Option<wbs_mxl::ExtFlow> { crate::engine().external_flow(id) }
    fn scan_all_domains(&self) -> serde_json::Value { crate::engine().scan_all_domains() }
    fn flow_ids(&self) -> Vec<String> { crate::engine().flow_ids() }
}

pub fn plug() {
    wbs_mxl::provide_home(Box::new(Home));
    wbs_plugin::register(&Mxl);
    services::provide_mxl(Box::new(Mxl));
    wbs_plugin::path::provide(hop);
}

/// The signal path of the engine's own flows (wbs_plugin::path): the edge bridge into the master, and every
/// generator (POD-33 tones, ABP-1 Bit Spitter, the 8-channel test flows, the spitters, batch and arpeggio).
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let gen = |what: String| Some(Hop::new().step(format!("Generated on the MXL clock (PTP / TAI): {what}")));
    match flow {
        "wbs-flow-master-stereo" => {
            let src = engine().active_source();
            let ch = if crate::source_channels(&src) == 6 { "5.1 whole (L R C LFE Ls Rs)" } else { "stereo, onto L / R" };
            Some(Hop::new().origin(format!("PipeWire source {src}")).step(format!("Edge bridge (parec): captured 48 kHz 16-bit, {ch}, into the Master Bus")))
        }
        "wbs-flow-ref-tone" => gen("POD-33 REF 1: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs".into()),
        "wbs-flow-ref-tone-2" | "wbs-flow-ref-tone-3" | "wbs-flow-ref-tone-4" => gen(format!("POD-33 REF {}: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs", &flow[flow.len() - 1..])),
        "wbs-flow-ref-tone-low" => gen(format!("POD-33 tone, {} Hz sine at -18 dBFS, the same on all six channels", crate::low_tone_hz())),
        "wbs-flow-bit-spitter" => gen("ABP-1 Bit Spitter walking ones: one bit a second, a 1 kHz square at that bit's weight (-6 ... -60 dBFS), all six channels".into()),
        "wbs-flow-8ch-id" => gen("8-Channel ID: channel n at n x 100 Hz, -18 dBFS".into()),
        "wbs-flow-8ch-diagonal" => gen("8-Channel Diagonal: 1 kHz, -38 ... -3 dBFS rising across channels 1-8, mirrored every 2 s".into()),
        f if f.starts_with("wbs-flow-batch-") && crate::batch::describe(f).is_none() => {
            gen("ABS-1 Bit Spitter batch bank, each pair its own source and tone at -20 dBFS (sent once the batch is switched on)".into())
        }
        _ => {
            let d = crate::spitters::describe(flow).or_else(|| crate::batch::describe(flow)).or_else(|| crate::arpeggio::describe(flow))?;
            let fault = if d.fault.is_empty() { String::new() } else { format!(", line fault {}", d.fault) };
            gen(format!("{}{fault}", d.source))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fake_cbc_flow, scratch};
    use std::path::Path;

    #[test]
    fn service_falls_back_to_external_flows() {
        let base = scratch("plugin-ext");
        let dom = Path::new(&base).join("domain_1");
        fake_cbc_flow(&dom, "cbc-flow", "{\"id\":\"cbc-flow\",\"label\":\"Clip\",\"channel_count\":2}", 2, 100, 3 * 100 + 40);
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);

        // engine flows win
        let m = flow_info_in(&e, "wbs-flow-master-stereo").unwrap();
        assert_eq!((m.channel_count, m.buffer_length, m.quantum), (6, 480000, 256));
        assert_eq!(write_head_in(&e, "wbs-flow-master-stereo"), Some(0));
        assert_eq!(read_planar_in(&e, "wbs-flow-master-stereo", 0, 4), vec![vec![0.0; 4]; 6], "MXL67-1 is 5.1");

        // then any other domain's flow
        let x = flow_info_in(&e, "cbc-flow").unwrap();
        assert_eq!((x.flow_id.as_str(), x.label.as_str(), x.domain_id.as_str()), ("cbc-flow", "Clip", "domain_1"));
        assert_eq!((x.channel_count, x.sample_rate, x.quantum, x.buffer_length), (2, 48000, 480, 100));
        assert_eq!(write_head_in(&e, "cbc-flow"), Some(40));
        let p = read_planar_in(&e, "cbc-flow", 98, 4);
        assert_eq!(p, vec![vec![98.0, 99.0, 0.0, 1.0], vec![10098.0, 10099.0, 10000.0, 10001.0]]);

        // unknown flows: nothing
        assert!(flow_info_in(&e, "nope").is_none());
        assert_eq!(write_head_in(&e, "nope"), None);
        assert!(read_planar_in(&e, "nope", 0, 4).is_empty());
        e.stop();
        let _ = std::fs::remove_dir_all(&base);
    }
}
