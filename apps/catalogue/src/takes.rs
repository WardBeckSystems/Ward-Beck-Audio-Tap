// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The search for takes, and the picker of sound categories (WardBeckSystems/WBSps.ca-Site-building-tools#151). The work is in
//! utils/asset-catalogue, take_search.rs and sound_categories.rs.
//!
//! ```text
//! GET  /api/catalogue/takes?words=…&category=…&tempo=…&key=…&code=…&first_day=…&last_day=…
//!      {count, takes: [{uuid, grade, title, reasons: [{part, grade, text, data_type, entry_id, confidence}],
//!      audition: {uuid, first_sample, last_sample, sample_rate, is_part}}]}; every part that is given has to fit, the best
//!      take is first; &tempo_tolerance=<percent> &date_kind= &limit= &offset=
//! GET  /api/catalogue/categories                 {list, top}: which list was imported, or null, and its top categories
//! GET  /api/catalogue/categories?category=… | ?words=…   {categories: [{code, name, …, value}]}; `value` is ready for "add"
//!                                                to the data type subjects; &language= &limit=
//! POST /api/catalogue/categories {"list": "<the text of _categorylist.csv>", "version"?} | {"remove": true}
//! ```

use crate::{file, number, store};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use wbs_asset_catalogue::sound_categories::CategoryList;
use wbs_asset_catalogue::take_search::TakeQuery;
use wbs_asset_catalogue::{Error, Result};
use wbs_plugin::reply::query_value;

/// The names in a question. Why: a wrong name would be a part of the question that is silently left out.
const NAMES: [&str; 11] = ["words", "category", "tempo", "tempo_tolerance", "key", "code", "first_day", "last_day", "date_kind", "limit", "offset"];
/// The categories in one answer of the picker.
const CATEGORIES: u32 = 100;

/// Gives a number with a fraction from the query.
fn fraction(query: &str, name: &str) -> Result<Option<f64>> {
    query_value(query, name).map(|text| text.trim().parse().map_err(|_| Error::Refused(format!("{name} is a number")))).transpose()
}

/// Answers GET /api/catalogue/takes.
pub fn read(query: &str) -> Result<Value> {
    if let Some(name) = query.split('&').filter_map(|part| part.split('=').next()).find(|name| !name.is_empty() && !NAMES.contains(name)) {
        return Err(Error::Refused(format!("{name:?} is not a part of a search: {}", NAMES.join(", "))));
    }
    // An empty field of a form is a part that is not asked for.
    let text = |name: &str| query_value(query, name).filter(|text| !text.trim().is_empty());
    let question = TakeQuery {
        words: text("words"),
        category: text("category"),
        tempo: text("tempo").and_then(|_| fraction(query, "tempo").transpose()).transpose()?,
        tempo_tolerance: text("tempo_tolerance").and_then(|_| fraction(query, "tempo_tolerance").transpose()).transpose()?,
        key: text("key"),
        code: text("code"),
        first_day: text("first_day"),
        last_day: text("last_day"),
        date_kind: text("date_kind"),
        limit: number(query, "limit", 0)?,
        offset: number(query, "offset", 0)?,
    };
    Ok(json!(store()?.find_takes(&question)?))
}

// ── the picker ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// The list that was imported, read from its file at the first question.
static LIST: Mutex<Option<Arc<CategoryList>>> = Mutex::new(None);

/// Gives the path of the list, beside the database.
fn list_file() -> PathBuf {
    file().with_file_name("sound-categories.json")
}

/// Gives the list. None: nobody imported one.
fn list() -> Result<Option<Arc<CategoryList>>> {
    let mut kept = LIST.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.is_none() && list_file().exists() {
        let fail = |reason: String| Error::Storage(format!("{}: {reason}", list_file().display()));
        let text = std::fs::read_to_string(list_file()).map_err(|error| fail(error.to_string()))?;
        *kept = Some(Arc::new(serde_json::from_str(&text).map_err(|error| fail(error.to_string()))?));
    }
    Ok(kept.clone())
}

/// Forgets the list that was read, as a new start does.
#[cfg(test)]
pub(crate) fn forget() {
    *LIST.lock().unwrap() = None;
}

/// Tells what the list is.
fn about(list: &CategoryList) -> Value {
    json!({"system": list.system, "version": list.version, "source": list.source, "count": list.categories.len(), "languages": list.languages()})
}

/// Answers GET /api/catalogue/categories.
pub fn categories(query: &str) -> Result<Value> {
    let Some(list) = list()? else {
        return Ok(json!({"list": null, "top": [], "categories": [], "help": "download UCS (Universal Category System) from https://universalcategorysystem.com/ and import its file Soundminer/_categorylist.csv"}));
    };
    let language = query_value(query, "language").unwrap_or_else(|| "en".into());
    let (category, words) = (query_value(query, "category"), query_value(query, "words"));
    if category.is_none() && words.is_none() {
        return Ok(json!({"list": about(&list), "top": list.top(&language)}));
    }
    Ok(json!({"categories": list.pick(category.as_deref(), words.as_deref(), &language, number(query, "limit", CATEGORIES)? as usize)}))
}

/// The body of a POST of the picker.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    list: Option<String>,
    version: Option<String>,
    #[serde(default)]
    remove: bool,
}

/// Does POST /api/catalogue/categories. The categories that takes have already stay as they are.
pub fn change_categories(fields: Map<String, Value>) -> Result<Value> {
    let change: Change = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    let path = list_file();
    let fail = |error: std::io::Error| Error::Storage(format!("{}: {error}", path.display()));
    match (change.list, change.remove) {
        (Some(text), false) => {
            let list = CategoryList::read(&text, change.version.as_deref()).map_err(Error::Refused)?;
            let answer = about(&list);
            let mut kept = LIST.lock().unwrap_or_else(PoisonError::into_inner);
            // Beside the old one and then in its place: a full disk leaves the old list.
            let new = path.with_extension("json.new");
            std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|()| std::fs::write(&new, json!(list).to_string())).and_then(|()| std::fs::rename(&new, &path)).map_err(fail)?;
            *kept = Some(Arc::new(list));
            wbs_log::information("catalogue", &format!("sound categories imported: {}", answer["count"]));
            Ok(json!({"list": answer}))
        }
        (None, true) => {
            let mut kept = LIST.lock().unwrap_or_else(PoisonError::into_inner);
            if path.exists() {
                std::fs::remove_file(&path).map_err(fail)?;
            }
            *kept = None;
            Ok(json!({"list": null}))
        }
        _ => Err(Error::Refused("list is the text of the file _categorylist.csv, or remove is true".into())),
    }
}
