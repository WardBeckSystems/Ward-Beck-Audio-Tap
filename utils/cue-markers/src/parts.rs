// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The markers as the asset catalogue keeps them: one value of its data type `parts` for each marker
//! (WardBeckSystems/WBSps.ca-Site-building-tools#165, #191). This file makes and reads the values; the caller sends them
//! by the route of the catalogue. It opens nothing.
//!
//! ```json
//! {"position": {"sample": 9600480, "sample_rate": 48000}, "name": "segue_start",
//!  "type": {"label": "cue marker", "namespace": "local:wbs-cue-markers"},
//!  "definition": "set by tool: level finder; accepted by a person"}
//! ```
//!
//! The name of a person is not in the value: the catalogue lets a name leave only when its person agreed, and a part has
//! no place for that. A marker that comes back says `a person`.

use crate::record::{CueMarkers, Marker, Markers, Setter, SetterKind};
use crate::written::Refusal;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The label of the type of a part that is a cue marker.
pub const PART_TYPE: &str = "cue marker";
/// The namespace of that type. Why `local:`: the term is ours, and is in no list of the European Broadcasting Union.
pub const PART_NAMESPACE: &str = "local:wbs-cue-markers";
/// What stands for the name of a person.
const A_PERSON: &str = "a person";
const ACCEPTED: &str = "; accepted by a person";

/// Tells whether a value of `parts` is a cue marker.
pub fn is_cue_marker(part: &Value) -> bool {
    part["type"]["label"] == PART_TYPE && part["type"]["namespace"] == PART_NAMESPACE
}

/// Gives who set the marker, without the name of a person.
fn definition_of(marker: &Marker) -> String {
    let setter = match marker.set_by.kind {
        SetterKind::Person => "set by a person".to_string(),
        SetterKind::Tool => format!("set by tool: {}", marker.set_by.name),
        SetterKind::File => format!("set by file: {}", marker.set_by.name),
    };
    if marker.accepted_by.is_some() { setter + ACCEPTED } else { setter }
}

/// Reads what `definition_of` wrote. None: it is not such a text.
fn setter_of(definition: &str) -> Option<(Setter, Option<String>)> {
    let (setter, accepted_by) = match definition.strip_suffix(ACCEPTED) {
        Some(setter) => (setter, Some(A_PERSON.to_string())),
        None => (definition, None),
    };
    let (kind, name) = if setter == "set by a person" {
        (SetterKind::Person, A_PERSON)
    } else if let Some(name) = setter.strip_prefix("set by tool: ") {
        (SetterKind::Tool, name)
    } else {
        (SetterKind::File, setter.strip_prefix("set by file: ")?)
    };
    Some((Setter { kind, name: name.into(), other: BTreeMap::new() }, accepted_by))
}

impl CueMarkers {
    /// Gives each known marker as a value of the data type `parts`, in the order of `Markers::set`.
    pub fn to_parts(&self) -> Result<Vec<Value>, Refusal> {
        self.check()?;
        let part = |(name, marker): (&str, &Marker)| {
            json!({
                "position": {"sample": marker.sample, "sample_rate": self.sample_rate},
                "name": name,
                "type": {"label": PART_TYPE, "namespace": PART_NAMESPACE},
                "definition": definition_of(marker),
            })
        };
        Ok(self.markers.set().map(part).collect())
    }

    /// Reads the markers of `asset` from its values of `parts`. A part that is no cue marker is passed over. None: it has
    /// no cue marker. Refused: two markers with one name, markers at two sample rates, or a part that this crate did not write.
    pub fn from_parts<'part>(asset: Uuid, parts: impl IntoIterator<Item = &'part Value>) -> Result<Option<CueMarkers>, Refusal> {
        let (mut markers, mut sample_rate) = (Map::new(), None);
        for part in parts.into_iter().filter(|part| is_cue_marker(part)) {
            let wrong = |what: &str| Refusal::not_valid(format!("a cue marker of {asset} {what}"));
            let name = part["name"].as_str().ok_or_else(|| wrong("has no name"))?;
            let (sample, rate) = part["position"]["sample"].as_u64().zip(part["position"]["sample_rate"].as_u64()).ok_or_else(|| wrong("has no position"))?;
            let (set_by, accepted_by) = part["definition"].as_str().and_then(setter_of).ok_or_else(|| wrong("does not say who or what set it"))?;
            if sample_rate.is_some_and(|known| known != rate) {
                return Err(wrong("counts at another sample rate than the others"));
            }
            sample_rate = Some(rate);
            let marker = Marker { sample, set_by, accepted_by, other: BTreeMap::new() };
            if markers.insert(name.to_string(), json!(marker)).is_some() {
                return Err(wrong(&format!("is there twice: {name}")));
            }
        }
        let Some(sample_rate) = sample_rate.and_then(|rate| u32::try_from(rate).ok()) else { return Ok(None) };
        let markers: Markers = serde_json::from_value(Value::Object(markers)).map_err(|error| Refusal::not_valid(error.to_string()))?;
        let record = CueMarkers { asset, sample_rate, markers, other: BTreeMap::new() };
        record.check()?;
        Ok(Some(record))
    }
}
