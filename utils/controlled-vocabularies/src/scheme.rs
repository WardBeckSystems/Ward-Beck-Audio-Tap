// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A scheme, its terms and their labels.
//!
//! Why a separate file: this is the form of the data, for a scheme of the EBU (European Broadcasting Union), which
//! folder.rs reads from its file, and for a local one, which local.rs checks.

use std::borrow::Cow;

/// The folder where the EBU publishes the scheme files.
pub(crate) const EBU_ADDRESS: &str = "https://www.ebu.ch/metadata/cs/";

/// One label: its text, and its language when the publisher gave one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label<'a> {
    pub language: Option<&'a str>,
    pub text: &'a str,
}

/// How a label was chosen, in the order in which they are tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelChoice {
    /// The language that was asked for.
    Asked,
    /// The same language without its region or script: `fr` for `fr-CA`.
    SameLanguage,
    /// English.
    English,
    /// A label with no stated language.
    NoLanguage,
    /// The first label there is.
    First,
}

/// A chosen label, and how it was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Labelled<'a> {
    pub text: &'a str,
    pub language: Option<&'a str>,
    pub choice: LabelChoice,
}

/// One term of a scheme.
#[derive(Clone, Debug)]
pub struct Term {
    pub(crate) identifier: Cow<'static, str>,
    pub(crate) depth: usize,
    pub(crate) retired: bool,
    pub(crate) deprecated_on: Cow<'static, str>,
    /// Each label as `language:text`, a tab between two labels. Never empty.
    pub(crate) labels: Cow<'static, str>,
}

impl Term {
    pub fn identifier(&self) -> &str {
        &self.identifier
    }

    /// 0 for a term at the top of its scheme, 1 for a term below it, and so on.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// True when the publisher marked the term as no longer valid. A term with no mark is not retired.
    pub fn is_retired(&self) -> bool {
        self.retired
    }

    /// The deprecation date as published, when there is one. Upstream also dates a few terms that it still marks valid.
    pub fn deprecated_on(&self) -> Option<&str> {
        Some(self.deprecated_on.as_ref()).filter(|date| !date.is_empty())
    }

    /// Every label, in the publisher's order. One language can have several (`G` and `General`).
    pub fn labels(&self) -> impl Iterator<Item = Label<'_>> {
        self.labels.split('\t').filter_map(|label| {
            let (language, text) = label.split_once(':')?;
            Some(Label { language: Some(language).filter(|language| !language.is_empty()), text })
        })
    }

    /// The label in the language, else the first that is there of: the language without its region, English, a label
    /// with no stated language, the first label. `Labelled::choice` says which, so a face can show that it fell back.
    pub fn label(&self, language: &str) -> Labelled<'_> {
        let asked = language.trim();
        let general = asked.split(['-', '_']).next().unwrap_or(asked);
        let written_in = |wanted: &str| {
            self.labels().find(|label| label.language.is_some_and(|language| language.eq_ignore_ascii_case(wanted)))
        };
        let tries = [
            (written_in(asked), LabelChoice::Asked),
            (written_in(general), LabelChoice::SameLanguage),
            (written_in("en"), LabelChoice::English),
            (self.labels().find(|label| label.language.is_none()), LabelChoice::NoLanguage),
            (self.labels().next(), LabelChoice::First),
        ];
        tries
            .into_iter()
            .find_map(|(label, choice)| label.map(|label| Labelled { text: label.text, language: label.language, choice }))
            .unwrap_or(Labelled { text: &self.identifier, language: None, choice: LabelChoice::First })
    }
}

/// One classification scheme.
#[derive(Clone, Debug)]
pub struct Scheme {
    pub(crate) name: Cow<'static, str>,
    pub(crate) address: Cow<'static, str>,
    pub(crate) resource_name: Cow<'static, str>,
    pub(crate) version_date: Cow<'static, str>,
    pub(crate) licence_note: Cow<'static, str>,
    pub(crate) description: Cow<'static, str>,
    pub(crate) local: bool,
    pub(crate) terms: Vec<Term>,
    /// The places in `terms`, in the order of their identifiers.
    by_identifier: Vec<usize>,
}

impl Scheme {
    /// Put the places in order. Why: a lookup is then a binary search, with nothing copied.
    pub(crate) fn index(&mut self) {
        self.by_identifier = (0..self.terms.len()).collect();
        // a stable sort: terms that share an identifier keep the publisher's order
        self.by_identifier.sort_by(|left, right| self.terms[*left].identifier.cmp(&self.terms[*right].identifier));
    }

    /// The name to store beside a term identifier: `ContentGenreCS`, or `local:StudioRole`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where the scheme is published. For a local scheme, the namespace and the name that its owner declared.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The date of the version, as published. A local scheme has none.
    pub fn version_date(&self) -> Option<&str> {
        Some(self.version_date.as_ref()).filter(|date| !date.is_empty())
    }

    /// The Creative Commons licence that a remark in the EBU's own file names, such as `by-nc-sa/3.0`, when there is one.
    pub fn licence_note(&self) -> Option<&str> {
        Some(self.licence_note.as_ref()).filter(|note| !note.is_empty())
    }

    /// What a local scheme is for, in its owner's words. An EBU scheme has none here.
    pub fn description(&self) -> Option<&str> {
        Some(self.description.as_ref()).filter(|text| !text.is_empty())
    }

    /// True for a local extension scheme, false for one of the EBU.
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// Every term in the publisher's order: each before its own narrower terms.
    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    /// Every term with this identifier. Upstream gave some identifiers to two different terms.
    pub fn terms_with_identifier(&self, identifier: &str) -> impl Iterator<Item = &Term> {
        let identifier = identifier.trim();
        let start = self.by_identifier.partition_point(|place| self.terms[*place].identifier.as_ref() < identifier);
        let end = self.by_identifier.partition_point(|place| self.terms[*place].identifier.as_ref() <= identifier);
        self.by_identifier[start..end].iter().map(|place| &self.terms[*place])
    }

    /// The first term with this identifier that is not retired, else the first.
    pub fn term(&self, identifier: &str) -> Option<&Term> {
        let mut all = self.terms_with_identifier(identifier);
        let first = all.next()?;
        if !first.retired {
            return Some(first);
        }
        all.find(|term| !term.retired).or(Some(first))
    }

    /// The link of a term of this scheme.
    pub fn link(&self, term: &Term) -> String {
        format!("{}#{}", self.address, encode_fragment(&term.identifier))
    }

    /// Whether a name, a file name, an address or a uniform resource name means this scheme.
    pub(crate) fn is_called(&self, name: &str) -> bool {
        let name = name.trim();
        let without_transport = |address: &str| address.split_once("://").map(|(_, rest)| rest.to_owned());
        name.eq_ignore_ascii_case(&self.name)
            || (!self.resource_name.is_empty() && name.eq_ignore_ascii_case(&self.resource_name))
            || name == self.address
            || (!self.local && self.address.strip_prefix(EBU_ADDRESS) == Some(name))
            || (name.contains("://") && without_transport(name) == without_transport(&self.address))
    }
}

/// The identifier as the part of a link after `#`: a character that may not stand there is written as `%` and its
/// value in hexadecimal.
fn encode_fragment(identifier: &str) -> String {
    let mut encoded = String::with_capacity(identifier.len());
    for byte in identifier.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:@!$&'()*+,;=?".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The reverse of `encode_fragment`; nothing for a broken `%` or for bytes that are not text.
pub(crate) fn decode_fragment(fragment: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(fragment.len());
    let mut rest = fragment.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let high = char::from(rest.next()?).to_digit(16)?;
        let low = char::from(rest.next()?).to_digit(16)?;
        decoded.push((high * 16 + low) as u8);
    }
    String::from_utf8(decoded).ok()
}

/// A scheme of the EBU from what its file says. `file_name` is `ebu_<name>.xml`; nothing when it is not.
pub(crate) fn ebu_scheme(file_name: &str, resource_name: String, version_date: String, licence_note: String, terms: Vec<Term>) -> Option<Scheme> {
    let name = file_name.strip_prefix("ebu_")?.strip_suffix(".xml")?;
    let mut scheme = Scheme {
        name: Cow::Owned(name.to_owned()),
        address: Cow::Owned(format!("{EBU_ADDRESS}{file_name}")),
        resource_name: Cow::Owned(resource_name),
        version_date: Cow::Owned(version_date),
        licence_note: Cow::Owned(licence_note),
        description: Cow::Borrowed(""),
        local: false,
        terms,
        by_identifier: Vec::new(),
    };
    scheme.index();
    Some(scheme)
}

/// A term from its parts. `labels`: each as `language:text`, the language empty when the publisher gave none.
pub(crate) fn term_of(identifier: String, depth: usize, retired: bool, deprecated_on: String, labels: &[String]) -> Term {
    Term { identifier: Cow::Owned(identifier), depth, retired, deprecated_on: Cow::Owned(deprecated_on), labels: Cow::Owned(labels.join("\t")) }
}

/// A local scheme from its parts. Why here: only this file knows the order of the places.
pub(crate) fn local_scheme(name: String, address: String, description: String, terms: Vec<Term>) -> Scheme {
    let mut scheme = Scheme {
        name: Cow::Owned(name),
        address: Cow::Owned(address),
        resource_name: Cow::Borrowed(""),
        version_date: Cow::Borrowed(""),
        licence_note: Cow::Borrowed(""),
        description: Cow::Owned(description),
        local: true,
        terms,
        by_identifier: Vec::new(),
    };
    scheme.index();
    scheme
}
