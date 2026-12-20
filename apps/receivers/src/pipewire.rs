// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The hardware and PipeWire points: the PipeWire graph, the node that carries the audio, and the parec reader.
//!
//! Why a separate file: to read a sound card or a PipeWire node is one source job. point.rs calls
//! `run_pipewire`; the tests call `resolve_pipewire_in` and `parse_graph_quantum` with fixed data.

use crate::point::TestPoint;
use crate::{lock, run, PythonError, TapRing, MAXIMUM_CHANNELS, RING_SECONDS};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use wbs_pyshim::socket as py;

/// Gives the PipeWire graph (pw-dump). Tries three times, 8 s each. Empty when pw-dump never answered.
///
/// Why: a hardware or PipeWire point finds its node in the graph. A busy machine can need more than one try. An empty list
/// means "no answer", not "each object is gone".
fn pipewire_objects() -> Vec<Value> {
    for _ in 0..3 {
        let objects = wbs_common::parse_pipewire_dump(&run(&["pw-dump"], 8.0));
        if !objects.is_empty() {
            return objects;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Vec::new()
}

/// Gives the PipeWire graph quantum in frames (the PipeWire "packet") from the output of `pw-metadata`.
///
/// Why: the ring and the parec reads of a hardware or PipeWire point use one quantum as their packet. A forced quantum wins.
/// The value is between 32 and 16384; 1024 when none is set.
pub fn parse_graph_quantum(out: &str) -> i64 {
    let mut force = None;
    let mut quantum = None;
    for (key, slot) in [("clock.force-quantum", &mut force), ("clock.quantum", &mut quantum)] {
        if let Some(found_at) = out.find(&format!("'{key}'")) {
            if let Some((_, rest)) = out[found_at..].split_once("value:'") {
                if let Some(value) = py::parse_int(rest.split('\'').next().unwrap_or("")) {
                    *slot = Some(value);
                }
            }
        }
    }
    let mut quantum_value = force.filter(|&value| value != 0).unwrap_or(0);
    if quantum_value <= 0 {
        quantum_value = quantum.filter(|&value| value != 0).unwrap_or(1024);
    }
    quantum_value.clamp(32, 16384)
}

/// Gives the graph quantum of this machine. Why: `run_pipewire` sizes its packets with it.
fn graph_quantum() -> usize {
    parse_graph_quantum(&run(&["pw-metadata", "-n", "settings", "0"], 3.0)) as usize
}

/// The PipeWire node that a point can read: (parec device arguments, description, channel count).
///
/// Why: `resolve_pipewire_in` gives it, and `run_pipewire` starts parec with it.
pub type PipewireTarget = (Vec<String>, String, i64);

/// Finds the node of a hardware (ALSA (Advanced Linux Sound Architecture) card) or PipeWire (PipeWire node or port id) reference in a PipeWire-dump object list.
/// Gives ((parec device arguments, description, channels), objects).
///
/// Why: the user picks a card or a node. parec needs a source, a sink monitor or a playback stream. For a capture
/// stream, the function takes the node that feeds it. The errors tell the user why a reference has no audio.
pub fn resolve_pipewire_in(kind: &str, reference: &str, objects: Vec<Value>) -> Result<(PipewireTarget, Vec<Value>), PythonError> {
    if objects.is_empty() {
        return Err(PythonError::lookup("PipeWire did not answer (pw-dump): is the sound server running?".to_string()));
    }
    let empty = Map::new();
    let properties = |object: &Value| -> Map<String, Value> {
        object.get("info").and_then(|information| information.get("props")).and_then(|properties_value| properties_value.as_object()).unwrap_or(&empty).clone()
    };
    let text_of = |map: &Map<String, Value>, key: &str| -> String { map.get(key).and_then(|value| value.as_str()).unwrap_or("").to_string() };
    let type_of = |object: &Value| -> String { object.get("type").and_then(|text| text.as_str()).unwrap_or("").to_string() };
    let mut by_id: HashMap<Option<i64>, &Value> = HashMap::new();
    for object in &objects {
        by_id.insert(object.get("id").and_then(|value| value.as_i64()), object);
    }

    /// Gives the parec target of node `node_id`, or None when the node has no audio that parec can read.
    ///
    /// Why: each kind of node needs other parec arguments. `depth` stops the search after one link upstream.
    fn node_target(
        node_id: Option<i64>,
        depth: u32,
        objects: &[Value],
        by_id: &HashMap<Option<i64>, &Value>,
        properties: &dyn Fn(&Value) -> Map<String, Value>,
    ) -> Result<Option<PipewireTarget>, PythonError> {
        let object = match by_id.get(&node_id) {
            Some(found) => *found,
            None => return Ok(None),
        };
        if !object.get("type").and_then(|text| text.as_str()).unwrap_or("").ends_with("Node") {
            return Ok(None);
        }
        let properties_map = properties(object);
        let text_of = |key: &str| properties_map.get(key).and_then(|value| value.as_str()).unwrap_or("").to_string();
        let media_class = text_of("media.class");
        let name = text_of("node.name");
        let channels_value = properties_map.get("audio.channels").cloned().unwrap_or(Value::Null);
        let channel_count = if py::truthy(&channels_value) { py::integer_of(&channels_value)? } else { 2 };
        if media_class.starts_with("Audio/Source") {
            return Ok(Some((vec![format!("--device={name}")], format!("{name} (source)"), channel_count)));
        }
        if media_class.starts_with("Audio/Sink") {
            return Ok(Some((vec![format!("--device={name}.monitor")], format!("{name} (sink monitor)"), channel_count)));
        }
        if media_class == "Stream/Output/Audio" {
            let serial = py::str_of(properties_map.get("object.serial").unwrap_or(&Value::Null));
            let app = properties_map.get("application.name").filter(|value| py::truthy(value)).map(py::str_of).unwrap_or(name.clone());
            return Ok(Some((vec![format!("--monitor-stream={serial}")], format!("{app} (playback stream)"), channel_count)));
        }
        if media_class == "Stream/Input/Audio" && depth == 0 {
            for link in objects {
                if link.get("type").and_then(|text| text.as_str()).unwrap_or("").ends_with("Link") {
                    let link_information = link.get("info").cloned().unwrap_or(Value::Null);
                    if link_information.get("input-node-id").and_then(|value| value.as_i64()) == node_id && node_id.is_some() {
                        let up = link_information.get("output-node-id").and_then(|value| value.as_i64());
                        if let Some(target) = node_target(up, 1, objects, by_id, properties)? {
                            let who = if name.is_empty() { "capture stream".to_string() } else { name.clone() };
                            return Ok(Some((target.0, format!("{} -> {}", target.1, who), target.2)));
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
        let mut candidates: Vec<&Value> = objects
            .iter()
            .filter(|object| {
                let properties_map = properties(object);
                type_of(object).ends_with("Node")
                    && py::str_of(properties_map.get("alsa.card").unwrap_or(&json!(""))) == card
                    && (text_of(&properties_map, "media.class").starts_with("Audio/Source") || text_of(&properties_map, "media.class").starts_with("Audio/Sink"))
            })
            .collect();
        candidates.sort_by_key(|object| if text_of(&properties(object), "media.class").starts_with("Audio/Source") { 0 } else { 1 });
        for object in candidates {
            if let Some(target) = node_target(object.get("id").and_then(|value| value.as_i64()), 0, &objects, &by_id, &properties)? {
                return Ok((target, objects.clone()));
            }
        }
        return Err(PythonError::lookup(format!("ALSA card {card} has no PipeWire node (profile off or card busy)")));
    }

    let mut object_id = py::parse_int(reference.split('.').next().unwrap_or(""))
        .ok_or_else(|| PythonError::lookup(format!("not a PipeWire object id: {reference}")))?;
    let object = by_id.get(&Some(object_id)).copied().ok_or_else(|| PythonError::lookup(format!("PipeWire object {object_id} is gone")))?;
    if type_of(object).ends_with("Port") {
        object_id = py::integer_of(properties(object).get("node.id").unwrap_or(&json!(-1)))?;
    }
    match node_target(Some(object_id), 0, &objects, &by_id, &properties)? {
        Some(target) => Ok((target, objects.clone())),
        None => Err(PythonError::lookup(format!("PipeWire object {reference} carries no tappable audio"))),
    }
}

/// Registers the capture of a point, from the PipeWire node of its parec arguments (`--device=<node>`) into the slot's MXL (Media eXchange Layer)
/// flow `flow_id`, as a link of the paths (wbs_plugin::path::link). Err: no device in the arguments, or a loop (feedback).
///
/// Why: the SDP (Session Description Protocol) contract (user, 2026-12-19): every PipeWire connection is signalled on the paths, and one that would
/// be feedback is never made.
pub(crate) fn point_link(device_arguments: &[String], flow_id: &str, description: &str) -> Result<wbs_plugin::path::Link, PythonError> {
    let device = device_arguments
        .iter()
        .find_map(|argument| argument.strip_prefix("--device="))
        .ok_or_else(|| PythonError::lookup(format!("no PipeWire device for {description}")))?;
    wbs_plugin::path::link(device, &format!("flow:{flow_id}"), format!("receiver point: parec of {description}"))
        .map_err(|error| PythonError { class: "RuntimeError", message: format!("not connected: {error}") })
}

/// The hardware and PipeWire sources of a point.
impl TestPoint {
    /// Finds the node of the point in the live PipeWire graph. Why: `run_pipewire` needs the parec target.
    fn resolve_pipewire(&self) -> Result<(PipewireTarget, Vec<Value>), PythonError> {
        let objects = pipewire_objects();
        resolve_pipewire_in(&self.kind, &self.reference, objects)
    }

    /// Reads the node with parec (float32, one quantum each read) into the ring until the point stops.
    ///
    /// Why: a hardware or PipeWire point meters a sound card or a PipeWire node. parec gives the audio without a new
    /// PipeWire client library in the Tap.
    pub(crate) fn run_pipewire(&self) -> Result<(), PythonError> {
        let ((device_arguments, description, channel_count), _objects) = self.resolve_pipewire()?;
        let channels = (channel_count.min(MAXIMUM_CHANNELS as i64)).max(1) as usize;
        let packet_frames = graph_quantum();
        let sample_rate;
        {
            let mut state = lock(&self.state);
            state.channels = channels;
            state.packet_frames = packet_frames;
            state.source = description.clone();
            state.ring = Some(TapRing::new(channels, packet_frames, state.sample_rate, RING_SECONDS));
            sample_rate = state.sample_rate;
        }
        let latency_milliseconds = ((1000 * packet_frames as u64 / sample_rate as u64) as i64).max(1);
        let mut arguments: Vec<String> = device_arguments;
        arguments.push("--format=float32le".into());
        arguments.push(format!("--rate={sample_rate}"));
        arguments.push(format!("--channels={channels}"));
        arguments.push("--raw".into());
        arguments.push(format!("--latency-msec={latency_milliseconds}"));
        // The capture is a link of the paths, held until parec ends (this function returns); a loop is never made.
        let _held = point_link(&arguments, crate::SLOTS[self.slot].flow_id, &description)?;
        let mut child: Child = Command::new("parec")
            .args(&arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| {
                let mut python_error = PythonError::from(error);
                if python_error.class == "FileNotFoundError" {
                    python_error.message = format!("{}: 'parec'", python_error.message);
                }
                python_error
            })?;
        *lock(&self.child_process_id) = Some(child.id());
        if self.stopped() {
            wbs_sys::kill(child.id(), wbs_sys::SIGTERM);
        }
        lock(&self.state).status = "running".into();
        let chunk = packet_frames * channels * 4;
        let channel_count = channels;
        let mut stdout = child.stdout.take().expect("piped stdout");
        let mut raw = vec![0u8; chunk];
        while !self.stopped() {
            // This is BufferedReader.read(n): read until n bytes or EOF.
            let mut got = 0;
            while got < chunk {
                match stdout.read(&mut raw[got..]) {
                    Ok(0) => break,
                    Ok(received) => got += received,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if got == 0 || got < 4 * channel_count {
                if !self.stopped() {
                    self.fail(format!("parec ended ({description})"), None);
                }
                break;
            }
            let got = got - got % (4 * channel_count);
            let frames = got / (4 * channel_count);
            let mut planar = vec![Vec::with_capacity(frames); channel_count];
            for (sample_index, sample_bytes) in raw[..got].chunks_exact(4).enumerate() {
                planar[sample_index % channel_count].push(f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]]));
            }
            let mut state = lock(&self.state);
            state.write_planar(self.slot, &planar);
        }
        *lock(&self.child_process_id) = None;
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
        let arguments = vec!["--device=wbs_test_point_sink.monitor".to_string(), "--raw".to_string()];
        let held_link = point_link(&arguments, "wbs-test-point-rx", "test").ok().expect("a link");
        assert!(wbs_plugin::path::links().iter().any(|link| link.from == "pw:wbs_test_point_sink" && link.to == "wbs-test-point-rx"));
        drop(held_link);
        assert!(!wbs_plugin::path::links().iter().any(|link| link.to == "wbs-test-point-rx"));
        assert!(point_link(&["--raw".to_string()], "wbs-test-point-rx", "test").is_err(), "no device: no link");
    }
}
