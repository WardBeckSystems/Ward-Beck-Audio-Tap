// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The asset catalogue and the cart rack as this plugin asks them: by their routes inside the Tap, never by their crates
//! (docs/PAM-DESIGN.md, section 8).

use serde_json::{json, Value};
use uuid::Uuid;
use wbs_as_run_log::Catalogue;
use wbs_plugin::reply::Reply;
use wbs_plugin::RouteResult;

const CATALOGUE: &str = "/api/catalogue";

/// The asset catalogue of this Tap.
pub(crate) struct Routes;

/// Writes a text so that it can be a value in the query of an address.
fn escaped(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// Reads the answer of a route. `who`: the part that was asked, for the reason.
pub(crate) fn answer_of(who: &str, reply: Option<RouteResult>) -> Result<Value, String> {
    match reply {
        None => Err(format!("{who} does not run in this Tap")),
        Some(Err(reason)) => Err(format!("{who} does not answer: {reason}")),
        Some(Ok(Reply::Json(status, body))) => {
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            if status == 200 { Ok(body) } else { Err(format!("{who}: {}", body["error"].as_str().unwrap_or("its answer has another form"))) }
        }
        Some(Ok(_)) => Err(format!("the answer of {who} has another form")),
    }
}

fn ask(query: &str) -> Result<Value, String> {
    answer_of("the asset catalogue", wbs_plugin::route_get(CATALOGUE, query))
}

fn tell(body: Value) -> Result<(), String> {
    answer_of("the asset catalogue", wbs_plugin::route_post(CATALOGUE, &body.to_string())).map(|_| ())
}

impl Catalogue for Routes {
    fn assets_with_identifier(&self, value: &str, scheme: Option<&str>) -> Result<Vec<Uuid>, String> {
        let scheme = scheme.map(|scheme| format!("&scheme={}", escaped(scheme))).unwrap_or_default();
        let answer = ask(&format!("identifier={}{scheme}", escaped(value)))?;
        let assets = answer["assets"].as_array().ok_or("the answer of the asset catalogue has no assets")?;
        assets.iter().map(|asset| asset.as_str().and_then(|text| Uuid::parse_str(text).ok()).ok_or_else(|| "the asset catalogue gave an asset that has no UUID".to_string())).collect()
    }

    fn entries(&self, asset: Uuid, data_type: &str) -> Result<Vec<(i64, Value)>, String> {
        let known = ask(&format!("uuid={asset}"))?;
        Ok(known["entries"][data_type].as_array().into_iter().flatten().filter_map(|entry| Some((entry["entry_id"].as_i64()?, entry["value"].clone()))).collect())
    }

    fn add(&self, asset: Uuid, data_type: &str, value: &Value) -> Result<(), String> {
        // The Tap read it from a log that a person imported; the reference says from where.
        tell(json!({"action": "add", "uuid": asset, "data_type": data_type, "value": value, "source": {"kind": "import", "reference": "as-run"}}))
    }

    fn remove(&self, asset: Uuid, entry: i64) -> Result<(), String> {
        tell(json!({"action": "remove", "uuid": asset, "entry_id": entry}))
    }
}
