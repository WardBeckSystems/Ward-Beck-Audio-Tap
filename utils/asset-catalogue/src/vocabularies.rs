// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The controlled vocabularies of the catalogue (WardBeckSystems/WBSps.ca-Site-building-tools#194, and the genre of #177): a
//! term is a link and a label, and the crate `wbs-controlled-vocabularies` says whether a list has it.
//!
//! - **The lists are not in this repository.** The Tap reads the classification schemes of the EBU (European Broadcasting
//!   Union) from a folder that the operator names, and `set` gives them to the catalogue. Until then, and for every term
//!   of a scheme that is not in that folder, a term is still a link and a label, and `checked` says
//!   "not checked against a list".
//! - A type, a genre or an audience (types/content_types.rs) whose link names a scheme that is here is refused when that
//!   scheme has no such term, or has it under another label. A retired term is kept: an old record has it.
//! - Our own terms are in local schemes, whose names start with `local:`. No namespace of Ward-Beck is built in.
//!
//! Why the lists are one value for the whole program: a data type checks a value without the store (`Entry::check`), on
//! any thread, and the lists are the same for every store.

use crate::error::Result;
use crate::shared::Term;
use crate::store::Store;
use serde_json::{json, Value};
use std::sync::{Arc, RwLock};
use wbs_controlled_vocabularies::{Checked, Vocabularies};

static LISTS: RwLock<Option<Arc<Vocabularies>>> = RwLock::new(None);

/// Gives the catalogue the lists to check terms against. None: no lists, as at the start.
pub fn set(vocabularies: Option<Vocabularies>) {
    *LISTS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = vocabularies.map(Arc::new);
}

/// Gives the lists that the catalogue has. None: no folder was named.
pub fn lists() -> Option<Arc<Vocabularies>> {
    LISTS.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// Says what the lists say of a term.
pub fn checked(term: &Term) -> Checked {
    let Some(link) = &term.link else { return Checked::NotChecked };
    lists().map_or(Checked::NotChecked, |lists| lists.check(link, term.label.as_deref()))
}

/// Refuses a term whose own list does not have it. `what`: "the genre".
pub(crate) fn refuse_unlisted(what: &str, term: &Term) -> std::result::Result<(), String> {
    let link = term.link.as_deref().unwrap_or_default();
    match checked(term) {
        Checked::NotInList => Err(format!("{what} {link} is not in its list")),
        Checked::OtherLabel(label) => Err(format!("{what} {link} has the label \"{label}\" in its list")),
        Checked::Listed | Checked::Retired | Checked::NotChecked => Ok(()),
    }
}

/// Gives the terms inside a value: each with the name of its field.
fn terms_in(value: &Value, field: &str, found: &mut Vec<(String, Term)>) {
    match value {
        Value::Object(fields) => {
            let term = fields.get("link").and_then(Value::as_str).filter(|_| fields.contains_key("label")).and_then(|_| serde_json::from_value::<Term>(value.clone()).ok());
            match term {
                Some(term) => found.push((field.to_string(), term)),
                None => fields.iter().for_each(|(name, inside)| terms_in(inside, name, found)),
            }
        }
        Value::Array(values) => values.iter().for_each(|inside| terms_in(inside, field, found)),
        _ => {}
    }
}

impl Store {
    /// Gives every term of the asset that has a link and a label, with what the lists say of it:
    /// `{terms: [{data_type, entry_id, field, label, link, checked}], lists}`. `lists`: whether a folder was named.
    pub fn terms_checked(&self, uuid: &str) -> Result<Value> {
        let asset = self.asset(uuid)?;
        let mut terms = Vec::new();
        for (data_type, entries) in asset["entries"].as_object().into_iter().flatten() {
            for entry in entries.as_array().into_iter().flatten() {
                let mut found = Vec::new();
                terms_in(&entry["value"], "", &mut found);
                terms.extend(found.into_iter().map(|(field, term)| json!({"data_type": data_type, "entry_id": entry["entry_id"], "field": field, "label": term.label, "link": term.link, "checked": checked(&term).in_words()})));
            }
        }
        Ok(json!({"terms": terms, "lists": lists().is_some()}))
    }
}

#[cfg(test)]
#[path = "vocabularies_tests.rs"]
mod tests;
