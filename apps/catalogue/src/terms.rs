// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The controlled vocabularies of the catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#194, and the genre of #177): the
//! picker of terms, and what the lists say of the terms that an asset has. The work is in utils/controlled-vocabularies and in
//! utils/asset-catalogue, vocabularies.rs.
//!
//! ```text
//! GET /api/catalogue/terms                      {lists, folder, local_folder, schemes: [{name, address, terms, version_date,
//!                                               licence_note, local}], remarks: [{file, text}], help}
//! GET /api/catalogue/terms?scheme=…             {terms: [{scheme, identifier, label, language, link, retired, depth, value}]}: the
//!                                               terms of one scheme in its order; &search=words: the best label first, in every
//!                                               scheme when none is named; &language= (English when absent) &retired=1 &limit= (200, at most 1000)
//! GET /api/catalogue/terms?link=…&label=…       {checked, label}: what the lists say of a link and a label
//! GET /api/catalogue/terms?uuid=…               {lists, terms: [{data_type, entry_id, field, label, link, checked}]}: every term of
//!                                               the asset
//! ```
//!
//! - **The lists of the EBU (European Broadcasting Union) are not in the program.** The Tap reads the classification schemes
//!   from the folder that `WBS_EBU_SCHEMES` names: the folder `metadata/cs` of a clone of <https://github.com/ebu/ebu_cs>. With
//!   no folder a term is still a link and a label, and `checked` is "not checked against a list".
//! - Our own terms are in the files `*.json` of the folder that `WBS_LOCAL_SCHEMES` names (the form is in
//!   utils/controlled-vocabularies/src/local.rs). Their schemes are always named `local:<name>`.
//! - `value` of a picked term is ready as the `term` of a genre: `{"label", "link"}`.
//! - The folders are read once, at the start, on a thread of their own. Nothing is fetched.

use crate::number;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wbs_asset_catalogue::vocabularies;
use wbs_asset_catalogue::{Error, Result};
use wbs_controlled_vocabularies::{Found, LocalScheme, Search, Vocabularies};
use wbs_plugin::reply::query_value;

/// The settings: the folder of the scheme files of the EBU, and the folder of our own schemes.
const EBU_SCHEMES: &str = "WBS_EBU_SCHEMES";
const LOCAL_SCHEMES: &str = "WBS_LOCAL_SCHEMES";
/// The most terms in one answer, and how many when the request does not say.
const MOST_TERMS: u32 = 1000;
const TERMS: u32 = 200;
/// The largest file of a local scheme, in bytes.
const LARGEST_LOCAL_SCHEME: u64 = 4 * 1024 * 1024;
const HELP: &str = "get the folder metadata/cs of https://github.com/ebu/ebu_cs and start the Tap with WBS_EBU_SCHEMES=<that folder>; until then a term is a link and a label that nobody compared with a list";

/// Adds the local schemes of a folder. A file that is refused is told in the log, and the others are read.
fn add_local(vocabularies: &mut Vocabularies, folder: &Path) {
    let Ok(listed) = std::fs::read_dir(folder) else {
        wbs_log::warn("catalogue", &format!("{LOCAL_SCHEMES}: {} cannot be read", folder.display()));
        return;
    };
    let mut files: Vec<PathBuf> = listed.filter_map(|entry| Some(entry.ok()?.path())).filter(|path| path.extension().is_some_and(|extension| extension == "json")).collect();
    files.sort_unstable();
    for file in files {
        let small = file.metadata().is_ok_and(|facts| facts.len() <= LARGEST_LOCAL_SCHEME);
        let text = Some(&file).filter(|_| small).and_then(|file| std::fs::read_to_string(file).ok()).ok_or_else(|| "it cannot be read, or is too large".to_string());
        let added = text.and_then(|text| LocalScheme::from_json(&text).and_then(|scheme| vocabularies.add(scheme)).map_err(|fault| fault.to_string()));
        if let Err(reason) = added {
            wbs_log::warn("catalogue", &format!("the local scheme {} is not used: {reason}", file.display()));
        }
    }
}

/// Reads the two folders and gives the lists to the catalogue. None for both: no lists.
pub(crate) fn load_from(ebu: Option<&Path>, local: Option<&Path>) {
    if ebu.is_none() && local.is_none() {
        vocabularies::set(None);
        return;
    }
    let mut lists = match ebu.map(Vocabularies::from_folder) {
        Some(Ok(lists)) => lists,
        Some(Err(reason)) => {
            wbs_log::warn("catalogue", &format!("{EBU_SCHEMES}: {reason}"));
            Vocabularies::new()
        }
        None => Vocabularies::new(),
    };
    if let Some(folder) = local {
        add_local(&mut lists, folder);
    }
    wbs_log::information("catalogue", &format!("{} classification schemes with {} terms are read", lists.schemes().count(), lists.schemes().map(|scheme| scheme.terms().len()).sum::<usize>()));
    vocabularies::set(Some(lists));
}

/// Reads the folders that the settings name. The thread of the plugin calls it once.
pub(crate) fn run() {
    let folder = |setting: &str| std::env::var_os(setting).filter(|folder| !folder.is_empty()).map(PathBuf::from);
    load_from(folder(EBU_SCHEMES).as_deref(), folder(LOCAL_SCHEMES).as_deref());
}

fn term(found: &Found, language: &str) -> Value {
    let label = found.label(language);
    json!({
        "scheme": found.scheme.name(), "identifier": found.term.identifier(), "label": label.text, "language": label.language, "link": found.link(),
        "retired": found.term.is_retired(), "depth": found.term.depth(), "value": {"label": label.text, "link": found.link()},
    })
}

/// Gives which lists the Tap has.
fn about(lists: Option<&Vocabularies>) -> Value {
    let schemes: Vec<Value> = lists.into_iter().flat_map(Vocabularies::schemes).map(|scheme| json!({"name": scheme.name(), "address": scheme.address(), "terms": scheme.terms().len(), "version_date": scheme.version_date(), "licence_note": scheme.licence_note(), "local": scheme.is_local()})).collect();
    let remarks: Vec<Value> = lists.into_iter().flat_map(Vocabularies::remarks).map(|remark| json!({"file": remark.file, "text": remark.text})).collect();
    let has_folder = lists.is_some_and(|lists| lists.folder().is_some());
    json!({"lists": lists.is_some(), "folder": lists.and_then(Vocabularies::folder), "local_folder": std::env::var_os(LOCAL_SCHEMES).map(PathBuf::from), "schemes": schemes, "remarks": remarks, "help": (!has_folder).then_some(HELP)})
}

/// Gives the terms of a scheme, or those that a search finds.
fn pick(lists: &Vocabularies, query: &str) -> Result<Value> {
    let asked = |key: &str| query_value(query, key);
    let language = asked("language").unwrap_or_else(|| "en".into());
    let with_retired = asked("retired").is_some_and(|retired| retired == "1");
    let limit = number(query, "limit", TERMS)?.min(MOST_TERMS) as usize;
    let scheme = asked("scheme").map(|name| lists.scheme(&name).ok_or_else(|| Error::NotFound(format!("no scheme {name}")))).transpose()?;
    let found: Vec<Found> = match (asked("search"), scheme) {
        (Some(words), scheme) => {
            let search = Search::new(&words).limit(limit);
            let search = scheme.map_or(search.clone(), |scheme| search.in_scheme(scheme.name()));
            lists.search(&if with_retired { search.with_retired() } else { search })
        }
        (None, Some(scheme)) => scheme.terms().iter().filter(|term| with_retired || !term.is_retired()).take(limit).map(|term| Found { scheme, term }).collect(),
        (None, None) => Vec::new(),
    };
    Ok(json!({"terms": found.iter().map(|found| term(found, &language)).collect::<Vec<_>>()}))
}

/// Answers GET /api/catalogue/terms.
pub fn read(query: &str) -> Result<Value> {
    let asked = |key: &str| query_value(query, key);
    let lists = vocabularies::lists();
    if let Some(uuid) = asked("uuid") {
        return crate::store()?.terms_checked(&uuid);
    }
    if let Some(link) = asked("link") {
        let label = asked("label");
        let checked = lists.as_deref().map_or(wbs_controlled_vocabularies::Checked::NotChecked, |lists| lists.check(&link, label.as_deref()));
        let listed = lists.as_deref().and_then(|lists| lists.resolve(&link)).map(|found| found.label(&asked("language").unwrap_or_else(|| "en".into())).text.to_string());
        return Ok(json!({"checked": checked.in_words(), "label": listed}));
    }
    if asked("scheme").is_none() && asked("search").is_none() {
        return Ok(about(lists.as_deref()));
    }
    match lists.as_deref() {
        Some(lists) => pick(lists, query),
        None => Ok(json!({"terms": [], "help": HELP})),
    }
}

#[cfg(test)]
#[path = "terms_tests.rs"]
mod tests;
#[cfg(test)]
pub use tests::check;
