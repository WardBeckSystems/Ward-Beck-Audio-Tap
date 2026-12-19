// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The two lists of the X/Y: the destinations (the MXL receivers that the IS-04 rack found, by room) and the sources
//! (the video flows of every MXL domain on this machine, fabric mirrors included), and the audio twin of each.
//!
//! Why a file of its own: the lists are made from what other plugins answer (/api/is04, /api/mxl). This file only
//! turns those answers into the lists, so the tests feed it JSON; lib.rs asks the plugins.
//!
//! - A destination is a receiver on `urn:x-nmos:transport:mxl`. Its room is its device's label (SPOG's Destinations
//!   tree: rooms → monitors), its name the receiver's label. Its kind is the receiver's format (video, audio, data).
//! - A source is a flow whose `media_type` is `video/*` (the only ones offered: the X/Y is a video router).
//! - Follow: the audio twin of a video receiver is the audio receiver of the same device whose label is the video's
//!   with "video" made "audio" ("MV In 3 Video" → "MV In 3 Audio"), else the only audio receiver of that device. The
//!   audio twin of a video flow is found the same way in its domain. No twin: the take routes video only and says so.

use serde_json::Value;
use std::collections::HashMap;

/// One destination: an MXL receiver. Why: the destination ring, TAKE and the salvos use it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dest {
    pub id: String,
    pub label: String,
    /// the device's label: the room
    pub room: String,
    pub device: String,
    /// "video", "audio", "data" … (the tail of the receiver's format; "" until read)
    pub kind: String,
    /// the device's IS-05 Connection API
    pub conn: String,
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
    /// Tells if it is an audio flow. Why: follow looks for one.
    pub fn audio(&self) -> bool {
        self.media_type.starts_with("audio/")
    }
}

/// Gives the last part of an NMOS urn (`urn:x-nmos:format:video` → video). Why: formats and transports compare short.
pub fn tail(s: &str) -> &str {
    s.rsplit(':').next().unwrap_or(s)
}

/// Gives every flow of every domain in a GET /api/mxl answer (`domains: {key: {id, label, flows: [...]}}`).
///
/// Why: the sources are the flows on this machine, in every domain (a fabric mirror is a domain too). A flow's own
/// `domain_id` wins over its domain's id.
pub fn sources_from_mxl(mx: &Value) -> Vec<Source> {
    let mut out = Vec::new();
    let Some(domains) = mx["domains"].as_object() else { return out };
    for (key, d) in domains {
        let did = d["id"].as_str().unwrap_or(key);
        for f in d["flows"].as_array().into_iter().flatten() {
            let Some(id) = f["flow_id"].as_str().or(f["id"].as_str()).filter(|s| !s.is_empty()) else { continue };
            out.push(Source {
                flow_id: id.to_string(),
                domain_id: f["domain_id"].as_str().filter(|s| !s.is_empty()).unwrap_or(did).to_string(),
                label: f["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(id).to_string(),
                media_type: f["media_type"].as_str().unwrap_or("").to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then(a.flow_id.cmp(&b.flow_id)));
    out.dedup_by(|a, b| a.flow_id == b.flow_id);
    out
}

/// Gives the destinations from the IS-04 rack's receiver rows (`id, label, conn, device, transport`), the formats read
/// so far (receiver id → format tail) and the device labels (device id → label). Only MXL receivers with a Connection
/// API; sorted by room, then name.
///
/// Why: the destination ring steps through rooms and their monitors.
pub fn dests_from(rows: &[Value], formats: &HashMap<String, String>, devices: &HashMap<String, String>) -> Vec<Dest> {
    let mut out: Vec<Dest> = rows
        .iter()
        .filter(|r| tail(r["transport"].as_str().unwrap_or("")) == "mxl")
        .filter_map(|r| {
            let id = r["id"].as_str().filter(|s| !s.is_empty())?.to_string();
            let conn = r["conn"].as_str().filter(|s| !s.is_empty())?.to_string();
            let device = r["device"].as_str().unwrap_or("").to_string();
            Some(Dest {
                label: r["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(&id).to_string(),
                room: devices.get(&device).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| "MXL".into()),
                kind: formats.get(&id).cloned().unwrap_or_default(),
                id,
                device,
                conn,
            })
        })
        .collect();
    out.sort_by(|a, b| (a.room.to_lowercase(), a.label.to_lowercase(), &a.id).cmp(&(b.room.to_lowercase(), b.label.to_lowercase(), &b.id)));
    out
}

/// Gives the label with each "video" (any case) made "audio", keeping the case of the first letter. Why: follow.
pub fn audio_label(label: &str) -> String {
    let low = label.to_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while let Some(p) = low[i..].find("video") {
        let at = i + p;
        out.push_str(&label[i..at]);
        let word = &label[at..at + 5];
        out.push_str(if word == "VIDEO" { "AUDIO" } else if word.starts_with('V') { "Audio" } else { "audio" });
        i = at + 5;
    }
    out.push_str(&label[i..]);
    out
}

/// Gives the audio receiver that follows video receiver `v` (same device; the twin label, else the only one).
pub fn audio_twin_rx<'a>(dests: &'a [Dest], v: &Dest) -> Option<&'a Dest> {
    let same: Vec<&Dest> = dests.iter().filter(|d| d.device == v.device && d.kind == "audio" && d.id != v.id).collect();
    let want = audio_label(&v.label).to_lowercase();
    same.iter().find(|d| d.label.to_lowercase() == want).copied().or(if same.len() == 1 { Some(same[0]) } else { None })
}

/// Gives the audio flow that follows video flow `v` (same domain; the twin label, else the only one).
pub fn audio_twin_flow<'a>(sources: &'a [Source], v: &Source) -> Option<&'a Source> {
    let same: Vec<&Source> = sources.iter().filter(|s| s.domain_id == v.domain_id && s.audio()).collect();
    let want = audio_label(&v.label).to_lowercase();
    same.iter().find(|s| s.label.to_lowercase() == want).copied().or(if same.len() == 1 { Some(same[0]) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Only video and audio flows of every domain are sources, each once, the flow's domain first.
    #[test]
    fn sources_from_every_domain() {
        let mx = json!({"domain_id": "a", "domains": {
            "a": {"id": "a", "flows": [{"flow_id": "v1", "label": "CAM 1 Video", "media_type": "video/v210"}, {"flow_id": "a1", "label": "CAM 1 Audio", "media_type": "audio/float32"}]},
            "Mirror B": {"id": "mirror-b", "flows": [{"flow_id": "v2", "label": "B Video", "media_type": "video/v210", "domain_id": "b-real"}]},
        }});
        let s = sources_from_mxl(&mx);
        assert_eq!(s.len(), 3);
        let v2 = s.iter().find(|x| x.flow_id == "v2").unwrap();
        assert_eq!(v2.domain_id, "b-real");
        assert_eq!(s.iter().filter(|x| x.video()).count(), 2);
        let v1 = s.iter().find(|x| x.flow_id == "v1").unwrap();
        assert_eq!(audio_twin_flow(&s, v1).unwrap().flow_id, "a1");
        assert!(audio_twin_flow(&s, v2).is_none());
    }

    /// Only MXL receivers with a Connection API, by room; the audio twin by label.
    #[test]
    fn dests_by_room_and_follow() {
        let rows = vec![
            json!({"id": "r1", "label": "MV In 1 Video", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r2", "label": "MV In 1 Audio", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r3", "label": "MV In 2 Audio", "conn": "http://mv/x", "device": "d1", "transport": "mxl"}),
            json!({"id": "r4", "label": "RTP rx", "conn": "http://x", "device": "d2", "transport": "rtp"}),
            json!({"id": "r5", "label": "no conn", "conn": "", "device": "d2", "transport": "mxl"}),
            json!({"id": "r6", "label": "Monitor 1", "conn": "http://dl/x", "device": "d3", "transport": "urn:x-nmos:transport:mxl"}),
        ];
        let formats: HashMap<String, String> = [("r1", "video"), ("r2", "audio"), ("r3", "audio"), ("r6", "video")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let devices: HashMap<String, String> = [("d1", "MV1 multiviewer"), ("d3", "Control Room")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let d = dests_from(&rows, &formats, &devices);
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["r6", "r2", "r1", "r3"]);
        assert_eq!(d[0].room, "Control Room");
        let v = d.iter().find(|x| x.id == "r1").unwrap();
        assert_eq!(audio_twin_rx(&d, v).unwrap().id, "r2");
        assert!(audio_twin_rx(&d, &d[0]).is_none());
    }

    #[test]
    fn audio_labels() {
        assert_eq!(audio_label("MV In 3 Video"), "MV In 3 Audio");
        assert_eq!(audio_label("CAM 1 VIDEO"), "CAM 1 AUDIO");
        assert_eq!(audio_label("cam-video-2"), "cam-audio-2");
        assert_eq!(audio_label("Programme"), "Programme");
    }
}
