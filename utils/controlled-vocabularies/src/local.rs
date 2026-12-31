// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Local extension schemes: terms that the EBU (European Broadcasting Union) does not have.
//!
//! Why a separate file: an extension comes from outside the program, so it is checked. EBU Tech 3293 (the EBUCore
//! metadata set) asks that an extension is documented, is in its own namespace and never takes an EBU name. So:
//!   - its name in a lookup, and in a stored value, starts with `local:`, which no EBU scheme does;
//!   - its owner declares the namespace; none is assumed, and one of the EBU is refused;
//!   - it says in words what it is for.
//!
//! The JSON (JavaScript Object Notation) form, for a file or a request:
//! ```json
//! { "name": "StudioRole", "namespace": "https://example.org/vocabularies/", "description": "Jobs the EBU does not list",
//!   "terms": [ { "identifier": "1", "labels": { "en": "Tape operator", "fr": "Opérateur de bande" } },
//!              { "identifier": "2", "labels": { "en": "Patch runner" }, "retired": true } ] }
//! ```

use crate::scheme::{local_scheme, Scheme, Term};
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;

/// What the name of every local scheme starts with.
pub const LOCAL_PREFIX: &str = "local:";

/// Why an extension is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionFault {
    /// The name is empty or has a character other than a letter, a digit, `-` and `_`.
    Name,
    /// A local scheme of this name is there already.
    NameTaken,
    /// The namespace is not an `http` or `https` address that ends in `/`.
    Namespace,
    /// The namespace is one of the EBU.
    NamespaceOfTheEbu,
    /// Nothing says what the scheme is for.
    NoDescription,
    /// A term has no identifier.
    NoIdentifier,
    /// Two terms have this identifier.
    RepeatedIdentifier(String),
    /// This term has no label, or a label with no text.
    NoLabel(String),
    /// This term has a label whose language is not a language tag such as `en` or `fr-CA`.
    Language(String),
    /// The JSON does not have the form above; the text says where.
    Form(String),
}

impl fmt::Display for ExtensionFault {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Name => write!(formatter, "the name of the scheme may have letters, digits, - and _ only"),
            Self::NameTaken => write!(formatter, "a local scheme of this name is there already"),
            Self::Namespace => write!(formatter, "the namespace must be an http or https address that ends in /"),
            Self::NamespaceOfTheEbu => write!(formatter, "the namespace belongs to the EBU"),
            Self::NoDescription => write!(formatter, "the description is empty"),
            Self::NoIdentifier => write!(formatter, "a term has no identifier"),
            Self::RepeatedIdentifier(identifier) => write!(formatter, "two terms have the identifier {identifier}"),
            Self::NoLabel(identifier) => write!(formatter, "term {identifier} has no label"),
            Self::Language(identifier) => write!(formatter, "term {identifier} has a label with no valid language"),
            Self::Form(place) => write!(formatter, "{place}"),
        }
    }
}
impl std::error::Error for ExtensionFault {}

/// A local scheme being written. `Vocabularies::add` checks it.
#[derive(Clone, Debug)]
pub struct LocalScheme {
    name: String,
    namespace: String,
    description: String,
    terms: Vec<LocalTerm>,
}

#[derive(Clone, Debug)]
struct LocalTerm {
    identifier: String,
    retired: bool,
    labels: Vec<(String, String)>,
}

impl LocalScheme {
    /// The name without `local:`, the namespace of its owner, and what it is for.
    pub fn new(name: &str, namespace: &str, description: &str) -> Self {
        Self {
            name: name.trim().to_owned(),
            namespace: namespace.trim().to_owned(),
            description: one_line(description),
            terms: Vec::new(),
        }
    }

    /// One more term, with its labels as (language, text).
    pub fn term(self, identifier: &str, labels: &[(&str, &str)]) -> Self {
        self.with_term(identifier, labels, false)
    }

    /// One more term that is no longer to be used, kept so that old records still have their label.
    pub fn retired_term(self, identifier: &str, labels: &[(&str, &str)]) -> Self {
        self.with_term(identifier, labels, true)
    }

    fn with_term(mut self, identifier: &str, labels: &[(&str, &str)], retired: bool) -> Self {
        let labels = labels.iter().map(|(language, text)| (language.trim().to_owned(), one_line(text))).collect();
        self.terms.push(LocalTerm { identifier: one_line(identifier), retired, labels });
        self
    }

    /// The scheme in a JSON text of the form at the top of this file. A key that is not in that form is refused.
    pub fn from_json(text: &str) -> Result<Self, ExtensionFault> {
        let whole: Value = serde_json::from_str(text).map_err(|fault| ExtensionFault::Form(fault.to_string()))?;
        only_keys(&whole, &["name", "namespace", "description", "terms"], "the scheme")?;
        let mut scheme =
            Self::new(text_of(&whole, "name")?, text_of(&whole, "namespace")?, text_of(&whole, "description")?);
        let terms = whole["terms"].as_array().ok_or_else(|| ExtensionFault::Form("terms must be a list".into()))?;
        for term in terms {
            only_keys(term, &["identifier", "labels", "retired"], "a term")?;
            let retired = match &term["retired"] {
                Value::Null => false,
                Value::Bool(retired) => *retired,
                _ => return Err(ExtensionFault::Form("retired must be true or false".into())),
            };
            let labels = term["labels"].as_object();
            let labels = labels.ok_or_else(|| ExtensionFault::Form("labels must be an object".into()))?;
            let labels: Option<Vec<(&str, &str)>> =
                labels.iter().map(|(language, text)| Some((language.as_str(), text.as_str()?))).collect();
            let labels = labels.ok_or_else(|| ExtensionFault::Form("a label must be text".into()))?;
            scheme = scheme.with_term(text_of(term, "identifier")?, &labels, retired);
        }
        Ok(scheme)
    }

    /// The checked scheme.
    pub(crate) fn finish(self) -> Result<Scheme, ExtensionFault> {
        let allowed = |letter: char| letter.is_ascii_alphanumeric() || letter == '-' || letter == '_';
        if self.name.is_empty() || !self.name.chars().all(allowed) {
            return Err(ExtensionFault::Name);
        }
        check_namespace(&self.namespace)?;
        if self.description.is_empty() {
            return Err(ExtensionFault::NoDescription);
        }
        let mut identifiers = std::collections::HashSet::new();
        for term in &self.terms {
            if !identifiers.insert(term.identifier.as_str()) {
                return Err(ExtensionFault::RepeatedIdentifier(term.identifier.clone()));
            }
        }
        let terms = self.terms.iter().map(LocalTerm::finish).collect::<Result<Vec<_>, _>>()?;
        let address = format!("{}{}", self.namespace, self.name);
        Ok(local_scheme(format!("{LOCAL_PREFIX}{}", self.name), address, self.description, terms))
    }
}

impl LocalTerm {
    fn finish(&self) -> Result<Term, ExtensionFault> {
        if self.identifier.is_empty() {
            return Err(ExtensionFault::NoIdentifier);
        }
        if self.labels.is_empty() || self.labels.iter().any(|(_, text)| text.is_empty()) {
            return Err(ExtensionFault::NoLabel(self.identifier.clone()));
        }
        if !self.labels.iter().all(|(language, _)| is_language_tag(language)) {
            return Err(ExtensionFault::Language(self.identifier.clone()));
        }
        let labels: Vec<String> = self.labels.iter().map(|(language, text)| format!("{language}:{text}")).collect();
        Ok(Term {
            identifier: Cow::Owned(self.identifier.clone()),
            depth: 0,
            retired: self.retired,
            deprecated_on: Cow::Borrowed(""),
            labels: Cow::Owned(labels.join("\t")),
        })
    }
}

/// An address of its owner's own: with a host, ending in `/`, and not of the EBU.
fn check_namespace(namespace: &str) -> Result<(), ExtensionFault> {
    let lower = namespace.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).ok_or(ExtensionFault::Namespace)?;
    let (authority, _) = rest.split_once('/').ok_or(ExtensionFault::Namespace)?;
    let forbidden = |letter: char| letter.is_whitespace() || letter.is_control() || "#?@\\".contains(letter);
    if authority.is_empty() || !rest.ends_with('/') || rest.contains(forbidden) {
        return Err(ExtensionFault::Namespace);
    }
    let host = authority.split(':').next().unwrap_or(authority).trim_end_matches('.');
    if host == "ebu.ch" || host.ends_with(".ebu.ch") {
        return Err(ExtensionFault::NamespaceOfTheEbu);
    }
    Ok(())
}

/// Letters, then groups of letters and digits after `-`, each of 1 to 8: the form of a language tag, not its meaning.
fn is_language_tag(language: &str) -> bool {
    let group = |part: &str| (1..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric());
    let first = language.split('-').next().unwrap_or("");
    first.len() >= 2 && first.bytes().all(|byte| byte.is_ascii_alphabetic()) && language.split('-').all(group)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of<'a>(value: &'a Value, key: &str) -> Result<&'a str, ExtensionFault> {
    value[key].as_str().ok_or_else(|| ExtensionFault::Form(format!("{key} must be text")))
}

/// Why: a misspelt key would be dropped in silence, and the owner would not know.
fn only_keys(value: &Value, known: &[&str], place: &str) -> Result<(), ExtensionFault> {
    let object = value.as_object().ok_or_else(|| ExtensionFault::Form(format!("{place} must be an object")))?;
    match object.keys().find(|key| !known.contains(&key.as_str())) {
        Some(key) => Err(ExtensionFault::Form(format!("{place} has the unknown key {key}"))),
        None => Ok(()),
    }
}
