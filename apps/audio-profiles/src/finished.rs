// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the host does with a recording that is finished, beside its measurement (docs/PAM-DESIGN.md, section 8): the asset
//! catalogue registers it, and the proxies queue its peak files, its picture and its listening proxy
//! (WardBeckSystems/WBSps.ca-Site-building-tools#144 and #147).
//!
//! Why here: the looks of this plugin are the one place of the host that learns that SPROCKETS or IMPORT closed a file (keeper.rs).
//! Each part is asked through its route. A part that does not run is left out; one that fails now is asked again at the next look.
//! A recording is told when no take is recorded and the computer is not busy, as a measurement.

use crate::queue::Recording;
use serde_json::{json, Value};
use wbs_plugin::Reply;

/// The routes of the two parts.
const CATALOGUE: &str = "/api/catalogue/unregistered";
const PROXIES: &str = "/api/proxies";

/// How the telling of one recording ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Told {
    /// Every part has it, or refused it for good.
    Done,
    /// A part could not answer now.
    Later,
}

/// What one part said.
#[derive(Debug, PartialEq)]
enum Said {
    Taken,
    /// The part does not run in this Tap.
    Absent,
    /// It will not take this file, with the reason.
    Refused(String),
    /// It could not answer, with the reason.
    Failed(String),
}

/// Reads the answer of a route. 202: the proxies have the recording in their queue.
fn read(answer: Option<wbs_plugin::RouteResult>) -> Said {
    match answer {
        None => Said::Absent,
        Some(Err(reason)) => Said::Failed(reason),
        Some(Ok(Reply::Json(200 | 202, _))) => Said::Taken,
        Some(Ok(Reply::Json(status, body))) => {
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let reason = body["error"].as_str().or_else(|| body["reason"].as_str()).map_or_else(|| format!("status {status}"), String::from);
            if status >= 500 { Said::Failed(reason) } else { Said::Refused(reason) }
        }
        Some(Ok(_)) => Said::Failed("the answer has another form".into()),
    }
}

fn ask(route: &str, recording: &Recording) -> Said {
    read(wbs_plugin::route_post(route, &json!({"path": recording.path}).to_string()))
}

/// Tells the catalogue and the proxies of one finished recording.
pub(crate) fn tell(recording: &Recording) -> Told {
    let name = recording.asset.map_or_else(|| recording.path.display().to_string(), |asset| asset.to_string());
    match ask(CATALOGUE, recording) {
        Said::Taken | Said::Absent => {}
        // A file in the quarantine of IMPORT, or one that is damaged: no asset, and so no proxies.
        Said::Refused(reason) => {
            wbs_log::information("audio-profiles", &format!("{name} is finished and not registered in the catalogue: {reason}"));
            return Told::Done;
        }
        Said::Failed(reason) => {
            wbs_log::warn("audio-profiles", &format!("{name} is finished, and the catalogue could not register it now: {reason}"));
            return Told::Later;
        }
    }
    // The entry of the asset ledger for a recording that was registered when it closed belongs here
    // (WardBeckSystems/WBSps.ca-Site-building-tools#154): `wbs_asset_ledger::Ledger::record` with `Event::Sealed`, the UUID (Universally Unique Identifier) of
    // `recording.asset`, `recording.audio_sha256` and `place_of(&recording.path)`.
    match ask(PROXIES, recording) {
        Said::Taken | Said::Absent => Told::Done,
        Said::Refused(reason) => {
            wbs_log::information("audio-profiles", &format!("{name} is finished and gets no proxies: {reason}"));
            Told::Done
        }
        Said::Failed(reason) => {
            wbs_log::warn("audio-profiles", &format!("{name} is finished, and the proxies could not take it now: {reason}"));
            Told::Later
        }
    }
}

/// Tells the catalogue that the profile of the audio of `asset` is stored, so that it keeps the loudness
/// (WardBeckSystems/WBSps.ca-Site-building-tools#180). The catalogue reads the stored profile itself. An asset that the
/// catalogue does not have, or a catalogue that does not run: nothing is lost, because the profile stays stored and
/// `{"action": "measure"}` of this plugin tells it again.
pub(crate) fn tell_measured(asset: uuid::Uuid) {
    match read(wbs_plugin::route_post("/api/catalogue", &json!({"action": "measured", "uuid": asset}).to_string())) {
        Said::Taken | Said::Absent => {}
        Said::Refused(reason) | Said::Failed(reason) => wbs_log::information("audio-profiles", &format!("{asset} is measured, and the catalogue did not keep its loudness: {reason}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_plugin::json_reply;

    #[test]
    fn the_answers_of_a_part() {
        let with = |status: u16, body: Value| Some(Ok(Reply::Json(status, body.to_string().into_bytes())));
        assert_eq!(read(None), Said::Absent);
        assert_eq!(read(Some(Ok(json_reply(&json!({"uuid": "x"}))))), Said::Taken);
        assert_eq!(read(with(202, json!({"state": "waiting"}))), Said::Taken);
        assert_eq!(read(with(400, json!({"error": "it is in the quarantine of IMPORT"}))), Said::Refused("it is in the quarantine of IMPORT".into()));
        assert_eq!(read(with(409, json!({"reason": "the recording is not finished"}))), Said::Refused("the recording is not finished".into()));
        assert_eq!(read(with(404, json!({}))), Said::Refused("status 404".into()));
        assert_eq!(read(with(503, json!({"error": "the disk refuses"}))), Said::Failed("the disk refuses".into()));
        assert_eq!(read(Some(Err("no answer".into()))), Said::Failed("no answer".into()));
    }
}
