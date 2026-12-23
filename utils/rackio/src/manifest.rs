// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The mix manifest: what each master is made of.
//!
//! Why: the user asked for it (user, 2026-12-22: "I want to be able to see in the audio flux capacitor all the channels that make up the master M1 M2",
//! "so a user can pick a track and jump back to the source", "this is what should be routed to the sprockets by defaults", "the things and where they
//! are in space ... in time ... with a full SDP and ANC data on what is in there and what is made of as a side car when recording").
//! How: a module that sums sources into a master registers a provider here (`register`). A reader (the flux capacitor's list, the SPROCKETS recorder
//! and its sidecar) takes `snapshot`. A module does not call another module; they meet here.
//!
//! A source says where it is in space (`pan`, -1 left ... +1 right, when its module knows) and in time (`delay_samples` against the master, when it
//! knows). Its SDP (Session Description Protocol) is made from the flow's facts by `source_sdp`: an MXL (Media eXchange Layer) flow is shared memory,
//! so the media line has port 0 and the flow id is in an `a=x-wbs-mxl-flow` line.

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

/// One source that sums into a master.
#[derive(Clone, Debug, PartialEq)]
pub struct MixSource {
    /// The MXL flow that carries it.
    pub flow: String,
    /// What its module calls it.
    pub label: String,
    /// The module that owns it, by model number (M457, M450 ...).
    pub owner: String,
    /// The footer view that shows the owner, for the jump.
    pub view: String,
    /// Its level into the master, in decibels.
    pub level_decibels: f64,
    /// Its channels and sample rate, when the flow is known.
    pub channels: usize,
    pub rate_hertz: u32,
    /// Where it stands in the stereo field, -1 ... +1, when the module knows.
    pub pan: Option<f64>,
    /// How late it is against the master, in samples, when the module knows.
    pub delay_samples: Option<u64>,
}

/// One master and what sums into it.
#[derive(Clone, Debug, PartialEq)]
pub struct MixManifest {
    /// The name of the master: "M1" or "M2".
    pub master: String,
    /// The MXL flow of the master's output.
    pub flow: String,
    pub label: String,
    pub sources: Vec<MixSource>,
}

/// Where a flow is placed in a place (a stage, a venue, a sport): its spot on the map and how late it is heard there.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub flow: String,
    /// Across the place, -1 (left) ... +1 (right).
    pub across: f64,
    /// Ahead (+1) or behind (-1) the listener.
    pub ahead: f64,
    /// How late it is heard, in seconds, when the place has that (the sound crossing the place at 343 metres a second).
    pub delay_seconds: Option<f64>,
}

type PlacesProvider = Box<dyn Fn() -> Vec<Placed> + Send + Sync>;
type Provider = Box<dyn Fn() -> Vec<MixManifest> + Send + Sync>;
type AncProvider = Box<dyn Fn() -> Value + Send + Sync>;

fn providers() -> &'static Mutex<Vec<(String, Provider)>> {
    static PROVIDERS: OnceLock<Mutex<Vec<(String, Provider)>>> = OnceLock::new();
    PROVIDERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn places_providers() -> &'static Mutex<Vec<(String, PlacesProvider)>> {
    static PROVIDERS: OnceLock<Mutex<Vec<(String, PlacesProvider)>>> = OnceLock::new();
    PROVIDERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn anc_providers() -> &'static Mutex<Vec<(String, AncProvider)>> {
    static PROVIDERS: OnceLock<Mutex<Vec<(String, AncProvider)>>> = OnceLock::new();
    PROVIDERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Registers (or replaces) the provider named `name`. Why: a module calls it once, when it starts.
pub fn register(name: &str, provider: impl Fn() -> Vec<MixManifest> + Send + Sync + 'static) {
    let mut list = crate::lock(providers());
    list.retain(|(existing, _)| existing != name);
    list.push((name.to_string(), Box::new(provider)));
}

/// Registers (or replaces) the provider of places named `name`: where the flows stand in space and time. A source with no pan or delay of its own gets them from here.
pub fn register_places(name: &str, provider: impl Fn() -> Vec<Placed> + Send + Sync + 'static) {
    let mut list = crate::lock(places_providers());
    list.retain(|(existing, _)| existing != name);
    list.push((name.to_string(), Box::new(provider)));
}

/// Registers (or replaces) the provider of ANC (ancillary) data named `name`: the data that rides with the mix (time code, captions, metadata, SCTE).
pub fn register_anc(name: &str, provider: impl Fn() -> Value + Send + Sync + 'static) {
    let mut list = crate::lock(anc_providers());
    list.retain(|(existing, _)| existing != name);
    list.push((name.to_string(), Box::new(provider)));
}

/// Gives the manifests of all providers, joined by master: the sources of one master from every module are one list.
pub fn snapshot() -> Vec<MixManifest> {
    let mut joined: Vec<MixManifest> = Vec::new();
    for (_, provider) in crate::lock(providers()).iter() {
        for manifest in provider() {
            match joined.iter_mut().find(|existing| existing.master == manifest.master) {
                Some(existing) => existing.sources.extend(manifest.sources),
                None => joined.push(manifest),
            }
        }
    }
    // where the sources stand in space and time: from the places that hold them
    let placed: Vec<Placed> = crate::lock(places_providers()).iter().flat_map(|(_, provider)| provider()).collect();
    for source in joined.iter_mut().flat_map(|manifest| manifest.sources.iter_mut()) {
        if let Some(spot) = placed.iter().find(|spot| spot.flow == source.flow) {
            source.pan.get_or_insert(spot.across.clamp(-1.0, 1.0));
            if source.delay_samples.is_none() {
                source.delay_samples = spot.delay_seconds.map(|seconds| (seconds * f64::from(if source.rate_hertz == 0 { 48_000 } else { source.rate_hertz })).round() as u64);
            }
        }
    }
    joined.sort_by(|first, second| first.master.cmp(&second.master));
    joined
}

/// Gives the ANC data of every provider, by provider name.
pub fn anc_snapshot() -> Value {
    let mut object = serde_json::Map::new();
    for (name, provider) in crate::lock(anc_providers()).iter() {
        object.insert(name.clone(), provider());
    }
    Value::Object(object)
}

/// Makes the SDP of one source from its flow facts. Why: every source in a sidecar carries its own SDP (user, 2026-12-22: "a full SDP").
pub fn source_sdp(source: &MixSource) -> String {
    let channels = source.channels.max(1);
    let rate = if source.rate_hertz == 0 { 48_000 } else { source.rate_hertz };
    let session = source.flow.bytes().fold(0u64, |hash, byte| hash.wrapping_mul(31).wrapping_add(u64::from(byte)));
    [
        "v=0".to_string(),
        format!("o=- {session} {session} IN IP4 127.0.0.1"),
        format!("s={}", if source.label.is_empty() { &source.flow } else { &source.label }),
        format!("i=owner {}", source.owner),
        "c=IN IP4 0.0.0.0".to_string(),
        "t=0 0".to_string(),
        "m=audio 0 RTP/AVP 97".to_string(),
        format!("a=rtpmap:97 L24/{rate}/{channels}"),
        "a=ptime:1".to_string(),
        "a=ts-refclk:ptp=IEEE1588-2008:traceable".to_string(),
        "a=mediaclk:direct=0".to_string(),
        format!("a=x-wbs-mxl-flow:{}", source.flow),
    ]
    .join("\r\n")
        + "\r\n"
}

/// Gives a manifest as JSON (JavaScript Object Notation), each source with its SDP. Why: the flux capacitor's list and the recorder's sidecar read the same shape.
pub fn manifest_json(manifests: &[MixManifest]) -> Value {
    Value::Array(
        manifests
            .iter()
            .map(|manifest| {
                json!({
                    "master": manifest.master, "flow": manifest.flow, "label": manifest.label,
                    "sources": manifest.sources.iter().map(|source| json!({
                        "flow": source.flow, "label": source.label, "owner": source.owner, "view": source.view, "level_db": source.level_decibels,
                        "channels": source.channels, "rate": source.rate_hertz, "pan": source.pan, "delay_samples": source.delay_samples, "sdp": source_sdp(source),
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(flow: &str) -> MixSource {
        MixSource { flow: flow.into(), label: "MIC".into(), owner: "M457".into(), view: "premix".into(), level_decibels: -6.0, channels: 2, rate_hertz: 48_000, pan: Some(-0.5), delay_samples: None }
    }

    #[test]
    fn a_source_takes_its_place_in_space_and_time_from_the_places() {
        register("test-place-source", || vec![MixManifest { master: "M8".into(), flow: "out".into(), label: "OUT".into(), sources: vec![source("placed-flow")] }]);
        register_places("test-place", || vec![Placed { flow: "placed-flow".into(), across: -2.0, ahead: 0.5, delay_seconds: Some(0.1) }]);
        let joined = snapshot().into_iter().find(|manifest| manifest.master == "M8").unwrap();
        assert_eq!(joined.sources[0].pan, Some(-0.5), "a pan the module gave stays");
        let json = manifest_json(&[joined]);
        assert_eq!(json[0]["sources"][0]["delay_samples"], 4800);
    }

    #[test]
    fn providers_of_one_master_are_joined_and_each_source_has_an_sdp() {
        register("test-first", || vec![MixManifest { master: "M9".into(), flow: "out".into(), label: "OUT".into(), sources: vec![source("a")] }]);
        register("test-second", || vec![MixManifest { master: "M9".into(), flow: "out".into(), label: "OUT".into(), sources: vec![source("b")] }]);
        let joined = snapshot().into_iter().find(|manifest| manifest.master == "M9").unwrap();
        assert_eq!(joined.sources.len(), 2);
        let json = manifest_json(&[joined]);
        let sdp = json[0]["sources"][1]["sdp"].as_str().unwrap();
        assert!(sdp.contains("a=rtpmap:97 L24/48000/2") && sdp.contains("a=x-wbs-mxl-flow:b") && sdp.ends_with("\r\n"));
    }
}
