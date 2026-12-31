// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The two lists of the X/Y: the destinations (the MXL (Media eXchange Layer) receivers that the IS-04 rack found, by room) and the sources
//! (the video flows of every MXL domain on this machine, fabric mirrors included), and the audio twin of each.
//!
//! Why a file of its own: the lists are made from what other plugins answer (/api/is04, /api/mxl). This file only
//! turns those answers into the lists, so the tests feed it JSON (JavaScript Object Notation); lib.rs asks the plugins.
//!
//! - A destination is a receiver on `urn:x-nmos:transport:mxl`. Its room is its device's label (SPOG (Like.audio SPOG)'s Destinations
//!   tree: rooms → monitors), its name the receiver's label. Its kind is the receiver's format (video, audio, data).
//! - A source is a flow whose `media_type` is `video/*` (the only ones offered: the X/Y is a video router).
//! - Follow: the audio twin of a video receiver is the audio receiver of the same device whose label is the video's
//!   with "video" made "audio" ("MV In 3 Video" → "MV In 3 Audio"), else the only audio receiver of that device. The
//!   audio twin of a video flow is found the same way in its domain. No twin: the take routes video only and says so.

use serde_json::Value;
use std::collections::HashMap;

/// One destination: an MXL receiver. Why: the destination ring, TAKE and the salvos use it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Destination {
    pub id: String,
    pub label: String,
    /// the device's label: the room
    pub room: String,
    pub device: String,
    /// "video", "audio", "data" … (the tail of the receiver's format; "" until read)
    pub kind: String,
    /// the device's IS-05 Connection API (Application Programming Interface)
    pub connection: String,
}

/// One source: an MXL flow. Why: the source keys, the pool manager and follow use it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub flow_id: String,
    pub domain_id: String,
    pub label: String,
    pub media_type: String,
}

impl Source {
    /// Tells if it is a video flow. Why: only video flows are offered.
    pub fn video(&self) -> bool {
        self.media_type.starts_with("video/")
    }
    /// Tells if it is an ancillary data flow (SMPTE (Society of Motion Picture and Television Engineers) ST 291), whose
    /// media type begins with `video/` too. Why: it goes to a data receiver, with no audio twin.
    pub fn ancillary(&self) -> bool {
        self.media_type == "video/smpte291"
    }
    /// Tells if it is an audio flow. Why: follow looks for one.
    pub fn audio(&self) -> bool {
        self.media_type.starts_with("audio/")
    }
}

/// Gives the last part of an NMOS (Networked Media Open Specifications) urn (`urn:x-nmos:format:video` → video). Why: formats and transports compare short.
pub fn tail(urn: &str) -> &str {
    urn.rsplit(':').next().unwrap_or(urn)
}

/// Gives every flow of every domain in a GET /api/mxl answer (`domains: {key: {id, label, flows: [...]}}`).
///
/// Why: the sources are the flows on this machine, in every domain (a fabric mirror is a domain too). A flow's own
/// `domain_id` wins over its domain's id.
pub fn sources_from_mxl(answer: &Value) -> Vec<Source> {
    let mut out = Vec::new();
    let Some(domains) = answer["domains"].as_object() else { return out };
    for (key, domain) in domains {
        let did = domain["id"].as_str().unwrap_or(key);
        for flow in domain["flows"].as_array().into_iter().flatten() {
            let Some(id) = flow["flow_id"].as_str().or(flow["id"].as_str()).filter(|text| !text.is_empty()) else { continue };
            out.push(Source {
                flow_id: id.to_string(),
                domain_id: flow["domain_id"].as_str().filter(|text| !text.is_empty()).unwrap_or(did).to_string(),
                label: flow["label"].as_str().filter(|text| !text.is_empty()).unwrap_or(id).to_string(),
                media_type: flow["media_type"].as_str().unwrap_or("").to_string(),
            });
        }
    }
    out.sort_by(|first, second| first.label.to_lowercase().cmp(&second.label.to_lowercase()).then(first.flow_id.cmp(&second.flow_id)));
    out.dedup_by(|first, second| first.flow_id == second.flow_id);
    out
}

/// Gives the destinations from the IS-04 rack's receiver rows (`id, label, conn, device, transport`), the formats read
/// so far (receiver id → format tail) and the device labels (device id → label). Only MXL receivers with a Connection
/// API; sorted by room, then name.
///
/// Why: the destination ring steps through rooms and their monitors.
pub fn destinations_from(rows: &[Value], formats: &HashMap<String, String>, devices: &HashMap<String, String>) -> Vec<Destination> {
    let mut out: Vec<Destination> = rows
        .iter()
        .filter(|row| tail(row["transport"].as_str().unwrap_or("")) == "mxl")
        .filter_map(|row| {
            let id = row["id"].as_str().filter(|text| !text.is_empty())?.to_string();
            let connection = row["conn"].as_str().filter(|text| !text.is_empty())?.to_string();
            let device = row["device"].as_str().unwrap_or("").to_string();
            Some(Destination {
                label: row["label"].as_str().filter(|text| !text.is_empty()).unwrap_or(&id).to_string(),
                room: devices.get(&device).cloned().filter(|text| !text.is_empty()).unwrap_or_else(|| "MXL".into()),
                kind: formats.get(&id).cloned().unwrap_or_default(),
                id,
                device,
                connection,
            })
        })
        .collect();
    out.sort_by(|first, second| (first.room.to_lowercase(), first.label.to_lowercase(), &first.id).cmp(&(second.room.to_lowercase(), second.label.to_lowercase(), &second.id)));
    out
}

/// Gives the label with each "video" (any case) made "audio", keeping the case of the first letter. Why: follow.
pub fn audio_label(label: &str) -> String {
    // ASCII (American Standard Code for Information Interchange) letters only: the places in `low` are places in `label`.
    // Full lower case changes the length of some letters, and then the label was cut inside a letter.
    let low = label.to_ascii_lowercase();
    let mut out = String::new();
    let mut read_from = 0;
    while let Some(offset) = low[read_from..].find("video") {
        let at = read_from + offset;
        out.push_str(&label[read_from..at]);
        let word = &label[at..at + 5];
        out.push_str(if word == "VIDEO" { "AUDIO" } else if word.starts_with('V') { "Audio" } else { "audio" });
        read_from = at + 5;
    }
    out.push_str(&label[read_from..]);
    out
}

/// Gives the audio receiver that follows video receiver `v` (same device; the twin label, else the only one).
pub fn audio_twin_receiver<'a>(destinations: &'a [Destination], video_entry: &Destination) -> Option<&'a Destination> {
    let same: Vec<&Destination> = destinations.iter().filter(|candidate| candidate.device == video_entry.device && candidate.kind == "audio" && candidate.id != video_entry.id).collect();
    let want = audio_label(&video_entry.label).to_lowercase();
    same.iter().find(|entry| entry.label.to_lowercase() == want).copied().or(if same.len() == 1 { Some(same[0]) } else { None })
}

/// Gives the audio flow that follows video flow `v` (same domain; the twin label, else the only one).
pub fn audio_twin_flow<'a>(sources: &'a [Source], video_source: &Source) -> Option<&'a Source> {
    let same: Vec<&Source> = sources.iter().filter(|entry| entry.domain_id == video_source.domain_id && entry.audio()).collect();
    let want = audio_label(&video_source.label).to_lowercase();
    same.iter().find(|entry| entry.label.to_lowercase() == want).copied().or(if same.len() == 1 { Some(same[0]) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A label with letters that get longer or shorter in lower case.
    #[test]
    fn a_label_in_any_language_follows() {
        assert_eq!(audio_label("\u{130}\u{130} Video \u{e9}"), "\u{130}\u{130} Audio \u{e9}");
        assert_eq!(audio_label("\u{212a}VIDEO\u{e9}"), "\u{212a}AUDIO\u{e9}");
    }

    /// Only video and audio flows of every domain are sources, each once, the flow's domain first.
    #[test]
    fn sources_from_every_domain() {
        let answer = json!({"domain_id": "a", "domains": {
            "a": {"id": "a", "flows": [{"flow_id": "v1", "label": "CAM 1 Video", "media_type": "video/v210"}, {"flow_id": "a1", "label": "CAM 1 Audio", "media_type": "audio/float32"}]},
            "Mirror B": {"id": "mirror-b", "flows": [{"flow_id": "v2", "label": "B Video", "media_type": "video/v210", "domain_id": "b-real"}]},
        }});
        let found = sources_from_mxl(&answer);
        assert_eq!(found.len(), 3);
        let second_video = found.iter().find(|source| source.flow_id == "v2").unwrap();
        assert_eq!(second_video.domain_id, "b-real");
        assert_eq!(found.iter().filter(|source| source.video()).count(), 2);
        let first_video = found.iter().find(|source| source.flow_id == "v1").unwrap();
        assert_eq!(audio_twin_flow(&found, first_video).unwrap().flow_id, "a1");
        assert!(audio_twin_flow(&found, second_video).is_none());
    }

    /// Only MXL receivers with a Connection API, by room; the audio twin by label.
    #[test]
    fn destinations_by_room_and_follow() {
        let rows = vec![
            json!({"id": "r1", "label": "MV In 1 Video", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r2", "label": "MV In 1 Audio", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r3", "label": "MV In 2 Audio", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r4", "label": "RTP rx", "conn": "http://x", "device": "d2", "transport": "rtp"}),
            json!({"id": "r5", "label": "no conn", "conn": "", "device": "d2", "transport": "mxl"}),
            json!({"id": "r6", "label": "Monitor 1", "conn": "http://dl/x", "device": "d3", "transport": "urn:x-nmos:transport:mxl"}),
        ];
        let formats: HashMap<String, String> = [("r1", "video"), ("r2", "audio"), ("r3", "audio"), ("r6", "video")].iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
        let devices: HashMap<String, String> = [("d1", "MV1 multiviewer"), ("d3", "Control Room")].iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
        let listed = destinations_from(&rows, &formats, &devices);
        assert_eq!(listed.iter().map(|source| source.id.as_str()).collect::<Vec<_>>(), ["r6", "r2", "r1", "r3"]);
        assert_eq!(listed[0].room, "Control Room");
        let video_receiver = listed.iter().find(|source| source.id == "r1").unwrap();
        assert_eq!(audio_twin_receiver(&listed, video_receiver).unwrap().id, "r2");
        assert!(audio_twin_receiver(&listed, &listed[0]).is_none());
    }

    #[test]
    fn audio_labels() {
        assert_eq!(audio_label("MV In 3 Video"), "MV In 3 Audio");
        assert_eq!(audio_label("CAM 1 VIDEO"), "CAM 1 AUDIO");
        assert_eq!(audio_label("cam-video-2"), "cam-audio-2");
        assert_eq!(audio_label("Programme"), "Programme");
    }
}
