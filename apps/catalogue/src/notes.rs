// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The review notes of the recordings (WardBeckSystems/WBSps.ca-Site-building-tools#157). They are lines of timed text in the catalogue;
//! wbs-asset-catalogue keeps them (notes.rs) and follows them along the lineage (follow.rs).
//!
//! ```text
//! GET  /api/catalogue/notes?uuid=<uuid>   {uuid, sample_rate, notes: [{asset, steps, entry_id, revision, note, places, reason}], cut_away,
//!                                         not_followed}: the notes of the asset and of all that it was made from, at their places in it
//! POST /api/catalogue/notes {"action": "add",    uuid, note: {identifier, text, position: {sample, sample_rate, duration_samples?},
//!                                                agent?, written_at?, state?}}
//!                           {"action": "answer", uuid, note: <identifier>, answer: {identifier, text, agent?, written_at?}}
//!                           {"action": "change", uuid, note: <identifier>, text?, state?, revision}
//!                           {"action": "clip",   clip}   the notes in a virtual clip, from its record; nothing is kept
//! ```
//! Each gives {asset, entry_id, revision, revision_before?, note, known}.
//! A note or an answer that is there already (the same identifier) is not added again: the answer has `known: true`. 409: somebody
//! changed the note since `revision`.
//!
//! Who may write is what the Tap allows for every POST. There is no door for people outside: that is for the owner to decide.

use crate::{edit, queue, store};
use serde::Deserialize;
use serde_json::{Map, Value};
use wbs_asset_catalogue::types::text_lines::State;
use wbs_asset_catalogue::{Error, NoteChange, Result};
use wbs_plugin::reply::query_value;

/// The body of a POST. A wrong name or a missing value is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Add { uuid: String, note: Value },
    Answer { uuid: String, note: String, answer: Value },
    Change { uuid: String, note: String, text: Option<String>, state: Option<State>, revision: i64 },
    Clip { clip: Value },
}

/// Answers GET /api/catalogue/notes.
pub fn read(query: &str) -> Result<Value> {
    let uuid = query_value(query, "uuid").ok_or_else(|| Error::Refused("uuid is the UUID of an asset".into()))?;
    store()?.notes(&uuid)
}

/// Does POST /api/catalogue/notes.
pub fn post(fields: Map<String, Value>) -> Result<Value> {
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let (store, by_operator) = (store()?, edit("operator", None, None, None)?);
    let (what, answer) = match request {
        Request::Add { uuid, note } => ("added", store.add_note(&uuid, &note, &by_operator)?),
        Request::Answer { uuid, note, answer } => ("answered", store.answer_note(&uuid, &note, &answer, &by_operator)?),
        Request::Change { uuid, note, text, state, revision } => ("changed", store.change_note(&uuid, &note, &NoteChange { text, state }, revision, &by_operator)?),
        Request::Clip { clip } => return store.notes_of_clip(&clip),
    };
    // The UUID (Universally Unique Identifier) and not the text or the names.
    wbs_log::information("catalogue", &format!("a note is {what} at {}", answer["asset"].as_str().unwrap_or_default()));
    queue::wake();
    Ok(answer)
}

/// The test of this route. tests.rs calls it, because all tests share the one database of the program.
#[cfg(test)]
pub fn check() {
    use serde_json::json;
    use wbs_plugin::reply::Reply;
    const PATH: &str = "/api/catalogue/notes";
    const ASSET: &str = "019b7212-0000-7000-8000-0000000000f1";
    let read = |result: Option<wbs_plugin::RouteResult>| match result.unwrap().unwrap() {
        Reply::Json(status, body) => (status, serde_json::from_slice::<Value>(&body).unwrap()),
        _ => panic!("the answer has another form"),
    };
    let act = |body: Value| read(wbs_plugin::route_post(PATH, &body.to_string()));
    let get = |query: &str| read(wbs_plugin::route_get(PATH, query));

    // The forms that the page sends (AudioAutomation, web/review-notes.ts).
    let signed = |identifier: &str, text: &str| json!({"identifier": identifier, "text": text, "written_at": "2026-12-31T08:00:00Z", "agent": {"who": "person", "names": [{"text": "A. Person"}]}});
    let mut note = signed("one", "Too loud");
    note["position"] = json!({"sample": 48, "sample_rate": 48_000, "duration_samples": 24});
    assert_eq!(get(&format!("uuid={ASSET}")).0, 404);
    assert_eq!(act(json!({"action": "add", "uuid": ASSET, "note": note})).0, 404);
    crate::store().unwrap().register_asset(ASSET).unwrap();
    let (status, added) = act(json!({"action": "add", "uuid": ASSET, "note": note}));
    assert_eq!((status, &added["known"], &added["note"]["state"]), (200, &json!(false), &json!("open")));
    assert_eq!(act(json!({"action": "add", "uuid": ASSET, "note": note})).1["known"], true);
    let (status, replied) = act(json!({"action": "answer", "uuid": ASSET, "note": "one", "answer": signed("a", "Lower now")}));
    assert_eq!((status, &replied["revision_before"]), (200, &added["revision"]));
    let close = |revision: &Value| act(json!({"action": "change", "uuid": ASSET, "note": "one", "state": "done", "revision": revision}));
    assert_eq!(close(&added["revision"]).0, 409);
    let (_, notes) = get(&format!("uuid={ASSET}"));
    assert_eq!((&notes["notes"][0]["note"]["state"], &notes["notes"][0]["places"][0]["sample"], &notes["sample_rate"]), (&json!("answered"), &json!(48), &json!(48_000)));
    assert_eq!(close(&notes["notes"][0]["revision"]).1["note"]["state"], "done");
    for wrong in [json!({"action": "remove", "uuid": ASSET}), json!({"action": "change", "uuid": ASSET, "note": "one", "state": "done"}), json!({"action": "clip", "clip": {}})] {
        assert_eq!(act(wrong.clone()).0, 400, "{wrong}");
    }
    assert_eq!(get("").0, 400);
    assert!(wbs_plugin::quiet_post(PATH, ""), "the texts and the names stay out of the log");
}
