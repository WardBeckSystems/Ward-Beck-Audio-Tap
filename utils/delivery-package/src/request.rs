// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a person asks for: the profile, the title and the files.
//!
//! ```json
//! {"profile": "EBU R 128 exchange", "title": "Harbour at night", "files": [
//!    {"role": "mix", "layout": "stereo", "asset": "0195d3a0-0000-7000-8000-0000000000aa"},
//!    {"role": "music and effects", "layout": "stereo", "kind": "stem", "clip": {"schema": "wbs-virtual-clip/1", …}}],
//!  "clips": [], "metadata_of": "0195d3a0-0000-7000-8000-0000000000aa", "accept_warnings": false, "names_agreed": false}
//! ```

use crate::profile::{layout_named, AudioModelRule, DeliveryProfile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;
use wbs_audio_definition_model::Declaration;
use wbs_virtual_clips::Clip;

/// The most files of one package, and the most characters of a title or a role.
const MOST_FILES: usize = 100;
const LONGEST_WORDS: usize = 120;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// A whole programme: it is judged against the loudness target.
    #[default]
    Programme,
    /// A part of a programme, such as music and effects. Its loudness is measured and told, and not judged: the targets are for
    /// a programme.
    Stem,
}

/// One file of the package. It is a whole recording (`asset`) or a virtual clip (`clip`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRequest {
    /// What the file is in the delivery, such as `mix`. It is in the file name.
    pub role: String,
    #[serde(default)]
    pub kind: FileKind,
    /// What the channels are: `mono`, `stereo`, `5.1` … It is always declared, never taken from the number of tracks.
    pub layout: String,
    #[serde(default)]
    pub asset: Option<Uuid>,
    /// The written record of a virtual clip.
    #[serde(default)]
    pub clip: Option<Value>,
    /// What the ADM (Audio Definition Model) of the file says.
    #[serde(default)]
    pub audio_model: Option<Declaration>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryRequest {
    pub profile: String,
    pub title: String,
    pub files: Vec<FileRequest>,
    /// The clips that are inside the clips of the files.
    #[serde(default)]
    pub clips: Vec<Value>,
    /// The asset whose metadata goes along, as an EBUCore document. None: no document.
    #[serde(default)]
    pub metadata_of: Option<Uuid>,
    /// Takes a loudness that is outside the target and inside the tolerance of its document.
    #[serde(default)]
    pub accept_warnings: bool,
    /// The people who are named in the audio models agreed to that.
    #[serde(default)]
    pub names_agreed: bool,
}

fn check_words(what: &str, words: &str) -> Result<(), String> {
    if words.trim().is_empty() || words.chars().count() > LONGEST_WORDS || words.chars().any(char::is_control) {
        return Err(format!("{what} is a text of 1 … {LONGEST_WORDS} characters on one line"));
    }
    Ok(())
}

/// Reads the record of a clip from a request.
pub(crate) fn read_clip(record: &Value) -> Result<Clip, String> {
    Clip::read(&record.to_string()).map_err(|refusal| refusal.to_string())
}

impl FileRequest {
    fn check(&self, profile: &DeliveryProfile, names_agreed: bool) -> Result<(), String> {
        check_words("role", &self.role)?;
        layout_named(&self.layout)?;
        if let Some(layouts) = profile.layouts.as_ref().filter(|layouts| !layouts.value.contains(&self.layout)) {
            return Err(format!("the profile takes the layouts {}, not {}", layouts.value.join(", "), self.layout));
        }
        if self.asset.is_some() == self.clip.is_some() {
            return Err("a file has an asset or a clip, one of them".into());
        }
        match (profile.audio_model.value, &self.audio_model) {
            (AudioModelRule::Never, Some(_)) => Err("the profile takes no audio model".into()),
            (AudioModelRule::Required, None) => Err("the profile needs an audio model, and none is declared".into()),
            (_, Some(model)) if !names_agreed && model.sources.iter().any(|source| source.performer.is_some()) => Err("the audio model names a performer: names_agreed says that each of them agreed to be named".into()),
            _ => Ok(()),
        }
    }
}

impl DeliveryRequest {
    /// Checks what can be checked without the recordings. Gives the name of each file.
    pub fn check(&self, profile: &DeliveryProfile) -> Result<Vec<String>, String> {
        check_words("title", &self.title)?;
        if self.files.is_empty() || self.files.len() > MOST_FILES {
            return Err(format!("a package has 1 … {MOST_FILES} files"));
        }
        // Else a mix that is called a stem would leave without a judgement.
        if !self.files.iter().any(|file| file.kind == FileKind::Programme) {
            return Err("at least one file is a programme, so that the loudness is judged".into());
        }
        let (mut names, mut taken) = (Vec::new(), BTreeSet::new());
        for file in &self.files {
            file.check(profile, self.names_agreed).map_err(|why| format!("{}: {why}", file.role))?;
            let name = profile.file_name_of(self.title.trim(), file.role.trim(), &file.layout);
            // Some disks take `Mix` and `mix` for the same name.
            if !taken.insert(name.to_lowercase()) {
                return Err(format!("two files would be named {name}: give each a role of its own"));
            }
            names.push(name);
        }
        Ok(names)
    }
}
