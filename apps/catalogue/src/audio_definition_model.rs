// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Audio Definition Model, ADM (ITU-R BS.2076), of a recording (WardBeckSystems/WBSps.ca-Site-building-tools#179, and
//! #196 steps 1 and 2): what a file says, what an operator declares of it, and the new ADM file that is made from the two.
//!
//! ```text
//! GET  /api/catalogue/adm?path=<file>   {path, uuid, revision, audio: {channel_count, sample_rate, bit_depth}, model,
//!                                       model_error, declaration, undeclared_tracks, layouts: [{pack, name, channels}]}
//! POST /api/catalogue/adm {"action": "declare", path, declaration, revision?}   keeps the declaration; the same answer
//!                         {"action": "make",    path}   makes "<name> adm.wav": {made, in_catalogue, not_in_catalogue}
//! ```
//!
//! - `model` is what the file itself has, of any maker, in a few words. `declaration` is what an operator declared here. A
//!   file with a model is only shown: a new model in the place of its own would lose what a declaration cannot say.
//! - **The recording is only read.** "make" writes a new linked file (the crate `wbs-audio-definition-model`), and the
//!   catalogue gets it with the relation `isDerivedFrom` and the same declaration.
//! - A performer is in the new file only when the declaration says that the person agreed to be named.
//! - "make" reads and writes all of the audio on the thread of the request, away from the audio.

use crate::{edit, queue, store};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use wbs_asset_catalogue::{Error, Result, Store};
use wbs_audio_definition_model::{add_to_recording, common_definitions, describe, AudioFacts, Declaration, WaveFile};
use wbs_plugin::reply::query_value;

/// The data type of the catalogue that keeps the declaration.
const DATA_TYPE: &str = "audio_definition_model";

/// The body of a POST. A wrong name or a missing value is refused with its name.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Declare { path: PathBuf, declaration: Value, revision: Option<i64> },
    Make { path: PathBuf },
}

/// A recording: its place, and what its headers say.
struct Recording {
    path: PathBuf,
    wave: WaveFile,
}

impl Recording {
    fn open(path: &Path) -> Result<Recording> {
        let path = path.canonicalize().map_err(|error| Error::NotFound(format!("{}: {error}", path.display())))?;
        // Not a pipe or a device: reading one can wait for ever.
        if !path.is_file() {
            return Err(Error::Refused(format!("{}: not a file", path.display())));
        }
        let wave = WaveFile::open(&path).map_err(Error::Refused)?;
        Ok(Recording { path, wave })
    }

    fn facts(&self) -> AudioFacts {
        let format = &self.wave.format;
        AudioFacts { channel_count: format.channel_count, sample_rate: format.sample_rate, bit_depth: format.bit_depth }
    }

    /// Gives what the model of the file says. None: the file has none.
    fn model(&self) -> std::result::Result<Option<Value>, String> {
        let Some(document) = self.wave.document()? else { return Ok(None) };
        let Some(model) = document.model() else { return Ok(None) };
        let allocation = self.wave.channel_allocation()?.unwrap_or_default();
        Ok(Some(json!(describe(model, &allocation, self.wave.format.channel_count))))
    }
}

/// Gives the declaration that an asset has, with the number of its entry. None: it has none.
fn declared(asset: &Value) -> Option<(i64, &Value)> {
    let entry = asset["entries"][DATA_TYPE].as_array()?.first()?;
    Some((entry["entry_id"].as_i64()?, &entry["value"]))
}

fn declaration_of(value: &Value) -> Result<Declaration> {
    Declaration::deserialize(value).map_err(|error| Error::Refused(format!("declaration: {error}")))
}

/// Gives all that is known of the model of a recording. It writes nothing.
fn show(recording: &Recording) -> Result<Value> {
    let store = store()?;
    let asset = store.asset_at(&recording.path)?.map(|uuid| store.asset(&uuid)).transpose()?;
    let declaration = asset.as_ref().and_then(declared).map(|(_, value)| value.clone());
    let undeclared = declaration.as_ref().map(declaration_of).transpose()?.map(|declaration| declaration.undeclared_tracks(recording.wave.format.channel_count));
    // The Cartesian layouts have the same names as the polar ones, and a console has the polar ones.
    let polar = common_definitions::loudspeaker_packs().into_iter().filter(|pack| !pack.identifier.to_string().starts_with("AP_000108"));
    let layouts: Vec<Value> = polar.map(|pack| json!({"pack": pack.identifier.to_string(), "name": pack.name, "channels": pack.channels.len()})).collect();
    let (model, model_error) = match recording.model() {
        Ok(model) => (model, None),
        Err(reason) => (None, Some(reason)),
    };
    let facts = recording.facts();
    Ok(json!({
        "path": recording.path,
        "uuid": asset.as_ref().map(|asset| &asset["uuid"]),
        "revision": asset.as_ref().map(|asset| &asset["revision"]),
        "audio": {"channel_count": facts.channel_count, "sample_rate": facts.sample_rate, "bit_depth": facts.bit_depth},
        "model": model,
        "model_error": model_error,
        "declaration": declaration,
        "undeclared_tracks": undeclared,
        "layouts": layouts,
    }))
}

/// Registers the recording and keeps the declaration of it, in the place of the one that it has.
fn declare(store: &Store, recording: &Recording, value: &Value, revision: Option<i64>) -> Result<()> {
    // The tracks have to be in this file: the catalogue checks a declaration without its recording.
    declaration_of(value)?.build(recording.facts()).map_err(Error::Refused)?;
    let asset = store.register_file(&recording.path)?;
    let uuid = asset["uuid"].as_str().unwrap_or_default();
    let by_operator = edit("operator", None, revision, None)?;
    match declared(&asset) {
        Some((entry, _)) => store.change(uuid, entry, value, &by_operator),
        None => store.add(uuid, DATA_TYPE, value, &by_operator),
    }?;
    Ok(())
}

/// Puts a new file and the declaration that it was made with into the catalogue.
fn keep(store: &Store, path: &Path, value: &Value) -> Result<()> {
    let asset = store.register_file(path)?;
    store.add(asset["uuid"].as_str().unwrap_or_default(), DATA_TYPE, value, &edit("operator", None, None, None)?)?;
    Ok(())
}

/// Makes the new ADM file of a recording from the declaration that the catalogue has.
fn make(store: &Store, recording: &Recording) -> Result<Value> {
    let asset = store.asset_at(&recording.path)?.map(|uuid| store.asset(&uuid)).transpose()?;
    let Some((_, value)) = asset.as_ref().and_then(declared) else {
        return Err(Error::Refused("nothing is declared of this recording; declare its beds and objects first".into()));
    };
    let declaration = declaration_of(value)?.without_names_not_agreed();
    let made = add_to_recording(&recording.path, &declaration).map_err(Error::Refused)?;
    // The file is made and finished: a catalogue that refuses it does not fail the request.
    let kept = keep(store, &made.path, value);
    if let Err(error) = &kept {
        wbs_log::warn("catalogue", &format!("{} is not in the catalogue: {error}", made.path.display()));
    }
    wbs_log::information("catalogue", &format!("an ADM file is made: {}", made.identifier));
    Ok(json!({"made": made, "in_catalogue": kept.is_ok(), "not_in_catalogue": kept.err().map(|error| error.to_string())}))
}

/// Answers GET /api/catalogue/adm.
pub fn read(query: &str) -> Result<Value> {
    let path = query_value(query, "path").ok_or_else(|| Error::Refused("path is the path of a recording".into()))?;
    show(&Recording::open(Path::new(&path))?)
}

/// Does POST /api/catalogue/adm.
pub fn post(fields: Map<String, Value>) -> Result<Value> {
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let store = store()?;
    let answer = match request {
        Request::Declare { path, declaration, revision } => {
            let recording = Recording::open(&path)?;
            declare(&store, &recording, &declaration, revision)?;
            show(&recording)?
        }
        Request::Make { path } => make(&store, &Recording::open(&path)?)?,
    };
    queue::wake();
    Ok(answer)
}

#[cfg(test)]
#[path = "audio_definition_model_tests.rs"]
mod tests;
#[cfg(test)]
pub use tests::check;
