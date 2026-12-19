// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X770 CG: the OGraf Server API v1 of the mxl-browser-source (github.com/LeeO86/mxl-browser-source, MIT; its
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

/// The instance calls of the one renderer `main`. Why: every action goes there.
const TARGET: &str = "/ograf/v1/renderers/main/target/graphicInstance";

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
    let props = manifest["schema"]["properties"].as_object();
    props.into_iter().flatten()
        .filter(|(_, p)| matches!(p["type"].as_str(), Some("string" | "number" | "integer") | None))
        .map(|(k, p)| Field {
            key: k.clone(),
            label: p["title"].as_str().or(p["gddOptions"]["label"].as_str()).unwrap_or(k).to_string(),
            number: matches!(p["type"].as_str(), Some("number" | "integer")),
        })
        .collect()
}

/// Reads the library. A manifest already in `known` (same id) is not fetched again. Why: the refresher reads it
/// each second; a manifest changes only with a new upload (a new id or a re-pick).
pub fn graphics(base: &str, known: &[Graphic]) -> Result<Vec<Graphic>, String> {
    let list = remote::get(&url(base, "/ograf/v1/graphics"))?;
    let mut out = Vec::new();
    for g in list["graphics"].as_array().into_iter().flatten() {
        let Some(id) = g["id"].as_str() else { continue };
        if let Some(k) = known.iter().find(|k| k.id == id) {
            out.push(k.clone());
            continue;
        }
        let m = remote::get(&url(base, &format!("/ograf/v1/graphics/{}", enc(id)))).unwrap_or(Value::Null);
        let man = if m["graphic"].is_object() { &m["graphic"] } else { &m };
        out.push(Graphic {
            id: id.into(),
            name: g["name"].as_str().or(man["name"].as_str()).unwrap_or(id).into(),
            steps: man["stepCount"].as_i64().or(g["stepCount"].as_i64()).unwrap_or(1),
            fields: fields(man),
        });
    }
    Ok(out)
}

/// Reads what layer `n` holds. Why: the ON AIR lamp, and TAKE / NEXT / CLEAR act on its instance.
pub fn layer(base: &str, n: u8) -> Result<Layer, String> {
    let v = remote::get(&url(base, "/api/v1/ograf/layers"))?;
    let l = v["layers"].as_array().into_iter().flatten().find(|l| l["layer"].as_u64() == Some(n as u64));
    Ok(l.map(|l| Layer {
        state: l["state"].as_str().unwrap_or("empty").into(),
        graphic: l["graphicId"].as_str().unwrap_or("").into(),
        instance: l["graphicInstanceId"].as_str().unwrap_or("").into(),
        step: l["step"].as_i64(),
    }).unwrap_or(Layer { state: "empty".into(), ..Default::default() }))
}

/// Reads the source's mode: "page" or "ograf". Why: the graphics play only in mode ograf.
pub fn mode(base: &str) -> Result<String, String> {
    Ok(remote::get(&url(base, "/api/v1/source"))?["mode"].as_str().unwrap_or("page").into())
}

/// The render target of layer `n`. Why: every action names it.
fn target(n: u8) -> Value {
    json!({"layer": n})
}

/// Runs an action on the instance of layer `n`: playAction, stopAction or updateAction. Why: TAKE, NEXT, CLEAR.
fn action(base: &str, n: u8, instance: &str, act: &str, params: Value) -> Result<Value, String> {
    remote::post(&url(base, &format!("{TARGET}/{act}")), &json!({"renderTarget": target(n), "graphicInstanceId": instance, "params": params}))
}

/// TAKE: the picked graphic with the typed fields goes on air on layer `n`. Loaded already: its fields are updated
/// and it plays (again); else it is loaded and played. The source goes to mode ograf first when it is not there.
/// Gives what was done ("UPDATE", "PLAY", "LOAD"), or the error.
///
/// Why: one key for the operator, as a CG's TAKE; SPOG's graphics-engine `reveal`.
pub fn take(base: &str, n: u8, template: &str, data: &Value) -> Result<&'static str, String> {
    if template.is_empty() {
        return Err("NO TEMPLATE".into());
    }
    if mode(base)? != "ograf" {
        remote::call("PATCH", &url(base, "/api/v1/source"), Some(&json!({"mode": "ograf"})))?;
    }
    let l = layer(base, n)?;
    if l.graphic == template && !l.instance.is_empty() && matches!(l.state.as_str(), "ready" | "on" | "stopped") {
        action(base, n, &l.instance, "updateAction", json!({"data": data}))?;
        if l.state == "on" {
            return Ok("UPDATE");
        }
        action(base, n, &l.instance, "playAction", json!({}))?;
        return Ok("PLAY");
    }
    let r = remote::post(&url(base, &format!("{TARGET}/load")), &json!({"renderTarget": target(n), "graphicId": template, "params": {"data": data}}))?;
    let inst = r["graphicInstanceId"].as_str().ok_or("LOAD GAVE NO INSTANCE")?.to_string();
    action(base, n, &inst, "playAction", json!({}))?;
    Ok("LOAD")
}

/// NEXT: the next step of the graphic on layer `n` (playAction delta 1). Why: a multi-step graphic (a list, a crawl).
pub fn next(base: &str, n: u8) -> Result<&'static str, String> {
    let l = layer(base, n)?;
    if l.instance.is_empty() {
        return Err("LAYER EMPTY".into());
    }
    action(base, n, &l.instance, "playAction", json!({"delta": 1}))?;
    Ok("NEXT")
}

/// CLEAR: the graphic on layer `n` animates off (stopAction); pressed again when it is off, the layer is cleared
/// (the instance disposed). Why: a CG's CLEAR takes it off air; the second press frees the layer.
pub fn clear(base: &str, n: u8) -> Result<&'static str, String> {
    let l = layer(base, n)?;
    if l.instance.is_empty() {
        return Ok("EMPTY");
    }
    if l.state == "on" {
        action(base, n, &l.instance, "stopAction", json!({}))?;
        return Ok("STOP");
    }
    remote::call("PUT", &url(base, &format!("{TARGET}/clear")), Some(&json!({"filters": [{"renderTarget": target(n)}]})))?;
    Ok("CLEAR")
}

/// Percent-encodes a graphic id for a path. Why: an id may hold spaces or slashes.
fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
