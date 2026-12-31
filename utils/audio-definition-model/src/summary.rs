// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the model of a file says, in the few words that a person looks for: the programmes, and each object with its name,
//! its tracks, its layout, its language and whether it is dialogue. It only reads, also the model of another maker. What it
//! does not tell (loudness, interaction, blocks that move) stays in the file.

use crate::channel_allocation::ChannelAllocation;
use crate::check::check;
use crate::common_definitions;
use crate::document::AudioFormatExtended;
use crate::elements::{ContentKind, Object};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProgrammeSummary {
    pub name: Option<String>,
    pub language: Option<String>,
}

/// One object of the model.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SourceSummary {
    pub name: Option<String>,
    /// The tracks of the file that the `chna` (channel allocation) chunk gives to the object, from 1.
    pub tracks: Vec<u16>,
    /// The identifier of its first pack.
    pub pack: Option<String>,
    /// The name of the layout, when the pack is a common one of ITU-R BS.2094.
    pub layout: Option<&'static str>,
    pub language: Option<String>,
    pub dialogue: Option<ContentKind>,
    /// The tags of the object by their class, such as `performer` and `role`.
    pub tags: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelSummary {
    pub programmes: Vec<ProgrammeSummary>,
    pub sources: Vec<SourceSummary>,
    /// What is wrong or strange in the model.
    pub findings: Vec<String>,
}

fn source_of(model: &AudioFormatExtended, allocation: &ChannelAllocation, object: &Object) -> SourceSummary {
    let identifier = object.identifier();
    let content = model.contents().find(|content| identifier.as_ref().is_some_and(|identifier| content.object_references().contains(identifier)));
    let references = object.track_references();
    let mut tracks: Vec<u16> = allocation.entries.iter().filter(|entry| references.contains(&entry.identifier)).map(|entry| entry.track).collect();
    tracks.sort_unstable();
    let pack = object.pack_references().into_iter().next();
    SourceSummary {
        name: object.name().map(str::to_string),
        tracks,
        layout: pack.as_ref().and_then(common_definitions::pack).map(|pack| pack.name),
        pack: pack.map(|pack| pack.to_string()),
        language: content.and_then(|content| content.language()).map(str::to_string),
        dialogue: content.and_then(|content| content.dialogue()),
        tags: identifier.map(|identifier| model.tags_of(&identifier)).unwrap_or_default(),
    }
}

/// Tells what `model` and `allocation` say of a file with `channel_count` tracks.
pub fn describe(model: &AudioFormatExtended, allocation: &ChannelAllocation, channel_count: u16) -> ModelSummary {
    let programmes = model.programmes().map(|programme| ProgrammeSummary { name: programme.name().map(str::to_string), language: programme.language().map(str::to_string) });
    ModelSummary {
        programmes: programmes.collect(),
        sources: model.objects().map(|object| source_of(model, allocation, object)).collect(),
        findings: check(model, Some((allocation, channel_count))).iter().map(ToString::to_string).collect(),
    }
}
