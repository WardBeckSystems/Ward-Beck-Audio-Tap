// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The delivery profiles: what a package has to be, as data in `delivery-profiles.json`.
//!
//! What a profile leaves out, its documents do not say: the file then keeps what its source has, and the manifest tells it.

use serde::{Deserialize, Serialize};
use std::path::Path;
use wbs_audio_profile::{Layout, Target, Targets};

/// The profiles that come with the crate.
const DELIVERED: &str = include_str!("../delivery-profiles.json");
/// The depth that the renderer of the clips writes.
const BIT_DEPTH: u16 = 24;
/// The parts that a file name can have.
const NAME_PARTS: [&str; 3] = ["{title}", "{role}", "{layout}"];

/// A value, and the document that it comes from. A value that no document has says that it is a choice.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cited<Value> {
    pub value: Value,
    pub document: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// A WAVE file with a bext chunk (EBU (European Broadcasting Union) Tech 3285), under 4 gigabytes.
    BroadcastWave,
}

/// Whether a file has an ADM (Audio Definition Model).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioModelRule {
    Never,
    /// A file has one when the request declares it.
    WhenDeclared,
    Required,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryProfile {
    pub name: String,
    /// The owner compared the values with the documents, or with the receiver, and agrees.
    pub confirmed_by_owner: bool,
    pub container: Cited<Container>,
    /// None: the documents say nothing. No rate is ever converted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<Cited<u32>>,
    pub bit_depth: Cited<u16>,
    /// The layouts that a file may have, by the names of wbs-audio-profile. None: the documents say nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layouts: Option<Cited<Vec<String>>>,
    /// The name of a loudness target: one of this file, or one of wbs-audio-profile.
    pub loudness: Cited<String>,
    pub loudness_in_header: Cited<bool>,
    pub audio_model: Cited<AudioModelRule>,
    /// `{title}`, `{role}` and `{layout}` are filled in. The ending comes from the container.
    pub file_name: Cited<String>,
    /// The data types of the catalogue that go into the metadata document.
    pub metadata: Cited<Vec<String>>,
    /// What a receiver may ask for and the documents do not say.
    pub not_in_the_documents: Vec<String>,
}

/// A list of profiles, with loudness targets of its own when it needs them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryProfiles {
    pub profiles: Vec<DeliveryProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<Target>,
}

impl DeliveryProfiles {
    /// The profiles that come with the crate.
    pub fn delivered() -> DeliveryProfiles {
        DeliveryProfiles::parse(DELIVERED).expect("delivery-profiles.json is tested")
    }

    /// Reads the profiles in the file at `path`.
    pub fn read(path: &Path) -> Result<DeliveryProfiles, String> {
        let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        DeliveryProfiles::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub(crate) fn parse(text: &str) -> Result<DeliveryProfiles, String> {
        let profiles: DeliveryProfiles = serde_json::from_str(text).map_err(|error| error.to_string())?;
        for (place, profile) in profiles.profiles.iter().enumerate() {
            if profiles.profiles[..place].iter().any(|other| other.name == profile.name) {
                return Err(format!("two profiles are named {}", profile.name));
            }
            profile.check().and_then(|()| profiles.target(profile).map(|_| ())).map_err(|why| format!("{}: {why}", profile.name))?;
        }
        Ok(profiles)
    }

    pub fn named(&self, name: &str) -> Result<&DeliveryProfile, String> {
        self.profiles.iter().find(|profile| profile.name == name).ok_or_else(|| {
            let names: Vec<&str> = self.profiles.iter().map(|profile| profile.name.as_str()).collect();
            format!("no delivery profile {name}: there are {}", names.join(", "))
        })
    }

    /// Gives the loudness target of `profile`.
    pub fn target(&self, profile: &DeliveryProfile) -> Result<Target, String> {
        let own = self.targets.iter().find(|target| target.name == profile.loudness.value);
        own.cloned().map_or_else(|| Targets::delivered().named(&profile.loudness.value), Ok)
    }
}

impl DeliveryProfile {
    /// Refuses what this program cannot do, and what may never be done. Why here: a wrong word in an edited file must not look
    /// like a rule that is kept.
    fn check(&self) -> Result<(), String> {
        if self.bit_depth.value != BIT_DEPTH {
            return Err(format!("bit_depth is {BIT_DEPTH}: this program writes no other"));
        }
        for name in self.layouts.iter().flat_map(|layouts| &layouts.value) {
            layout_named(name)?;
        }
        if let Some(data_type) = self.metadata.value.iter().find(|data_type| data_type.contains("rights")) {
            return Err(format!("metadata: {data_type} never goes into a package"));
        }
        if self.metadata.value.is_empty() {
            return Err("metadata: name at least one data type; a request without metadata_of has no document".into());
        }
        self.check_file_name()?;
        let documents = [Some(&self.container.document), Some(&self.bit_depth.document), self.sample_rate.as_ref().map(|value| &value.document), self.layouts.as_ref().map(|value| &value.document), Some(&self.loudness.document), Some(&self.loudness_in_header.document), Some(&self.audio_model.document), Some(&self.file_name.document), Some(&self.metadata.document)];
        if documents.into_iter().flatten().any(|document| document.trim().is_empty()) { Err("each value names its document, or says that it is a choice".into()) } else { Ok(()) }
    }

    fn check_file_name(&self) -> Result<(), String> {
        let rest = NAME_PARTS.iter().fold(self.file_name.value.clone(), |name, part| name.replace(part, ""));
        if rest.contains(['{', '}', '/', '\\']) || !self.file_name.value.contains("{role}") {
            return Err(format!("file_name has {{role}}, and no other parts than {}", NAME_PARTS.join(", ")));
        }
        Ok(())
    }

    /// Gives the name of a file, safe on every disk.
    pub(crate) fn file_name_of(&self, title: &str, role: &str, layout: &str) -> String {
        // One pass, so that a title with `{role}` in it stays a title.
        let mut name = String::new();
        let mut rest = self.file_name.value.as_str();
        while let Some(start) = rest.find('{') {
            let end = rest[start..].find('}').map_or(rest.len(), |length| start + length + 1);
            name.push_str(&rest[..start]);
            name.push_str(match &rest[start..end] { "{title}" => title, "{role}" => role, _ => layout });
            rest = &rest[end..];
        }
        name.push_str(rest);
        wbs_ingest::safe_name(&format!("{name}.wav"))
    }
}

/// Gives the layout `name`. Separate tracks are refused: they have no programme, and nothing would say what each one is.
pub(crate) fn layout_named(name: &str) -> Result<Layout, String> {
    match Layout::named(name)? {
        Layout::Separate => Err("separate tracks are no layout of a delivery: deliver each as a mono file".into()),
        layout => Ok(layout),
    }
}
