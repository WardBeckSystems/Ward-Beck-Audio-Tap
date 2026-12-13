// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The class and datatype descriptors of the IS-12 device model.
//!
//! The descriptors are the AMWA MS-05-02 models themselves, and those of the monitoring feature set (BCP-008)
//! (models/, bundled by build.rs), so that a controller sees exactly the standard's descriptors. This file adds the
//! Ward-Beck classes: WbsApiEndpoint and the four Wbs*Parameter classes.
//!
//! Why it is a separate file: the descriptors are fixed data of the standard. model.rs holds the objects and their
//! methods, and re-exports the public items of this file (class_name, class_descriptor …).

use serde_json::{json, Value};
use std::sync::OnceLock;
use wbs_plugin::params::{Kind as PKind, Param};

use crate::model::{ACTION_CLASS, BOOL_CLASS, ENDPOINT_CLASS, NUMBER_CLASS, STRING_CLASS};

/// The models that build.rs bundles (CLASSES, DATATYPES as JSON text). Why: the registry parses them one time.
mod generated {
    include!(concat!(env!("OUT_DIR"), "/generated.rs"));
}

/// All class and datatype descriptors. Why: GetControlClass, GetDatatype and the class manager read them.
pub(crate) struct Registry {
    pub(crate) classes: Vec<Value>,
    pub(crate) datatypes: Vec<Value>,
}

/// Gives the WbsApiEndpoint class descriptor. Why: each /api path of a module is one object of this class.
fn endpoint_class() -> Value {
    let prop = |i: u32, name: &str, ty: Value, seq: bool, nullable: bool, d: &str| {
        json!({"description": d, "id": {"level": 3, "index": i}, "name": name, "typeName": ty, "isReadOnly": true,
               "isNullable": nullable, "isSequence": seq, "isDeprecated": false, "constraints": null})
    };
    json!({
        "description": "A Ward-Beck Tap module's API block: one /api path. value is what GET answers; Post sends a body to it",
        "classId": ENDPOINT_CLASS, "name": "WbsApiEndpoint", "fixedRole": null,
        "properties": [
            prop(1, "path", json!("NcString"), false, false, "The Tap API path"),
            prop(2, "methods", json!("NcString"), true, false, "The HTTP methods the path answers (GET, POST)"),
            prop(3, "value", json!("NcString"), false, true, "What GET answers, as JSON text (null for a POST-only path)"),
            prop(4, "lastResult", json!("NcString"), false, true, "What the last Post answered, as JSON text"),
        ],
        "methods": [{
            "description": "POST a body to the path (only while the Tap allows control from the network)",
            "id": {"level": 3, "index": 1}, "name": "Post", "resultDatatype": "NcMethodResultPropertyValue",
            "parameters": [{"description": "The body, JSON text", "name": "body", "typeName": "NcString", "isNullable": true, "isSequence": false, "constraints": null}],
            "isDeprecated": false,
        }],
        "events": [],
    })
}

/// Gives the four parameter class descriptors (bool, number, string, action).
///
/// Why: each parameter of the Tap's registry is one object of one of these classes.
fn param_classes() -> Vec<Value> {
    let prop = |i: u32, name: &str, ty: &str, ro: bool, seq: bool, nullable: bool, d: &str| {
        json!({"description": d, "id": {"level": 3, "index": i}, "name": name, "typeName": ty, "isReadOnly": ro,
               "isNullable": nullable, "isSequence": seq, "isDeprecated": false, "constraints": null})
    };
    let base = |value: Option<&str>| {
        let mut v = vec![
            prop(1, "path", "NcString", true, false, false, "The parameter's path in the Tap's registry (faders/3/level)"),
            prop(2, "label", "NcString", true, false, false, "The console's words for it (FADERS 3 · LEVEL)"),
        ];
        if let Some(t) = value {
            v.push(prop(3, "value", t, false, false, true, "Its value; Set writes it through the module (only while the Tap allows control from the network)"));
        }
        v.push(prop(4, "onAir", "NcBoolean", true, false, false, "It can take signal off air"));
        v
    };
    let class = |id: [i64; 4], name: &str, d: &str, props: Vec<Value>, methods: Value| {
        json!({"description": d, "classId": id, "name": name, "fixedRole": null, "properties": props, "methods": methods, "events": []})
    };
    let mut num = base(Some("NcFloat64"));
    num.extend([
        prop(5, "minimum", "NcFloat64", true, false, false, "The least value"),
        prop(6, "maximum", "NcFloat64", true, false, false, "The greatest value"),
        prop(7, "step", "NcFloat64", true, false, false, "The step"),
        prop(8, "unit", "NcString", true, false, false, "The unit (dB, or empty)"),
    ]);
    let mut text = base(Some("NcString"));
    text.push(prop(5, "options", "NcString", true, true, false, "The values it can take (an enum), empty for free text"));
    vec![
        class(BOOL_CLASS, "WbsBoolParameter", "A Ward-Beck Tap parameter that is on or off", base(Some("NcBoolean")), json!([])),
        class(NUMBER_CLASS, "WbsNumberParameter", "A Ward-Beck Tap parameter that is a number in a range", num, json!([])),
        class(STRING_CLASS, "WbsStringParameter", "A Ward-Beck Tap parameter that is words: one of its options, or free text", text, json!([])),
        class(ACTION_CLASS, "WbsActionParameter", "A Ward-Beck Tap key that does something", base(None), json!([{
            "description": "Do it (only while the Tap allows control from the network)", "id": {"level": 3, "index": 1}, "name": "Fire",
            "resultDatatype": "NcMethodResult", "parameters": [], "isDeprecated": false,
        }])),
    ]
}

/// Gives the class id of a parameter. Why: Device::add_params() makes each object with it.
pub fn param_class(p: &Param) -> [i64; 4] {
    match p.kind {
        PKind::Bool => BOOL_CLASS,
        PKind::Number { .. } => NUMBER_CLASS,
        PKind::Enum(_) | PKind::Text => STRING_CLASS,
        PKind::Action => ACTION_CLASS,
    }
}

/// Gives the registry, parsed one time: the standard's classes and datatypes, and the Ward-Beck classes.
///
/// Why: each descriptor lookup reads it.
pub(crate) fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| {
        let parse = |t: &&str| serde_json::from_str::<Value>(t).ok();
        let mut classes: Vec<Value> = generated::CLASSES.iter().filter_map(parse).collect();
        classes.push(endpoint_class());
        classes.extend(param_classes());
        let mut datatypes: Vec<Value> = [
            ("NcBoolean", "Boolean primitive type"), ("NcInt16", "short"), ("NcInt32", "long"), ("NcInt64", "longlong"),
            ("NcUint16", "unsignedshort"), ("NcUint32", "unsignedlong"), ("NcUint64", "unsignedlonglong"),
            ("NcFloat32", "unrestrictedfloat"), ("NcFloat64", "unrestricteddouble"), ("NcString", "UTF-8 string"),
        ]
        .iter()
        .map(|(n, d)| json!({"description": d, "name": n, "type": 0, "constraints": null}))
        .collect();
        datatypes.extend(generated::DATATYPES.iter().filter_map(parse));
        Registry { classes, datatypes }
    })
}

/// Gives a classId JSON list as numbers. Why: the lookups compare class ids.
pub(crate) fn ids(v: &Value) -> Vec<i64> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default()
}

/// Gives the parent class: the last field dropped, and an authority key with it.
///
/// Why: an inherited descriptor adds the properties, methods and events of each parent.
pub fn parent(id: &[i64]) -> Option<Vec<i64>> {
    if id.len() <= 1 {
        return None;
    }
    let mut p = id[..id.len() - 1].to_vec();
    while p.len() > 1 && *p.last().unwrap() <= 0 {
        p.pop();
    }
    Some(p)
}

/// Gives the class level (the level of its element ids): the fields without the authority keys.
///
/// Why: a class's own properties and methods have this level.
pub fn level(id: &[i64]) -> usize {
    id.iter().enumerate().filter(|(i, x)| *i == 0 || **x > 0).count()
}

/// Gives the descriptor of one class id, without its parents. Why: the other lookups start from it.
fn class_raw(id: &[i64]) -> Option<&'static Value> {
    registry().classes.iter().find(|c| ids(&c["classId"]) == id)
}

/// GetControlClass: gives the descriptor, with the properties, methods and events of its parents when `inherited`.
///
/// Why: a controller learns each object's class from it.
pub fn class_descriptor(id: &[i64], inherited: bool) -> Option<Value> {
    let mut d = class_raw(id)?.clone();
    if inherited {
        let mut p = parent(id);
        while let Some(pid) = p {
            if let Some(b) = class_raw(&pid) {
                for k in ["properties", "methods", "events"] {
                    let extra = b[k].as_array().cloned().unwrap_or_default();
                    if let Some(a) = d[k].as_array_mut() {
                        a.extend(extra);
                    }
                }
            }
            p = parent(&pid);
        }
    }
    Some(d)
}

/// Gives a class's name ("?" when not known). Why: error messages and Ember+ show it.
pub fn class_name(id: &[i64]) -> String {
    class_raw(id).and_then(|c| c["name"].as_str()).unwrap_or("?").to_string()
}

/// GetDatatype: gives the descriptor; a struct also has its parent's fields when `inherited`.
///
/// Why: a controller learns each type from it.
pub fn datatype_descriptor(name: &str, inherited: bool) -> Option<Value> {
    let find = |n: &str| registry().datatypes.iter().find(|d| d["name"] == n);
    let mut d = find(name)?.clone();
    if inherited && d["type"] == 2 {
        let mut parent = d["parentType"].as_str().map(String::from);
        while let Some(pn) = parent {
            let Some(p) = find(&pn) else { break };
            let extra = p["fields"].as_array().cloned().unwrap_or_default();
            if let Some(a) = d["fields"].as_array_mut() {
                a.extend(extra);
            }
            parent = p["parentType"].as_str().map(String::from);
        }
    }
    Some(d)
}

/// Gives the property descriptor of `class` (inherited ones too) for `id`.
///
/// Why: Get, Set and invoke check that a property exists and if it is read only.
pub(crate) fn property(class: &[i64], id: (u32, u32)) -> Option<Value> {
    let d = class_descriptor(class, true)?;
    d["properties"].as_array()?.iter().find(|p| p["id"]["level"] == id.0 && p["id"]["index"] == id.1).cloned()
}

