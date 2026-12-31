// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ADM (Audio Definition Model) of a delivered file comes from the asset catalogue
//! (WardBeckSystems/WBSps.ca-Site-building-tools#196, and #179): the catalogue keeps what an operator declared of a
//! recording, and a delivery of that recording gets it without a second declaration in the request.
//!
//! - Only what was declared: a recording with no declaration gets no model, and the profile decides if that is allowed.
//! - A request that has its own `audio_model` for a file keeps it.
//! - A profile that takes no audio model gets none.
//! - The declaration is of the tracks of the recording. It goes along only when it says what each channel of the delivered
//!   layout is and names no other track: a stereo file from a recording of eight declared tracks gets no model, because
//!   nobody declared what its two channels are.
//! - A performer and a role are in the model only when the request says `names_agreed`, and the performer only when the
//!   declaration says that this person agreed.

use serde_json::{Map, Value};
use wbs_delivery_package::AudioModelRule;
use wbs_plugin::reply::Reply;

/// The data type of the catalogue that keeps the declaration.
const DATA_TYPE: &str = "audio_definition_model";

/// Gives what the catalogue has declared of the recording `asset`. None: nothing, or the catalogue does not run.
pub(crate) fn declared_in_catalogue(asset: &str) -> Option<Value> {
    let Some(Ok(Reply::Json(200, body))) = wbs_plugin::route_get("/api/catalogue", &format!("uuid={asset}")) else { return None };
    let answer: Value = serde_json::from_slice(&body).ok()?;
    answer["entries"][DATA_TYPE].get(0).map(|entry| entry["value"].clone())
}

/// Takes the names out of a declaration that may not go along.
fn without_names(mut declaration: Value, names_agreed: bool) -> Value {
    for source in declaration["sources"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        let performer_agreed = source.get("performer").is_some_and(|performer| performer["agreed"] == true);
        if !(names_agreed && performer_agreed) {
            source.remove("performer");
        }
        if !names_agreed {
            source.remove("role");
        }
    }
    declaration
}

/// Tells whether a declaration says what each channel of the layout is, and names no other track.
fn fits(declaration: &Value, layout: &str) -> bool {
    let channel_count: u64 = match layout {
        "mono" => 1,
        "stereo" => 2,
        "5.0" => 5,
        "5.1" => 6,
        "7.1" => 8,
        _ => return false,
    };
    let mut tracks: Vec<u64> = Vec::new();
    for source in declaration["sources"].as_array().into_iter().flatten() {
        tracks.extend(source["audio"]["bed"]["tracks"].as_array().into_iter().flatten().filter_map(Value::as_u64));
        tracks.extend(source["audio"]["object"]["track"].as_u64());
    }
    tracks.sort_unstable();
    tracks.dedup();
    tracks == (1..=channel_count).collect::<Vec<u64>>()
}

/// Puts the declared audio model into each file of a delivery request that names a recording and has none.
pub(crate) fn fill(request: &mut Map<String, Value>, rule: AudioModelRule, declared: &dyn Fn(&str) -> Option<Value>) {
    if rule == AudioModelRule::Never {
        return;
    }
    let names_agreed = request.get("names_agreed") == Some(&Value::Bool(true));
    let files = request.get_mut("files").and_then(Value::as_array_mut);
    for file in files.into_iter().flatten().filter_map(Value::as_object_mut) {
        let has_model = file.get("audio_model").is_some_and(|model| !model.is_null());
        let layout = file.get("layout").and_then(Value::as_str).unwrap_or_default();
        let declaration = file.get("asset").and_then(Value::as_str).filter(|_| !has_model).and_then(declared).filter(|declaration| fits(declaration, layout));
        if let Some(declaration) = declaration {
            file.insert("audio_model".into(), without_names(declaration, names_agreed));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TAKE: &str = "0195d3a0-0000-7000-8000-0000000000c1";
    const OTHER: &str = "0195d3a0-0000-7000-8000-0000000000c2";

    fn declaration() -> Value {
        json!({"programme": {"name": "News"}, "sources": [
            {"name": "Stage", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}},
            {"name": "Host", "audio": {"object": {"track": 3, "position": {"azimuth": 0.0, "elevation": 0.0}}}, "performer": {"name": "A. Person", "agreed": true}, "role": "host"},
            {"name": "Guest", "audio": {"object": {"track": 4, "position": {"azimuth": 0.0, "elevation": 0.0}}}, "performer": {"name": "B. Person"}},
            {"name": "Effects", "audio": {"object": {"track": 5, "position": {"azimuth": 0.0, "elevation": 0.0}}}},
        ]})
    }

    fn request(names_agreed: bool) -> Map<String, Value> {
        let own = json!({"sources": [{"name": "Own", "audio": {"bed": {"pack": "AP_00010002", "tracks": [1, 2]}}}]});
        let files = json!([
            {"role": "mix", "layout": "5.0", "asset": TAKE}, {"role": "stem", "layout": "stereo", "asset": TAKE, "audio_model": own}, {"role": "other", "layout": "stereo", "asset": OTHER},
            {"role": "clip", "layout": "stereo", "clip": {}}, {"role": "fold-down", "layout": "stereo", "asset": TAKE},
        ]);
        json!({"profile": "x", "title": "x", "files": files, "names_agreed": names_agreed}).as_object().unwrap().clone()
    }

    fn declared(asset: &str) -> Option<Value> {
        (asset == TAKE).then(declaration)
    }

    #[test]
    fn a_delivery_gets_the_declared_model_of_its_recording_without_names_that_nobody_agreed_to() {
        let mut filled = request(false);
        fill(&mut filled, AudioModelRule::WhenDeclared, &declared);
        let files = filled["files"].as_array().unwrap();
        let model = &files[0]["audio_model"];
        assert_eq!(model["programme"]["name"], "News");
        assert_eq!(model["sources"][0], declaration()["sources"][0]);
        // Nobody said that the names may go along: no performer and no role.
        assert!(model["sources"].as_array().unwrap().iter().all(|source| source.get("performer").is_none() && source.get("role").is_none()), "{model}");
        // The model of the request stays, a recording with no declaration gets none, and a clip is not asked for.
        assert_eq!(files[1]["audio_model"]["sources"][0]["name"], "Own");
        assert!(files[2].get("audio_model").is_none() && files[3].get("audio_model").is_none());
        // Two channels from a recording of five declared tracks: nobody declared what the two are.
        assert!(files[4].get("audio_model").is_none());
        // The delivery package reads the result as its own request.
        let read: wbs_delivery_package::FileRequest = serde_json::from_value(files[0].clone()).unwrap();
        assert_eq!(read.audio_model.unwrap().sources.len(), 4);

        let mut with_names = request(true);
        fill(&mut with_names, AudioModelRule::Required, &declared);
        let sources = with_names["files"][0]["audio_model"]["sources"].clone();
        assert_eq!((&sources[1]["performer"]["name"], &sources[1]["role"]), (&json!("A. Person"), &json!("host")));
        assert!(sources[2].get("performer").is_none(), "this person did not agree: {sources}");

        let mut never = request(true);
        fill(&mut never, AudioModelRule::Never, &declared);
        assert!(never["files"][0].get("audio_model").is_none());
    }

    #[test]
    fn without_the_catalogue_nothing_is_declared() {
        assert_eq!(declared_in_catalogue(TAKE), None);
    }
}
