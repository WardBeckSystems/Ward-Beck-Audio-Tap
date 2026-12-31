// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Controlled vocabularies: the classification schemes of the EBU (European Broadcasting Union), and local ones.
//!
//! A value such as a genre, a role or a language is a term: a link and a label (the `typeLink` and the `typeLabel` of
//! EBUCore, the metadata set of the EBU). This crate says whether the term is in its scheme, gives its label in a
//! language, and gives its link.
//!
//! **The lists of the EBU are not in the program and not in this repository.** `Vocabularies::from_folder` reads the
//! scheme files from a folder that the operator names (folder.rs says why). With no folder, `Vocabularies::new()` knows
//! only the local schemes that are added to it, and `check` answers `Checked::NotChecked` for every other term: it is
//! still a link and a label, and nobody compared it with a list.
//!
//! ```
//! use wbs_controlled_vocabularies::{Checked, LocalScheme, Vocabularies};
//! let mut vocabularies = Vocabularies::new();
//! let roles = LocalScheme::new("StudioRole", "https://example.org/vocabularies/", "Jobs the EBU does not list");
//! vocabularies.add(roles.term("1", &[("en", "Tape operator")])).unwrap();
//! let found = vocabularies.lookup("local:StudioRole", "1").unwrap();
//! assert_eq!(found.label("en").text, "Tape operator");
//! assert_eq!(found.link(), "https://example.org/vocabularies/StudioRole#1");
//! assert_eq!(vocabularies.check(&found.link(), Some("Tape operator")), Checked::Listed);
//! assert_eq!(vocabularies.check("https://www.ebu.ch/metadata/cs/ebu_ContentGenreCS.xml#3.1.1", Some("News")), Checked::NotChecked);
//! ```
//!
//! Nothing is fetched. Reading a folder reads every file of it once, so do that outside the audio thread.
//!
//! Files: lib.rs (the lookups), folder.rs (the scheme files of the EBU, from a folder), scheme.rs (a scheme, its terms
//! and labels), local.rs (local extension schemes), search.rs (the search of labels).

mod folder;
mod local;
mod scheme;
mod search;

pub use folder::Remark;
pub use local::{ExtensionFault, LocalScheme, LOCAL_PREFIX};
pub use scheme::{Label, LabelChoice, Labelled, Scheme, Term};
pub use search::Search;

use std::path::{Path, PathBuf};

/// Why a lookup found nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unknown {
    /// No scheme has this name.
    Scheme,
    /// The scheme is there, and the term is not in it.
    Term,
}

/// The verdict on a stored value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validity {
    /// The term is in the scheme.
    Current,
    /// The term is in the scheme, and its publisher has retired it: keep it on an old record, do not offer it for a new one.
    Retired,
    UnknownScheme,
    UnknownTerm,
}

/// What a list says of a term that is a link and a label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The term is in its scheme, and the label is one of its labels (or none was given).
    Listed,
    /// The same, and its publisher has retired the term.
    Retired,
    /// The term is in its scheme under another label: this one, in English when there is one.
    OtherLabel(String),
    /// The scheme is here, and it has no such term.
    NotInList,
    /// No scheme that is here has this address: nobody compared the term with a list.
    NotChecked,
}

impl Checked {
    /// The verdict in words, for an answer to a person.
    pub fn in_words(&self) -> &'static str {
        match self {
            Checked::Listed => "in its list",
            Checked::Retired => "in its list, and retired there",
            Checked::OtherLabel(_) => "in its list under another label",
            Checked::NotInList => "not in its list",
            Checked::NotChecked => "not checked against a list",
        }
    }
}

/// A term with the scheme that holds it.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    pub scheme: &'a Scheme,
    pub term: &'a Term,
}

impl<'a> Found<'a> {
    /// The label in the language, or the fallback that `Labelled::choice` states. See `Term::label`.
    pub fn label(&self, language: &str) -> Labelled<'a> {
        self.term.label(language)
    }

    /// The link of the term: the address of the scheme, `#`, the identifier.
    pub fn link(&self) -> String {
        self.scheme.link(self.term)
    }

    /// True for a term of a local extension scheme.
    pub fn is_local(&self) -> bool {
        self.scheme.is_local()
    }
}

/// Every scheme that can be looked up: those of the EBU that were read from a folder, and the local ones added to this value.
#[derive(Clone, Debug, Default)]
pub struct Vocabularies {
    ebu: Vec<Scheme>,
    local: Vec<Scheme>,
    folder: Option<PathBuf>,
    remarks: Vec<Remark>,
}

impl Vocabularies {
    /// No scheme of the EBU: only the local ones that are added.
    pub fn new() -> Self {
        Self::default()
    }

    /// The schemes of the EBU from the files `ebu_<name>.xml` of this folder. A file that is no scheme is left out
    /// with a remark; a folder that cannot be read is a failure.
    pub fn from_folder(folder: &Path) -> Result<Self, String> {
        let read = folder::read_folder(folder)?;
        Ok(Self { ebu: read.schemes, local: Vec::new(), folder: Some(folder.to_owned()), remarks: read.remarks })
    }

    /// The folder that the schemes of the EBU were read from. None: no folder was named.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// What the reading of the folder left out or cleaned, with the reasons.
    pub fn remarks(&self) -> &[Remark] {
        &self.remarks
    }

    /// Add a local extension scheme. Refused when a local scheme of that name is there already.
    pub fn add(&mut self, extension: LocalScheme) -> Result<(), ExtensionFault> {
        let scheme = extension.finish()?;
        if self.local.iter().any(|present| present.name().eq_ignore_ascii_case(scheme.name())) {
            return Err(ExtensionFault::NameTaken);
        }
        self.local.push(scheme);
        Ok(())
    }

    /// Every scheme, those of the EBU first.
    pub fn schemes(&self) -> impl Iterator<Item = &Scheme> {
        self.ebu.iter().chain(&self.local)
    }

    /// A scheme by its name (`ContentGenreCS`, `local:StudioRole`), its file name, its address or its uniform
    /// resource name (`urn:ebu:metadata-cs:ContentGenreCS`).
    pub fn scheme(&self, name: &str) -> Option<&Scheme> {
        self.schemes().find(|scheme| scheme.is_called(name))
    }

    /// The term with this identifier. When upstream gave one identifier to several terms, the first that is not
    /// retired; `Scheme::terms_with_identifier` gives them all.
    pub fn lookup(&self, scheme: &str, identifier: &str) -> Result<Found<'_>, Unknown> {
        let scheme = self.scheme(scheme).ok_or(Unknown::Scheme)?;
        let term = scheme.term(identifier).ok_or(Unknown::Term)?;
        Ok(Found { scheme, term })
    }

    /// Whether the term belongs to the scheme.
    pub fn validate(&self, scheme: &str, identifier: &str) -> Validity {
        match self.lookup(scheme, identifier) {
            Ok(found) if found.term.is_retired() => Validity::Retired,
            Ok(_) => Validity::Current,
            Err(Unknown::Scheme) => Validity::UnknownScheme,
            Err(Unknown::Term) => Validity::UnknownTerm,
        }
    }

    /// The term that a link names, the reverse of `Found::link`. Nothing is fetched. `http` and `https` are the same.
    pub fn resolve(&self, link: &str) -> Option<Found<'_>> {
        let (address, fragment) = link.trim().split_once('#')?;
        self.lookup(address, &scheme::decode_fragment(fragment)?).ok()
    }

    /// What the lists say of a term that is a link and a label. The label is compared without regard to capital letters;
    /// None: only the link is checked.
    pub fn check(&self, link: &str, label: Option<&str>) -> Checked {
        let Some((address, fragment)) = link.trim().split_once('#') else { return Checked::NotChecked };
        let Some(scheme) = self.scheme(address) else { return Checked::NotChecked };
        let identifier = scheme::decode_fragment(fragment).unwrap_or_default();
        let wanted = label.map(|label| label.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase());
        let has_label = |term: &Term| wanted.as_ref().is_none_or(|wanted| term.labels().any(|label| label.text.to_lowercase() == *wanted));
        // One identifier can be on two terms: the label says which one is meant.
        let all: Vec<&Term> = scheme.terms_with_identifier(&identifier).collect();
        match all.iter().find(|term| has_label(term)).or(all.first()) {
            None => Checked::NotInList,
            Some(term) if !has_label(term) => Checked::OtherLabel(scheme.term(&identifier).unwrap_or(term).label("en").text.to_owned()),
            Some(term) if term.is_retired() => Checked::Retired,
            Some(_) => Checked::Listed,
        }
    }

    /// The terms whose labels hold the text, the best match first.
    pub fn search(&self, search: &Search) -> Vec<Found<'_>> {
        search.run(self)
    }
}
