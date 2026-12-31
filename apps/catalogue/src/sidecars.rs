// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The requests about the sidecars of archived recordings (WardBeckSystems/WBSps.ca-Site-building-tools#163). The work is in
//! utils/asset-catalogue, sidecar.rs and sidecar_import.rs; the rules are in docs/METADATA-IN-FILES.md.

use crate::{edit, Privileged};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use wbs_asset_catalogue::{Choice, Error, Result, SidecarImport, Source, Store};

/// The recordings that one request fills, when it does not say it.
const LIMIT: usize = 100;

/// The import of one sidecar.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    path: PathBuf,
    sidecar_sha256: String,
    #[serde(default)]
    choices: BTreeMap<String, Choice>,
    revision: Option<i64>,
    privileged: Option<Privileged>,
}

/// The import of every sidecar in a folder, where the catalogue has nothing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    folder: PathBuf,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    privileged: Option<Privileged>,
}

/// Gives the source of every value that comes from a sidecar.
fn source() -> Option<Source> {
    Some(Source { reference: Some("EBUCore sidecar".into()), ..Source::of("import") })
}

impl Import {
    pub fn run(self, store: &Store) -> Result<Value> {
        let edit = edit("import", source(), self.revision, self.privileged)?;
        store.import_sidecar(SidecarImport { path: &self.path, sidecar_sha256: &self.sidecar_sha256, choices: &self.choices }, &edit)
    }
}

impl Fill {
    pub fn run(self, store: &Store) -> Result<Value> {
        store.fill_from_sidecars(&self.folder, self.offset, self.limit.unwrap_or(LIMIT), &edit("import", source(), None, self.privileged)?)
    }
}

/// Switches the sidecars of a folder on, with an export profile, or off, with null.
pub fn set_folder(store: &Store, folder: &Path, profile: &Value) -> Result<()> {
    match profile {
        Value::Null => store.set_sidecar_folder(folder, None),
        Value::String(profile) => store.set_sidecar_folder(folder, Some(profile)),
        _ => Err(Error::Refused("profile is the name of an export profile, or null".into())),
    }
}
