// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loudness that this Tap measured goes into the catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#180: "Read values
//! from existing audio profiles").
//!
//! `apps/audio-profiles` measures each finished recording and stores a profile by the checksum of the audio. When one is
//! stored, it posts `{"action": "measured", "uuid"}` here. The request carries no reading: the catalogue reads the stored
//! profile itself, so no caller can give an asset a loudness that nobody measured, and the technical tier stays closed to an
//! edit by hand. `Store::set_loudness` refuses a profile of other audio.

use serde_json::{json, Value};
use std::path::Path;
use wbs_asset_catalogue::{Error, Result, Store};

/// Keeps the loudness of the stored profile of the audio of `uuid`, in the place of an older measurement. `profiles`: the
/// folder of the stored profiles. Gives the asset after it.
pub(crate) fn keep(store: &Store, profiles: &Path, uuid: &str) -> Result<Value> {
    let asset = store.asset(uuid)?;
    let Some(audio_sha256) = asset["audio_sha256"].as_str() else {
        return Err(Error::Refused("loudness: the asset has no checksum of its audio, so no stored profile is known to be of it".into()));
    };
    let profile = wbs_audio_profile::read_profile(profiles, audio_sha256).map_err(|reason| Error::Refused(format!("loudness: {reason}")))?;
    let Some(profile) = profile else { return Err(Error::NotFound(format!("loudness: no profile of the audio of {uuid} is stored"))) };
    store.set_loudness(uuid, &json!(profile))
}
