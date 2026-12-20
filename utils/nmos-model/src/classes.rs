// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The class and datatype descriptors of the IS-12 device model.
//!
//! The descriptors are the AMWA (Advanced Media Workflow Association) MS-05-02 models themselves, and those of the
//! monitoring feature set (BCP-008) (models/, bundled by build.rs), so that a controller sees exactly the standard's descriptors. This file adds the
//! Ward-Beck classes: WbsApiEndpoint and the four Wbs*Parameter classes.
//!
//! Why it is a separate file: the descriptors are fixed data of the standard. model.rs holds the objects and their
//! methods, and re-exports the public items of this file (class_name, class_descriptor …).

use serde_json::{json, Value};
use std::sync::OnceLock;
use wbs_plugin::params::{Kind as ParameterKind, Param};

use crate::model::{ACTION_CLASS, BOOLEAN_CLASS, ENDPOINT_CLASS, NUMBER_CLASS, STRING_CLASS};

/// The models that build.rs bundles (CLASSES, DATATYPES as JSON (JavaScript Object Notation) text). Why: the
/// registry parses them one time.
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
    let property = |index: u32, name: &str, type_name: Value, sequence: bool, nullable: bool, description: &str| {
        json!({"description": description, "id": {"level": 3, "index": index}, "name": name, "typeName": type_name, "isReadOnly": true,
               "isNullable": nullable, "isSequence": sequence, "isDeprecated": false, "constraints": null})
    };
    json!({
        "description": "A Ward-Beck Tap module's API block: one /api path. value is what GET answers; Post sends a body to it",
        "classId": ENDPOINT_CLASS, "name": "WbsApiEndpoint", "fixedRole": null,
        "properties": [
            property(1, "path", json!("NcString"), false, false, "The Tap API path"),
            property(2, "methods", json!("NcString"), true, false, "The HTTP methods the path answers (GET, POST)"),
            property(3, "value", json!("NcString"), false, true, "What GET answers, as JSON text (null for a POST-only path)"),
            property(4, "lastResult", json!("NcString"), false, true, "What the last Post answered, as JSON text"),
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

/// Gives the four parameter class descriptors (boolean, number, string, action).
///
/// Why: each parameter of the Tap's registry is one object of one of these classes.
fn parameter_classes() -> Vec<Value> {
    let property = |index: u32, name: &str, type_name: &str, read_only: bool, sequence: bool, nullable: bool, description: &str| {
        json!({"description": description, "id": {"level": 3, "index": index}, "name": name, "typeName": type_name, "isReadOnly": read_only,
               "isNullable": nullable, "isSequence": sequence, "isDeprecated": false, "constraints": null})
    };
    let base = |value: Option<&str>| {
        let mut properties = vec![
            property(1, "path", "NcString", true, false, false, "The parameter's path in the Tap's registry (faders/3/level)"),
            property(2, "label", "NcString", true, false, false, "The console's words for it (FADERS 3 · LEVEL)"),
        ];
        if let Some(value_type) = value {
            properties.push(property(3, "value", value_type, false, false, true, "Its value; Set writes it through the module (only while the Tap allows control from the network)"));
        }
        properties.push(property(4, "onAir", "NcBoolean", true, false, false, "It can take signal off air"));
        properties
    };
    let class = |id: [i64; 4], name: &str, description: &str, class_properties: Vec<Value>, methods: Value| {
        json!({"description": description, "classId": id, "name": name, "fixedRole": null, "properties": class_properties, "methods": methods, "events": []})
    };
    let mut number = base(Some("NcFloat64"));
    number.extend([
        property(5, "minimum", "NcFloat64", true, false, false, "The least value"),
        property(6, "maximum", "NcFloat64", true, false, false, "The greatest value"),
        property(7, "step", "NcFloat64", true, false, false, "The step"),
        property(8, "unit", "NcString", true, false, false, "The unit (dB, or empty)"),
    ]);
    let mut text = base(Some("NcString"));
    text.push(property(5, "options", "NcString", true, true, false, "The values it can take (an enum), empty for free text"));
    vec![
        class(BOOLEAN_CLASS, "WbsBoolParameter", "A Ward-Beck Tap parameter that is on or off", base(Some("NcBoolean")), json!([])),
        class(NUMBER_CLASS, "WbsNumberParameter", "A Ward-Beck Tap parameter that is a number in a range", number, json!([])),
        class(STRING_CLASS, "WbsStringParameter", "A Ward-Beck Tap parameter that is words: one of its options, or free text", text, json!([])),
        class(ACTION_CLASS, "WbsActionParameter", "A Ward-Beck Tap key that does something", base(None), json!([{
            "description": "Do it (only while the Tap allows control from the network)", "id": {"level": 3, "index": 1}, "name": "Fire",
            "resultDatatype": "NcMethodResult", "parameters": [], "isDeprecated": false,
        }])),
    ]
}

/// Gives the class id of a parameter. Why: `Device::add_params()` makes each object with it.
pub fn parameter_class(parameter: &Param) -> [i64; 4] {
    match parameter.kind {
        ParameterKind::Bool => BOOLEAN_CLASS,
        ParameterKind::Number { .. } => NUMBER_CLASS,
        ParameterKind::Enum(_) | ParameterKind::Text => STRING_CLASS,
        ParameterKind::Action => ACTION_CLASS,
    }
}

/// Gives the registry, parsed one time: the standard's classes and datatypes, and the Ward-Beck classes.
///
/// Why: each descriptor lookup reads it.
pub(crate) fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let parse = |text: &&str| serde_json::from_str::<Value>(text).ok();
        let mut classes: Vec<Value> = generated::CLASSES.iter().filter_map(parse).collect();
        classes.push(endpoint_class());
        classes.extend(parameter_classes());
        let mut datatypes: Vec<Value> = [
            ("NcBoolean", "Boolean primitive type"), ("NcInt16", "short"), ("NcInt32", "long"), ("NcInt64", "longlong"),
            ("NcUint16", "unsignedshort"), ("NcUint32", "unsignedlong"), ("NcUint64", "unsignedlonglong"),
            ("NcFloat32", "unrestrictedfloat"), ("NcFloat64", "unrestricteddouble"), ("NcString", "UTF-8 string"),
        ]
        .iter()
        .map(|(name, description)| json!({"description": description, "name": name, "type": 0, "constraints": null}))
        .collect();
        datatypes.extend(generated::DATATYPES.iter().filter_map(parse));
        Registry { classes, datatypes }
    })
}

/// Gives a classId JSON list as numbers. Why: the lookups compare class ids.
pub(crate) fn ids(class_id: &Value) -> Vec<i64> {
    class_id.as_array().map(|items| items.iter().filter_map(|item| item.as_i64()).collect()).unwrap_or_default()
}

/// Gives the parent class: the last field dropped, and an authority key with it.
///
/// Why: an inherited descriptor adds the properties, methods and events of each parent.
pub fn parent(id: &[i64]) -> Option<Vec<i64>> {
    if id.len() <= 1 {
        return None;
    }
    let mut parent_id = id[..id.len() - 1].to_vec();
    while parent_id.len() > 1 && *parent_id.last().unwrap() <= 0 {
        parent_id.pop();
    }
    Some(parent_id)
}

/// Gives the class level (the level of its element ids): the fields without the authority keys.
///
/// Why: a class's own properties and methods have this level.
pub fn level(id: &[i64]) -> usize {
    id.iter().enumerate().filter(|(field_index, field)| *field_index == 0 || **field > 0).count()
}

/// Gives the descriptor of one class id, without its parents. Why: the other lookups start from it.
fn class_raw(id: &[i64]) -> Option<&'static Value> {
    registry().classes.iter().find(|class| ids(&class["classId"]) == id)
}

/// GetControlClass: gives the descriptor, with the properties, methods and events of its parents when `inherited`.
///
/// Why: a controller learns each object's class from it.
pub fn class_descriptor(id: &[i64], inherited: bool) -> Option<Value> {
    let mut descriptor = class_raw(id)?.clone();
    if inherited {
        let mut parent_class = parent(id);
        while let Some(parent_id) = parent_class {
            if let Some(parent_descriptor) = class_raw(&parent_id) {
                for list_name in ["properties", "methods", "events"] {
                    let extra = parent_descriptor[list_name].as_array().cloned().unwrap_or_default();
                    if let Some(list) = descriptor[list_name].as_array_mut() {
                        list.extend(extra);
                    }
                }
            }
            parent_class = parent(&parent_id);
        }
    }
    Some(descriptor)
}

/// Gives a class's name ("?" when not known). Why: error messages and Ember+ show it.
pub fn class_name(id: &[i64]) -> String {
    class_raw(id).and_then(|class| class["name"].as_str()).unwrap_or("?").to_string()
}

/// GetDatatype: gives the descriptor; a struct also has its parent's fields when `inherited`.
///
/// Why: a controller learns each type from it.
pub fn datatype_descriptor(name: &str, inherited: bool) -> Option<Value> {
    let find = |type_name: &str| registry().datatypes.iter().find(|descriptor| descriptor["name"] == type_name);
    let mut descriptor = find(name)?.clone();
    if inherited && descriptor["type"] == 2 {
        let mut parent = descriptor["parentType"].as_str().map(String::from);
        while let Some(parent_name) = parent {
            let Some(parent_descriptor) = find(&parent_name) else { break };
            let extra = parent_descriptor["fields"].as_array().cloned().unwrap_or_default();
            if let Some(fields) = descriptor["fields"].as_array_mut() {
                fields.extend(extra);
            }
            parent = parent_descriptor["parentType"].as_str().map(String::from);
        }
    }
    Some(descriptor)
}

/// Gives the property descriptor of `class` (inherited ones too) for `id`.
///
/// Why: Get, Set and invoke check that a property exists and if it is read only.
pub(crate) fn property(class: &[i64], id: (u32, u32)) -> Option<Value> {
    let descriptor = class_descriptor(class, true)?;
    descriptor["properties"].as_array()?.iter().find(|property| property["id"]["level"] == id.0 && property["id"]["index"] == id.1).cloned()
}

