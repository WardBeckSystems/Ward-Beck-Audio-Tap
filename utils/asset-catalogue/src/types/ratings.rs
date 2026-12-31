// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Ratings: the EBUCore elements `rating` and `audienceRating` (EBU (European Broadcasting Union) Tech 3293 §3.16 and
//! §3.17, WardBeckSystems/WBSps.ca-Site-building-tools#189).
//!
//! They are two things with one form in the schema, and are kept apart here:
//!
//! - `score` (`rating`): how good somebody finds it. A score says nothing without its scale and who gave it, so it needs both.
//! - `audience` (`audienceRating`): for whom it is suitable, in a system such as those that MovieLabs lists
//!   (<https://www.movielabs.com/md/ratings/>). It has no scale. A place to check the term against such a list: `check`,
//!   when the crate of #194 has one.

use super::people::Party;
use super::rights::{check_terms, flag, load_terms, region_to_xml, regions_from_xml, save_terms, TYPE_ATTRIBUTES};
use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, PARTY, TERM, TEXT};
use crate::shared::{check_link, check_optional, check_text, LanguageText, Term};
use crate::xml::{attribute_of, children_named, elements_at, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

const FORMAT_ATTRIBUTES: [&str; 7] = ["formatLabel", "formatDefinition", "formatLink", "formatSource", "formatNamespace", "formatLanguage", "formatThesaurus"];

/// Which of the two elements a rating is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Score,
    Audience,
}

/// The lowest and the highest value that a score can have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scale {
    pub minimum: String,
    pub maximum: String,
}

/// One rating.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rating {
    pub kind: Kind,
    /// The value, in one or more languages: `4`, `PG-13`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<LanguageText>,
    /// The link that is the value, such as a term of a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<Scale>,
    /// Who gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Party>,
    /// What the rating is for.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub rating_type: Option<Term>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Term>,
    /// The system of the ratings: `Canadian Home Video Rating System`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Where the rating is used: `broadcast`, `home video`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    /// True: somebody declared that it has no rating. That is not the same as a rating that nobody entered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_rated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adult_content: Option<bool>,
    /// Where the rating applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Term>,
    /// Where it does not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclusion_regions: Vec<Term>,
}

impl Scale {
    /// Checks the scale, and that each value that is a number is on it.
    fn check(&self, values: &[LanguageText]) -> Result<(), String> {
        check_text("the minimum of the scale", &self.minimum)?;
        check_text("the maximum of the scale", &self.maximum)?;
        // A scale of words, such as "not like" to "like", has no order that a program knows.
        let (Ok(minimum), Ok(maximum)) = (self.minimum.parse::<f64>(), self.maximum.parse::<f64>()) else { return Ok(()) };
        if minimum >= maximum {
            return Err("the minimum of the scale is under its maximum".into());
        }
        match values.iter().find(|value| value.text.parse().is_ok_and(|value: f64| !(minimum..=maximum).contains(&value))) {
            Some(value) => Err(format!("{} is not on the scale from {} to {}", value.text, self.minimum, self.maximum)),
            None => Ok(()),
        }
    }
}

impl Rating {
    /// Checks what only one of the two kinds has.
    fn check_kind(&self) -> Result<(), String> {
        match self.kind {
            Kind::Score if self.scale.is_none() => Err("a score needs its scale (minimum and maximum)".into()),
            Kind::Score if self.provider.is_none() => Err("a score needs its provider: who gave it".into()),
            Kind::Audience if self.scale.is_some() => Err("an audience rating has no scale: it is not a score".into()),
            Kind::Audience if self.system.is_none() && self.rating_type.is_none() && self.link.is_none() => Err("an audience rating needs its system, its type or a link to its term".into()),
            _ => Ok(()),
        }
    }
}

/// Gives the text of the one child `name`. More of them, or a language, are told.
fn one_text(node: Node, name: &'static str, not_read: &mut Vec<String>) -> Option<String> {
    let mut found = children_named(node, name);
    let first = found.next()?;
    let has_more = found.next().is_some() || first.attributes().len() > 0;
    if has_more {
        not_read.push(format!("rating: {name}, more than one text without a language"));
    }
    text_of(first)
}

impl Entry for Rating {
    const NAME: &'static str = "ratings";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("kind"), descriptive("values").with(TEXT), descriptive("link"),
        descriptive("scale").with(&[descriptive("minimum"), descriptive("maximum")]), descriptive("provider").with(PARTY),
        descriptive("type").with(TERM), descriptive("format").with(TERM), descriptive("system"), descriptive("environment"),
        descriptive("reason"), descriptive("logo"), descriptive("not_rated"), descriptive("adult_content"),
        descriptive("regions").with(TERM), descriptive("exclusion_regions").with(TERM),
    ];
    const ELEMENTS: &'static [&'static str] = &["rating", "audienceRating"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/ratings/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&["score", "audience"]);

    fn check(&self) -> Result<(), String> {
        let is_empty = self.values.is_empty() && self.link.is_none();
        match (is_empty, self.not_rated) {
            (true, Some(true)) | (false, None | Some(false)) => {}
            (true, _) => return Err("a rating needs a value or a link, or not_rated".into()),
            (false, _) => return Err("what is not rated has no value".into()),
        }
        if !self.values.is_empty() {
            LanguageText::check_list("the value", &self.values)?;
        }
        check_link("the link", &self.link)?;
        self.check_kind()?;
        self.scale.as_ref().map_or(Ok(()), |scale| scale.check(&self.values))?;
        Party::check_optional("the provider", &self.provider)?;
        Term::check("the type", &self.rating_type)?;
        Term::check("the format", &self.format)?;
        for (what, text) in [("the system", &self.system), ("the environment", &self.environment), ("the reason", &self.reason)] {
            check_optional(what, text)?;
        }
        check_link("the logo", &self.logo)?;
        check_terms("a region", &self.regions)?;
        check_terms("an exclusion region", &self.exclusion_regions)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        let kind = if self.kind == Kind::Score { "score" } else { "audience" };
        let (minimum, maximum) = self.scale.as_ref().map(|scale| (&scale.minimum, &scale.maximum)).unzip();
        row.connection.execute(
            "INSERT INTO rating VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                row.entry, kind, self.link, minimum, maximum, self.system, self.environment, self.reason, self.logo, self.not_rated, self.adult_content
            ],
        )?;
        Party::save(row, "provider", &self.provider)?;
        row.save_texts("value", &self.values)?;
        row.save_term("type", &self.rating_type)?;
        row.save_term("format", &self.format)?;
        save_terms(row, "region", &self.regions)?;
        save_terms(row, "exclusion_region", &self.exclusion_regions)
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Rating> {
        let (values, rating_type, format) = (row.load_texts("value")?, row.load_term("type")?, row.load_term("format")?);
        let provider = Party::load(row, "provider")?;
        let (regions, exclusion_regions) = (load_terms(row, "region")?, load_terms(row, "exclusion_region")?);
        row.connection.query_row("SELECT *, kind = 'score' AS is_score FROM rating WHERE entry_id = ?1", [row.entry], |columns| {
            let scale: (Option<String>, Option<String>) = (columns.get("scale_minimum")?, columns.get("scale_maximum")?);
            Ok(Rating {
                kind: if columns.get("is_score")? { Kind::Score } else { Kind::Audience },
                values,
                link: columns.get("link")?,
                scale: scale.0.zip(scale.1).map(|(minimum, maximum)| Scale { minimum, maximum }),
                provider,
                rating_type,
                format,
                system: columns.get("system")?,
                environment: columns.get("environment")?,
                reason: columns.get("reason")?,
                logo: columns.get("logo")?,
                not_rated: columns.get("not_rated")?,
                adult_content: columns.get("adult_content")?,
                regions,
                exclusion_regions,
            })
        })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let texts = [self.system.as_ref(), self.reason.as_ref()];
        self.values.iter().cloned().chain(self.provider.iter().flat_map(Party::search_lines)).chain(texts.into_iter().flatten().map(|text| LanguageText::plain(text))).chain(Term::search_line(&self.rating_type)).collect()
    }

    fn to_xml(&self) -> Element {
        let element = Element::new(if self.kind == Kind::Score { "ebucore:rating" } else { "ebucore:audienceRating" });
        let mut element = Term::to_xml(&self.format, "format", Term::to_xml(&self.rating_type, "type", element))
            .attribute("ratingSystem", self.system.as_ref())
            .attribute("ratingEnvironment", self.environment.as_ref())
            .attribute("reason", self.reason.as_ref())
            .attribute("linkToLogo", self.logo.as_ref())
            .attribute("notRated", self.not_rated)
            .attribute("adultContent", self.adult_content);
        // The order of the schema.
        self.values.iter().for_each(|value| element.push(value.to_xml("ebucore:ratingValue")));
        self.link.iter().for_each(|link| element.push(Element::new("ebucore:ratingLink").text(link)));
        if let Some(scale) = &self.scale {
            element.push(Element::new("ebucore:ratingScaleMaxValue").text(&scale.maximum));
            element.push(Element::new("ebucore:ratingScaleMinValue").text(&scale.minimum));
        }
        self.provider.iter().for_each(|provider| element.push(provider.to_xml("ebucore:ratingProvider")));
        self.regions.iter().for_each(|region| element.push(region_to_xml("ebucore:ratingRegion", region)));
        self.exclusion_regions.iter().map(|region| region_to_xml("ebucore:ratingExclusionRegion", region)).fold(element, Element::child)
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Rating, String> {
        let children = ["ratingValue", "ratingLink", "ratingScaleMaxValue", "ratingScaleMinValue", "ratingProvider", "ratingRegion", "ratingExclusionRegion"];
        let attributes = [&TYPE_ATTRIBUTES[..], &FORMAT_ATTRIBUTES, &["ratingSystem", "ratingEnvironment", "reason", "linkToLogo", "notRated", "adultContent"]].concat();
        tell_others(node, "rating", &[&children[..], &attributes[..]].concat(), not_read);
        let (minimum, maximum) = (one_text(node, "ratingScaleMinValue", not_read), one_text(node, "ratingScaleMaxValue", not_read));
        if minimum.is_some() != maximum.is_some() {
            not_read.push("rating: a scale with only one of its ends".into());
        }
        Ok(Rating {
            kind: if node.tag_name().name() == "rating" { Kind::Score } else { Kind::Audience },
            values: children_named(node, "ratingValue").filter_map(LanguageText::from_xml).collect(),
            link: one_text(node, "ratingLink", not_read),
            scale: minimum.zip(maximum).map(|(minimum, maximum)| Scale { minimum, maximum }),
            provider: Party::read_beside(node, "ratingProvider", not_read),
            rating_type: Term::from_xml(node, "type"),
            format: Term::from_xml(node, "format"),
            system: attribute_of(node, "ratingSystem"),
            environment: attribute_of(node, "ratingEnvironment"),
            reason: attribute_of(node, "reason"),
            logo: attribute_of(node, "linkToLogo"),
            not_rated: flag(attribute_of(node, "notRated")),
            adult_content: flag(attribute_of(node, "adultContent")),
            regions: regions_from_xml(&elements_at(node, &["ratingRegion"]), "rating: ratingRegion", not_read),
            exclusion_regions: regions_from_xml(&elements_at(node, &["ratingExclusionRegion"]), "rating: ratingExclusionRegion", not_read),
        })
    }

    /// A rating by a person who did not agree to be named stays here as a whole: without who gave it, it would mislead.
    fn may_leave(&self) -> bool {
        self.provider.as_ref().is_none_or(Party::may_leave)
    }
}

#[cfg(test)]
#[path = "ratings_tests.rs"]
mod tests;
