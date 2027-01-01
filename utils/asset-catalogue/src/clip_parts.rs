// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A virtual clip as parts (WardBeckSystems/WBSps.ca-Site-building-tools#191: "A virtual clip exports as a part with start and
//! duration").
//!
//! A virtual clip is a record of `utils/virtual-clips` (#160): pieces of recordings, each from a first to a last sample. Each
//! piece becomes a part (types/parts.rs) of the recording that it is cut from: the start and the duration in samples of that
//! recording, the name of the clip, the type `virtual clip`, and the UUID (Universally Unique Identifier) of the clip. So the
//! EBUCore document of a recording says which of its ranges are used, and in which clip.
//!
//! Nothing of the clip is kept but that: its gains, fades and gaps stay in its record.

use crate::types::parts::Part;
use crate::{Edit, Entry, Error, Result, Store};
use serde_json::{json, Value};
use wbs_virtual_clips::{Clip, Piece, SourceKind};

/// The type of a part that is a piece of a virtual clip.
pub const TYPE_LABEL: &str = "virtual clip";

/// Gives the part that one piece is, as a value of the data type `parts`.
fn part_of(clip: &Clip, piece: &Piece) -> Value {
    let duration = piece.last_sample.saturating_sub(piece.first_sample).saturating_add(1);
    let mut part = json!({
        "position": {"sample": piece.first_sample, "sample_rate": piece.source.sample_rate, "duration_samples": duration},
        "type": {"label": TYPE_LABEL},
        "clip": clip.uuid,
    });
    if let Some(name) = &clip.name {
        part["name"] = json!(name);
    }
    part
}

impl Store {
    /// Keeps each piece of a virtual clip as a part of its recording. `record`: the written record of the clip.
    ///
    /// Gives `{clip, parts: [{asset, entry_id, position, known}], not_kept: [reason]}`. `known`: the recording had this part
    /// already, and nothing was added. Not kept, with the reason: a piece of a recording that the catalogue does not have, and a
    /// piece that is another clip, because its record is not here.
    pub fn keep_clip_as_parts(&self, record: &Value, edit: &Edit) -> Result<Value> {
        let clip = Clip::read(&record.to_string()).map_err(|refusal| Error::Refused(refusal.to_string()))?;
        let (mut parts, mut not_kept) = (Vec::new(), Vec::new());
        for (place, piece) in clip.pieces.iter().enumerate() {
            let number = place + 1;
            if piece.source.kind == SourceKind::Clip {
                not_kept.push(format!("piece {number}: it is the virtual clip {}, whose record is not here", piece.source.uuid));
                continue;
            }
            let asset = piece.source.uuid.to_string();
            let part = part_of(&clip, piece);
            let known = match self.asset(&asset) {
                Ok(known) => known,
                Err(Error::NotFound(_)) => {
                    not_kept.push(format!("piece {number}: the catalogue does not have the recording {asset}"));
                    continue;
                }
                Err(error) => return Err(error),
            };
            let entry_of = |asset: &Value| asset["entries"][Part::NAME].as_array().into_iter().flatten().find(|entry| entry["value"] == part).map(|entry| entry["entry_id"].clone());
            let (entry, is_known) = match entry_of(&known) {
                Some(entry) => (Some(entry), true),
                None => (entry_of(&self.add(&asset, Part::NAME, &part, edit)?), false),
            };
            parts.push(json!({"asset": asset, "entry_id": entry, "position": part["position"], "known": is_known}));
        }
        Ok(json!({"clip": clip.uuid, "parts": parts, "not_kept": not_kept}))
    }
}

#[cfg(test)]
#[path = "clip_parts_tests.rs"]
mod tests;
