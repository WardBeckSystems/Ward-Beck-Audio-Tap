// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The hw and pw points: the PipeWire graph, the node that carries the audio, and the parec reader.
//!
//! Why a separate file: to read a sound card or a PipeWire node is one source job. point.rs calls
//! `run_pipewire`; the tests call `resolve_pipewire_in` and `parse_graph_quantum` with fixed data.

use crate::point::TestPoint;
use crate::{lock, run, PyErr, TapRing, MAX_CHANNELS, RING_SECONDS};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use wbs_pyshim::socket as py;

/// Gives the PipeWire graph (pw-dump). Tries three times, 8 s each. Empty when pw-dump never answered.
///
/// Why: a hw or pw point finds its node in the graph. A busy machine can need more than one try. An empty list
/// means "no answer", not "each object is gone".
fn pw_objects() -> Vec<Value> {
    for _ in 0..3 {
        let objs = wbs_common::parse_pw_dump(&run(&["pw-dump"], 8.0));
        if !objs.is_empty() {
            return objs;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Vec::new()
}

/// Gives the PipeWire graph quantum in frames (the PipeWire "packet") from the output of `pw-metadata`.
///
/// Why: the ring and the parec reads of a hw or pw point use one quantum as their packet. A forced quantum wins.
/// The value is between 32 and 16384; 1024 when none is set.
pub fn parse_graph_quantum(out: &str) -> i64 {
    let mut force = None;
    let mut quantum = None;
    for (key, slot) in [("clock.force-quantum", &mut force), ("clock.quantum", &mut quantum)] {
        if let Some(i) = out.find(&format!("'{key}'")) {
            if let Some((_, rest)) = out[i..].split_once("value:'") {
                if let Some(v) = py::parse_int(rest.split('\'').next().unwrap_or("")) {
                    *slot = Some(v);
                }
            }
        }
    }
    let mut q = force.filter(|&v| v != 0).unwrap_or(0);
    if q <= 0 {
        q = quantum.filter(|&v| v != 0).unwrap_or(1024);
    }
    q.clamp(32, 16384)
}

/// Gives the graph quantum of this machine. Why: `run_pipewire` sizes its packets with it.
fn graph_quantum() -> usize {
    parse_graph_quantum(&run(&["pw-metadata", "-n", "settings", "0"], 3.0)) as usize
}

/// The PipeWire node that a point can read: (parec device args, description, channel count).
///
/// Why: `resolve_pipewire_in` gives it, and `run_pipewire` starts parec with it.
pub type PwTarget = (Vec<String>, String, i64);

/// Finds the node of a hw (ALSA card) or pw (PipeWire node or port id) reference in a pw-dump object list.
/// Gives ((parec device args, description, channels), objs).
///
/// Why: the user picks a card or a node. parec needs a source, a sink monitor or a playback stream. For a capture
/// stream, the function takes the node that feeds it. The errors tell the user why a reference has no audio.
pub fn resolve_pipewire_in(kind: &str, reference: &str, objs: Vec<Value>) -> Result<(PwTarget, Vec<Value>), PyErr> {
    if objs.is_empty() {
        return Err(PyErr::lookup("PipeWire did not answer (pw-dump): is the sound server running?".to_string()));
    }
    let empty = Map::new();
    let props = |o: &Value| -> Map<String, Value> {
        o.get("info").and_then(|i| i.get("props")).and_then(|p| p.as_object()).unwrap_or(&empty).clone()
    };
    let s = |m: &Map<String, Value>, k: &str| -> String { m.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string() };
    let typ = |o: &Value| -> String { o.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string() };
    let mut by_id: HashMap<Option<i64>, &Value> = HashMap::new();
    for o in &objs {
        by_id.insert(o.get("id").and_then(|v| v.as_i64()), o);
    }

    /// Gives the parec target of node `nid`, or None when the node has no audio that parec can read.
    ///
    /// Why: each kind of node needs other parec arguments. `depth` stops the search after one link upstream.
    fn node_target(
        nid: Option<i64>,
        depth: u32,
        objs: &[Value],
        by_id: &HashMap<Option<i64>, &Value>,
        props: &dyn Fn(&Value) -> Map<String, Value>,
    ) -> Result<Option<PwTarget>, PyErr> {
        let o = match by_id.get(&nid) {
            Some(o) => *o,
            None => return Ok(None),
        };
        if !o.get("type").and_then(|t| t.as_str()).unwrap_or("").ends_with("Node") {
            return Ok(None);
        }
        let p = props(o);
        let gs = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mc = gs("media.class");
        let name = gs("node.name");
        let chv = p.get("audio.channels").cloned().unwrap_or(Value::Null);
        let ch = if py::truthy(&chv) { py::integer_of(&chv)? } else { 2 };
        if mc.starts_with("Audio/Source") {
            return Ok(Some((vec![format!("--device={name}")], format!("{name} (source)"), ch)));
        }
        if mc.starts_with("Audio/Sink") {
            return Ok(Some((vec![format!("--device={name}.monitor")], format!("{name} (sink monitor)"), ch)));
        }
        if mc == "Stream/Output/Audio" {
            let serial = py::str_of(p.get("object.serial").unwrap_or(&Value::Null));
            let app = p.get("application.name").filter(|v| py::truthy(v)).map(py::str_of).unwrap_or(name.clone());
            return Ok(Some((vec![format!("--monitor-stream={serial}")], format!("{app} (playback stream)"), ch)));
        }
        if mc == "Stream/Input/Audio" && depth == 0 {
            for l in objs {
                if l.get("type").and_then(|t| t.as_str()).unwrap_or("").ends_with("Link") {
                    let li = l.get("info").cloned().unwrap_or(Value::Null);
                    if li.get("input-node-id").and_then(|v| v.as_i64()) == nid && nid.is_some() {
                        let up = li.get("output-node-id").and_then(|v| v.as_i64());
                        if let Some(t) = node_target(up, 1, objs, by_id, props)? {
                            let who = if name.is_empty() { "capture stream".to_string() } else { name.clone() };
                            return Ok(Some((t.0, format!("{} -> {}", t.1, who), t.2)));
                        }
                    }
                }
            }
            return Ok(None);
        }
        Ok(None)
    }

    if kind == "hw" {
        let card = py::strip(&reference.replace("card", "")).to_string();
        let mut cands: Vec<&Value> = objs
            .iter()
            .filter(|o| {
                let p = props(o);
                typ(o).ends_with("Node")
                    && py::str_of(p.get("alsa.card").unwrap_or(&json!(""))) == card
                    && (s(&p, "media.class").starts_with("Audio/Source") || s(&p, "media.class").starts_with("Audio/Sink"))
            })
            .collect();
        cands.sort_by_key(|o| if s(&props(o), "media.class").starts_with("Audio/Source") { 0 } else { 1 });
        for o in cands {
            if let Some(t) = node_target(o.get("id").and_then(|v| v.as_i64()), 0, &objs, &by_id, &props)? {
                return Ok((t, objs.clone()));
            }
        }
        return Err(PyErr::lookup(format!("ALSA card {card} has no PipeWire node (profile off or card busy)")));
    }

    let mut oid = py::parse_int(reference.split('.').next().unwrap_or(""))
        .ok_or_else(|| PyErr::lookup(format!("not a PipeWire object id: {reference}")))?;
    let o = by_id.get(&Some(oid)).copied().ok_or_else(|| PyErr::lookup(format!("PipeWire object {oid} is gone")))?;
    if typ(o).ends_with("Port") {
        oid = py::integer_of(props(o).get("node.id").unwrap_or(&json!(-1)))?;
    }
    match node_target(Some(oid), 0, &objs, &by_id, &props)? {
        Some(t) => Ok((t, objs.clone())),
        None => Err(PyErr::lookup(format!("PipeWire object {reference} carries no tappable audio"))),
    }
}

/// Registers the capture of a point, from the PipeWire node of its parec args (`--device=<node>`) into the slot's MXL
/// flow `flow_id`, as a link of the paths (wbs_plugin::path::link). Err: no device in the args, or a loop (feedback).
///
/// Why: the SDP contract (user, 2026-12-19): every PipeWire connection is signalled on the paths, and one that would
/// be feedback is never made.
pub(crate) fn point_link(dev_args: &[String], flow_id: &str, desc: &str) -> Result<wbs_plugin::path::Link, PyErr> {
    let dev = dev_args
        .iter()
        .find_map(|a| a.strip_prefix("--device="))
        .ok_or_else(|| PyErr::lookup(format!("no PipeWire device for {desc}")))?;
    wbs_plugin::path::link(dev, &format!("flow:{flow_id}"), format!("receiver point: parec of {desc}"))
        .map_err(|e| PyErr { class: "RuntimeError", msg: format!("not connected: {e}") })
}

/// The hw and pw sources of a point.
impl TestPoint {
    /// Finds the node of the point in the live PipeWire graph. Why: `run_pipewire` needs the parec target.
    fn resolve_pipewire(&self) -> Result<(PwTarget, Vec<Value>), PyErr> {
        let objs = pw_objects();
        resolve_pipewire_in(&self.kind, &self.reference, objs)
    }

    /// Reads the node with parec (float32, one quantum each read) into the ring until the point stops.
    ///
    /// Why: a hw or pw point meters a sound card or a PipeWire node. parec gives the audio without a new
    /// PipeWire client library in the Tap.
    pub(crate) fn run_pipewire(&self) -> Result<(), PyErr> {
        let ((dev_args, desc, ch), _objs) = self.resolve_pipewire()?;
        let channels = (ch.min(MAX_CHANNELS as i64)).max(1) as usize;
        let packet_frames = graph_quantum();
        let sample_rate;
        {
            let mut s = lock(&self.st);
            s.channels = channels;
            s.packet_frames = packet_frames;
            s.source = desc.clone();
            s.ring = Some(TapRing::new(channels, packet_frames, s.sample_rate, RING_SECONDS));
            sample_rate = s.sample_rate;
        }
        let lat_ms = ((1000 * packet_frames as u64 / sample_rate as u64) as i64).max(1);
        let mut args: Vec<String> = dev_args;
        args.push("--format=float32le".into());
        args.push(format!("--rate={sample_rate}"));
        args.push(format!("--channels={channels}"));
        args.push("--raw".into());
        args.push(format!("--latency-msec={lat_ms}"));
        // The capture is a link of the paths, held until parec ends (this function returns); a loop is never made.
        let _held = point_link(&args, crate::SLOTS[self.slot].flow_id, &desc)?;
        let mut child: Child = Command::new("parec")
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                let mut p = PyErr::from(e);
                if p.class == "FileNotFoundError" {
                    p.msg = format!("{}: 'parec'", p.msg);
                }
                p
            })?;
        *lock(&self.child_pid) = Some(child.id());
        if self.stopped() {
            wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
        }
        lock(&self.st).status = "running".into();
        let chunk = packet_frames * channels * 4;
        let n = channels;
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut raw = vec![0u8; chunk];
        while !self.stopped() {
            // This is BufferedReader.read(n): read until n bytes or EOF.
            let mut got = 0;
            while got < chunk {
                match stdout.read(&mut raw[got..]) {
                    Ok(0) => break,
                    Ok(k) => got += k,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if got == 0 || got < 4 * n {
                if !self.stopped() {
                    self.fail(format!("parec ended ({desc})"), None);
                }
                break;
            }
            let got = got - got % (4 * n);
            let frames = got / (4 * n);
            let mut planar = vec![Vec::with_capacity(frames); n];
            for (i, b) in raw[..got].chunks_exact(4).enumerate() {
                planar[i % n].push(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            }
            let mut s = lock(&self.st);
            s.write_planar(self.slot, &planar);
        }
        *lock(&self.child_pid) = None;
        let _ = child.kill();
        let _ = child.wait();
        Ok(())
    }

}

#[cfg(test)]
mod link_tests {
    use super::point_link;

    #[test]
    fn a_point_is_a_link_from_its_node() {
        let args = vec!["--device=wbs_test_point_sink.monitor".to_string(), "--raw".to_string()];
        let l = point_link(&args, "wbs-test-point-rx", "test").ok().expect("a link");
        assert!(wbs_plugin::path::links().iter().any(|i| i.from == "pw:wbs_test_point_sink" && i.to == "wbs-test-point-rx"));
        drop(l);
        assert!(!wbs_plugin::path::links().iter().any(|i| i.to == "wbs-test-point-rx"));
        assert!(point_link(&["--raw".to_string()], "wbs-test-point-rx", "test").is_err(), "no device: no link");
    }
}
