// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X770 CG: the OGraf Server API (Application Programming Interface) v1 of the mxl-browser-source (github.com/LeeO86/mxl-browser-source, MIT; its
//! docs/api.md "OGraf"), driven as keys: TAKE, CLEAR, NEXT on one layer, the TEMPLATE from its library and the
//! fields from the graphic's own schema.
//!
//! Why a separate file: the OGraf calls are one job. They take a copy of the settings and give what they read, so the
//! bucket's lock is never held over the network.
//!
//!   GET  /ograf/v1/graphics                         the library: {"graphics": [{id, name, …}]}
//!   GET  /ograf/v1/graphics/{id}                    {"graphic": <manifest: schema, stepCount>, …}
//!   GET  /api/v1/ograf/layers                       {"layers": [{layer, state, graphicId, graphicInstanceId, step}]}
//!   GET  /api/v1/source, PATCH /api/v1/source       mode "ograf" (the renderer of the 8 layers)
//!   POST /ograf/v1/renderers/main/target/graphicInstance/load | playAction | updateAction | stopAction
//!   PUT  /ograf/v1/renderers/main/target/graphicInstance/clear

use crate::model::{Field, Graphic};
use crate::remote::{self, url};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The instance calls of the one renderer `main`. Why: every action goes there.
const TARGET: &str = "/ograf/v1/renderers/main/target/graphicInstance";

/// How long an action waits for the renderer page, and the pause between tries. Why: after the source goes to mode ograf the
/// real function answers HTTP (HyperText Transfer Protocol) 409 ("the renderer page is loading or recovering", docs/ograf.md §6) until its page is up.
const RENDERER_WAIT: Duration = Duration::from_secs(5);
const RENDERER_PAUSE: Duration = Duration::from_millis(100);

/// POSTs an OGraf action, again while the answer is HTTP 409 (nothing was done), for at most `RENDERER_WAIT`.
/// Why: the first TAKE after a prompter or clock page must go on air, not fail.
fn post_when_ready(address: &str, body: &Value) -> Result<Value, String> {
    let started = Instant::now();
    loop {
        match remote::post(address, body) {
            Err(error) if error.starts_with("HTTP 409") && started.elapsed() < RENDERER_WAIT => std::thread::sleep(RENDERER_PAUSE),
            answer => return answer,
        }
    }
}

/// What one layer holds now. Why: TAKE plays again what is loaded, NEXT and CLEAR need its instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    /// empty, loading, ready, on, stopped or error
    pub state: String,
    pub graphic: String,
    pub instance: String,
    pub step: Option<i64>,
}

/// Gives the fields of a manifest: each property of its `schema` (GDD), its title as the label, in the schema's order.
/// Why: the FIELD ring offers them and the dot keyboard types them. Objects and lists are left out (not one line).
pub fn fields(manifest: &Value) -> Vec<Field> {
    let properties = manifest["schema"]["properties"].as_object();
    properties.into_iter().flatten()
        .filter(|(_, property)| matches!(property["type"].as_str(), Some("string" | "number" | "integer") | None))
        .map(|(key, property)| Field {
            key: key.clone(),
            label: property["title"].as_str().or(property["gddOptions"]["label"].as_str()).unwrap_or(key).to_string(),
            number: matches!(property["type"].as_str(), Some("number" | "integer")),
        })
        .collect()
}

/// The most graphics of a library. Why: each one is a request to the function, and the page shows them all.
const MOST_GRAPHICS: usize = 256;

/// The longest time for the manifests that are not known yet. Why: the next read, a second later, reads the others.
const LONGEST_READ: Duration = Duration::from_secs(5);

/// Reads the library, at most MOST_GRAPHICS. A manifest already in `known` (same id) is not fetched again. Why: the
/// refresher reads it each second; a manifest changes only with a new upload (a new id or a re-pick).
pub fn graphics(base: &str, known: &[Graphic]) -> Result<Vec<Graphic>, String> {
    let list = remote::get(&url(base, "/ograf/v1/graphics"))?;
    let started = Instant::now();
    let mut library = Vec::new();
    for entry in list["graphics"].as_array().into_iter().flatten().take(MOST_GRAPHICS) {
        let Some(id) = entry["id"].as_str() else { continue };
        if let Some(known_graphic) = known.iter().find(|known_graphic| known_graphic.id == id) {
            library.push(known_graphic.clone());
            continue;
        }
        if started.elapsed() > LONGEST_READ {
            continue;
        }
        let answer = remote::get(&url(base, &format!("/ograf/v1/graphics/{}", percent_encode(id)))).unwrap_or(Value::Null);
        let manifest = if answer["graphic"].is_object() { &answer["graphic"] } else { &answer };
        library.push(Graphic {
            id: id.into(),
            name: entry["name"].as_str().or(manifest["name"].as_str()).unwrap_or(id).into(),
            steps: manifest["stepCount"].as_i64().or(entry["stepCount"].as_i64()).unwrap_or(1),
            fields: fields(manifest),
        });
    }
    Ok(library)
}

/// Reads what layer `layer_number` holds. Why: the ON AIR lamp, and TAKE / NEXT / CLEAR act on its instance.
pub fn layer(base: &str, layer_number: u8) -> Result<Layer, String> {
    let answer = remote::get(&url(base, "/api/v1/ograf/layers"))?;
    let layer_entry = answer["layers"].as_array().into_iter().flatten().find(|layer_entry| layer_entry["layer"].as_u64() == Some(layer_number as u64));
    Ok(layer_entry.map(|layer_entry| Layer {
        state: layer_entry["state"].as_str().unwrap_or("empty").into(),
        graphic: layer_entry["graphicId"].as_str().unwrap_or("").into(),
        instance: layer_entry["graphicInstanceId"].as_str().unwrap_or("").into(),
        step: layer_entry["step"].as_i64(),
    }).unwrap_or(Layer { state: "empty".into(), ..Default::default() }))
}

/// Reads the source's mode: "page" or "ograf". Why: the graphics play only in mode ograf.
pub fn mode(base: &str) -> Result<String, String> {
    Ok(remote::get(&url(base, "/api/v1/source"))?["mode"].as_str().unwrap_or("page").into())
}

/// The render target of layer `layer_number`. Why: every action names it.
fn target(layer_number: u8) -> Value {
    json!({"layer": layer_number})
}

/// Runs an action on the instance of layer `layer_number`: playAction, stopAction or updateAction. Why: TAKE, NEXT, CLEAR.
fn action(base: &str, layer_number: u8, instance: &str, action_name: &str, params: Value) -> Result<Value, String> {
    post_when_ready(&url(base, &format!("{TARGET}/{action_name}")), &json!({"renderTarget": target(layer_number), "graphicInstanceId": instance, "params": params}))
}

/// TAKE: the picked graphic with the typed fields goes on air on layer `layer_number`. Loaded already: its fields are updated
/// and it plays (again); else it is loaded and played. The source goes to mode ograf first when it is not there.
/// Gives what was done ("UPDATE", "PLAY", "LOAD"), or the error.
///
/// Why: one key for the operator, as a CG's TAKE; SPOG's (Like.audio SPOG) graphics-engine `reveal`.
pub fn take(base: &str, layer_number: u8, template: &str, data: &Value) -> Result<&'static str, String> {
    if template.is_empty() {
        return Err("NO TEMPLATE".into());
    }
    if mode(base)? != "ograf" {
        remote::call("PATCH", &url(base, "/api/v1/source"), Some(&json!({"mode": "ograf"})))?;
    }
    let layer_now = layer(base, layer_number)?;
    if layer_now.graphic == template && !layer_now.instance.is_empty() && matches!(layer_now.state.as_str(), "ready" | "on" | "stopped") {
        action(base, layer_number, &layer_now.instance, "updateAction", json!({"data": data}))?;
        if layer_now.state == "on" {
            return Ok("UPDATE");
        }
        action(base, layer_number, &layer_now.instance, "playAction", json!({}))?;
        return Ok("PLAY");
    }
    let answer = post_when_ready(&url(base, &format!("{TARGET}/load")), &json!({"renderTarget": target(layer_number), "graphicId": template, "params": {"data": data}}))?;
    let instance = answer["graphicInstanceId"].as_str().ok_or("LOAD GAVE NO INSTANCE")?.to_string();
    action(base, layer_number, &instance, "playAction", json!({}))?;
    Ok("LOAD")
}

/// NEXT: the next step of the graphic on layer `layer_number` (playAction delta 1). Why: a multi-step graphic (a list, a crawl).
pub fn next(base: &str, layer_number: u8) -> Result<&'static str, String> {
    let layer_now = layer(base, layer_number)?;
    if layer_now.instance.is_empty() {
        return Err("LAYER EMPTY".into());
    }
    action(base, layer_number, &layer_now.instance, "playAction", json!({"delta": 1}))?;
    Ok("NEXT")
}

/// CLEAR: the graphic on layer `layer_number` animates off (stopAction); pressed again when it is off, the layer is cleared
/// (the instance disposed). Why: a CG's CLEAR takes it off air; the second press frees the layer.
pub fn clear(base: &str, layer_number: u8) -> Result<&'static str, String> {
    let layer_now = layer(base, layer_number)?;
    if layer_now.instance.is_empty() {
        return Ok("EMPTY");
    }
    if layer_now.state == "on" {
        action(base, layer_number, &layer_now.instance, "stopAction", json!({}))?;
        return Ok("STOP");
    }
    remote::call("PUT", &url(base, &format!("{TARGET}/clear")), Some(&json!({"filters": [{"renderTarget": target(layer_number)}]})))?;
    Ok("CLEAR")
}

/// Percent-encodes a graphic id for a path. Why: an id may hold spaces or slashes.
fn percent_encode(identifier: &str) -> String {
    identifier.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}
