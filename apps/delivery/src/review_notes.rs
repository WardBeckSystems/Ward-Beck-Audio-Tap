// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The review notes that lie in the files of a delivery (WardBeckSystems/WBSps.ca-Site-building-tools#157).
//!
//! The asset catalogue follows a note on a recording into every virtual clip that has that part of it
//! (`POST /api/catalogue/notes {"action": "clip"}`). The deliveries are the renderer of the virtual clips, and they use that
//! rule here: when a package is made, each file of it says how many notes lie in it, and how many of them are still open.
//! So nobody sends a package with an open note in it without knowing.
//!
//! Counts only. The text of a note and the name of its writer stay in the catalogue: a note never goes to a receiver, and
//! the manifest has none. The delivery is made in any case: a catalogue that does not answer is told as `reason`.

use serde_json::{json, Value};
use wbs_delivery_package::{DeliveryRequest, FileRequest};
use wbs_plugin::reply::Reply;

const NOTES: &str = "/api/catalogue/notes";

/// Reads the answer of another plugin. An answer that is not 200 is its `error`.
fn answer_of(reply: Option<wbs_plugin::RouteResult>) -> Result<Value, String> {
    match reply {
        Some(Ok(Reply::Json(status, body))) => {
            let answer: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
            if status == 200 {
                Ok(answer)
            } else {
                Err(answer["error"].as_str().unwrap_or("the catalogue refuses").to_string())
            }
        }
        _ => Err("the catalogue does not answer".into()),
    }
}

/// Asks the catalogue of this Tap for the notes in one file: those in its virtual clip, or those of its whole recording.
pub(crate) fn in_catalogue(file: &FileRequest) -> Result<Value, String> {
    match (&file.clip, file.asset) {
        (Some(clip), _) => answer_of(wbs_plugin::route_post(NOTES, &json!({"action": "clip", "clip": clip}).to_string())),
        (None, Some(asset)) => answer_of(wbs_plugin::route_get(NOTES, &format!("uuid={asset}"))),
        (None, None) => Err("the file has no asset and no clip".into()),
    }
}

/// Counts the notes of one answer of the catalogue: `{notes, open, answered, done, without_place, cut_away, not_followed}`.
///
/// - `without_place`: notes whose place in the file is not known. They are counted, because they can be about what is heard.
/// - `cut_away`: notes about a part that is not in the file. They are not in `notes`.
/// - `not_followed`: what the catalogue could not look into, such as a clip inside the clip whose record it does not have.
pub(crate) fn counts(answer: &Value) -> Value {
    let notes: Vec<&Value> = answer["notes"].as_array().into_iter().flatten().collect();
    let in_state = |state: &str| notes.iter().filter(|note| note["note"]["state"] == state).count();
    let without_place = notes.iter().filter(|note| note["places"].as_array().is_none_or(Vec::is_empty)).count();
    json!({
        "notes": notes.len(), "open": in_state("open"), "answered": in_state("answered"), "done": in_state("done"), "without_place": without_place,
        "cut_away": answer["cut_away"].as_u64().unwrap_or(0), "not_followed": answer["not_followed"].as_array().map_or(0, Vec::len),
    })
}

/// Gives the counts for each file of a delivery, in the order of the request: `[{role, …counts}]`, or `[{role, reason}]`.
pub(crate) fn of_delivery(request: &DeliveryRequest, ask: &dyn Fn(&FileRequest) -> Result<Value, String>) -> Value {
    let of_file = |file: &FileRequest| {
        let mut line = match ask(file) {
            Ok(answer) => counts(&answer),
            Err(reason) => json!({"reason": reason}),
        };
        line["role"] = json!(file.role);
        line
    };
    Value::Array(request.files.iter().map(of_file).collect())
}
