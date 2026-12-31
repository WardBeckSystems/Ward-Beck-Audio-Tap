// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The search of labels, for a list to pick from.
//!
//! Why a separate file: the order of the results is a choice of its own.

use crate::{Found, Vocabularies};

/// What to search for. `Search::new("news")` looks in every scheme and every language, without the retired terms.
#[derive(Clone, Debug)]
pub struct Search {
    text: String,
    scheme: Option<String>,
    language: Option<String>,
    with_retired: bool,
    limit: usize,
}

impl Search {
    /// The text to find, in capital or small letters. Accents count: `e` does not find `é`.
    pub fn new(text: &str) -> Self {
        Self { text: text.trim().to_lowercase(), scheme: None, language: None, with_retired: false, limit: 50 }
    }

    /// Only this scheme, by any name that `Vocabularies::scheme` takes. An unknown scheme gives no results.
    pub fn in_scheme(mut self, scheme: &str) -> Self {
        self.scheme = Some(scheme.to_owned());
        self
    }

    /// Only labels in this language.
    pub fn in_language(mut self, language: &str) -> Self {
        self.language = Some(language.trim().to_owned());
        self
    }

    /// The retired terms too.
    pub fn with_retired(mut self) -> Self {
        self.with_retired = true;
        self
    }

    /// At most this many results; 50 when not set.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    pub(crate) fn run<'a>(&self, vocabularies: &'a Vocabularies) -> Vec<Found<'a>> {
        if self.text.is_empty() {
            return Vec::new();
        }
        let chosen = self.scheme.as_deref().map(|name| vocabularies.scheme(name));
        let schemes: Vec<_> = match chosen {
            Some(scheme) => scheme.into_iter().collect(),
            None => vocabularies.schemes().collect(),
        };
        let mut results: Vec<(u8, Found<'a>)> = schemes
            .into_iter()
            .flat_map(|scheme| scheme.terms().iter().map(move |term| Found { scheme, term }))
            .filter(|found| self.with_retired || !found.term.is_retired())
            .filter_map(|found| Some((self.rank(&found)?, found)))
            .collect();
        // a stable sort: equal matches keep the publisher's order
        results.sort_by_key(|(rank, _)| *rank);
        results.into_iter().take(self.limit).map(|(_, found)| found).collect()
    }

    /// The best rank of the term's labels: 0 the whole label, 1 its start, 2 the start of a word, 3 inside a word.
    fn rank(&self, found: &Found) -> Option<u8> {
        let in_language = |language: Option<&str>| match &self.language {
            Some(wanted) => language.is_some_and(|language| language.eq_ignore_ascii_case(wanted)),
            None => true,
        };
        found.term.labels().filter(|label| in_language(label.language)).filter_map(|label| self.rank_text(label.text)).min()
    }

    fn rank_text(&self, label: &str) -> Option<u8> {
        let label = label.to_lowercase();
        if label == self.text {
            return Some(0);
        }
        let starts_word = |place: usize| !label[..place].ends_with(char::is_alphanumeric);
        label.match_indices(&self.text).map(|(place, _)| match place {
            0 => 1,
            _ if starts_word(place) => 2,
            _ => 3,
        }).min()
    }
}
