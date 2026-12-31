// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Coverage, the place and the time: the EBUCore element `coverage` with `spatial` and `temporal` (EBU (European
//! Broadcasting Union) Tech 3293, WardBeckSystems/WBSps.ca-Site-building-tools#184).
//!
//! ```json
//! {"places": [{"names": [{"text": "Studio A"}], "link": "urn:uuid:…",
//!     "type": {"label": "Production", "link": "https://www.ebu.ch/metadata/cs/ebu_LocationTypeCS.xml#2"}}],
//!   "periods": [{"names": [{"text": "Winter season"}], "dates": {"start_date": "2026-12-01", "end_date": "2027-02-28"}}]}
//! ```
//!
//! A place is where the content plays (`Depicted`) or where it was recorded (`Production`): its type says which. `link` is
//! the identifier of the venue, the same on each asset; `code` is its term in a gazetteer.

use crate::entry::{Entry, EntryRow, Tier};
use crate::fields::{descriptive, Field, DATES, NAME, TERM, TEXT};
use crate::shared::{check_link, check_optional, read_link, Dates, LanguageText, Term};
use crate::types::people::Name;
use crate::xml::{attribute_of, children_named, tell_others, text_of, Element};
use roxmltree::Node;
use serde::{Deserialize, Serialize};

/// A point on the earth, in degrees: north and east are positive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coordinates {
    pub latitude: f64,
    pub longitude: f64,
}

/// A place: EBUCore location.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<Name>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub place_type: Option<Term>,
    /// The identifier of the venue: EBUCore locationId.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The link of the place in a gazetteer or in another list of places.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<Coordinates>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A period: EBUCore PeriodOfTime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    /// One name for each language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<LanguageText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dates: Option<Dates>,
    /// The identifier of the period: EBUCore periodId.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// Where and when the content applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub coverage_type: Option<Term>,
    /// The coverage in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<LanguageText>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub periods: Vec<Period>,
}

impl Place {
    // A check of the code against its vocabulary goes here when the crate of the vocabularies (#194) can be used.
    fn check(&self) -> Result<(), String> {
        if self.names.is_empty() && self.code.is_none() {
            return Err("a place needs a name or a code".into());
        }
        Name::check("the name of the place", &self.names)?;
        Term::check("the type of the place", &self.place_type)?;
        check_link("the link of the place", &self.link)?;
        check_link("the code of the place", &self.code)?;
        if self.coordinates.is_some_and(|point| !(-90.0..=90.0).contains(&point.latitude) || !(-180.0..=180.0).contains(&point.longitude)) {
            return Err("the coordinates are degrees: a latitude from -90 to 90 and a longitude from -180 to 180".into());
        }
        check_optional("the note of the place", &self.note)
    }

    fn save(&self, row: &EntryRow, position: usize) -> rusqlite::Result<()> {
        let (latitude, longitude) = (self.coordinates.map(|point| point.latitude), self.coordinates.map(|point| point.longitude));
        row.connection.execute("INSERT INTO coverage_place VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", (row.entry, position as i64, &self.link, &self.code, latitude, longitude, &self.note))?;
        Name::save(row, &format!("place {position} name"), &self.names)?;
        row.save_term(&format!("place {position} type"), &self.place_type)
    }

    fn load_all(row: &EntryRow) -> rusqlite::Result<Vec<Place>> {
        let mut statement = row.connection.prepare("SELECT position, link, code, latitude, longitude, note FROM coverage_place WHERE entry_id = ?1 ORDER BY position")?;
        let places = statement.query_map([row.entry], |columns| {
            let position: i64 = columns.get(0)?;
            let (latitude, longitude): (Option<f64>, Option<f64>) = (columns.get(3)?, columns.get(4)?);
            Ok(Place {
                names: Name::load(row, &format!("place {position} name"))?,
                place_type: row.load_term(&format!("place {position} type"))?,
                link: columns.get(1)?,
                code: columns.get(2)?,
                coordinates: latitude.zip(longitude).map(|(latitude, longitude)| Coordinates { latitude, longitude }),
                note: columns.get(5)?,
            })
        })?;
        places.collect()
    }

    fn to_xml(&self) -> Element {
        let mut element = Term::to_xml(&self.place_type, "type", Element::new("ebucore:location")).attribute("note", self.note.as_ref()).attribute("locationId", self.link.as_ref());
        for name in &self.names {
            element.push(name.to_xml("ebucore:name"));
        }
        if let Some(point) = self.coordinates {
            let degrees = |name: &str, value: f64| Element::new(name).text(&value.to_string());
            element.push(Element::new("ebucore:coordinates").child(degrees("ebucore:posy", point.latitude)).child(degrees("ebucore:posx", point.longitude)));
        }
        if let Some(code) = &self.code {
            element.push(Element::new("ebucore:code").text(code));
        }
        element
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Place {
        tell_others(node, "location", &["type*", "note", "locationId", "name", "coordinates", "code"], not_read);
        let codes: Vec<Node> = children_named(node, "code").collect();
        if codes.len() > 1 {
            not_read.push("location: not kept: a second code".into());
        }
        let coordinates = children_named(node, "coordinates").next().and_then(|point| {
            let degrees = |name: &'static str| children_named(point, name).next().and_then(text_of)?.parse().ok();
            let read = degrees("posy").zip(degrees("posx")).map(|(latitude, longitude)| Coordinates { latitude, longitude });
            if read.is_none() {
                not_read.push("location: not kept: coordinates that are not two numbers".into());
            }
            read
        });
        Place {
            names: children_named(node, "name").filter_map(Name::from_xml).collect(),
            place_type: Term::from_xml(node, "type"),
            link: read_link(node, "locationId", not_read),
            code: codes.first().copied().and_then(text_of),
            coordinates,
            note: attribute_of(node, "note"),
        }
    }
}

impl Period {
    fn check(&self) -> Result<(), String> {
        if self.names.is_empty() && self.dates.is_none() {
            return Err("a period needs a name or dates".into());
        }
        if !self.names.is_empty() {
            LanguageText::check_list("the name of the period", &self.names)?;
        }
        Dates::check("the period", &self.dates)?;
        check_link("the link of the period", &self.link)
    }

    fn save(&self, row: &EntryRow, position: usize) -> rusqlite::Result<()> {
        row.connection.execute("INSERT INTO coverage_period VALUES (?1, ?2, ?3)", (row.entry, position as i64, &self.link))?;
        row.save_texts(&format!("period {position} name"), &self.names)?;
        row.save_dates(&format!("period {position} dates"), &self.dates)
    }

    fn load_all(row: &EntryRow) -> rusqlite::Result<Vec<Period>> {
        let mut statement = row.connection.prepare("SELECT position, link FROM coverage_period WHERE entry_id = ?1 ORDER BY position")?;
        let periods = statement.query_map([row.entry], |columns| {
            let position: i64 = columns.get(0)?;
            Ok(Period { names: row.load_texts(&format!("period {position} name"))?, dates: row.load_dates(&format!("period {position} dates"))?, link: columns.get(1)? })
        })?;
        periods.collect()
    }

    fn to_xml(&self) -> Element {
        let element = Dates::to_xml(&self.dates, Element::new("ebucore:PeriodOfTime").attribute("periodId", self.link.as_ref()));
        self.names.iter().fold(element, |element, name| element.child(name.to_xml("ebucore:periodName")))
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Period {
        Period { names: children_named(node, "periodName").filter_map(LanguageText::from_xml).collect(), dates: Dates::from_xml(node), link: read_link(node, "periodId", not_read) }
    }
}

const PLACE: &[Field] = &[
    descriptive("names").with(NAME), descriptive("type").with(TERM), descriptive("link"), descriptive("code"),
    descriptive("coordinates").with(&[descriptive("latitude"), descriptive("longitude")]), descriptive("note"),
];

impl Entry for Coverage {
    const NAME: &'static str = "coverage";
    const TIER: Tier = Tier::Descriptive;
    const FIELDS: &'static [Field] = &[
        descriptive("type").with(TERM), descriptive("text").with(TEXT), descriptive("places").with(PLACE),
        descriptive("periods").with(&[descriptive("names").with(TEXT), descriptive("dates").with(DATES), descriptive("link")]),
    ];
    const ELEMENTS: &'static [&'static str] = &["coverage"];
    const MIGRATIONS: &'static [&'static str] = &[include_str!("../../migrations/coverage/1.sql")];
    const INHERITED: Option<&'static [&'static str]> = Some(&[]);

    fn check(&self) -> Result<(), String> {
        if self.text.is_none() && self.places.is_empty() && self.periods.is_empty() {
            return Err("a coverage needs a place, a period or a text".into());
        }
        if let Some(text) = &self.text {
            LanguageText::check_list("the text", std::slice::from_ref(text))?;
        }
        Term::check("the type", &self.coverage_type)?;
        self.places.iter().try_for_each(Place::check)?;
        self.periods.iter().try_for_each(Period::check)
    }

    fn save(&self, row: &EntryRow) -> rusqlite::Result<()> {
        row.save_texts("coverage", self.text.as_slice())?;
        row.save_term("type", &self.coverage_type)?;
        self.places.iter().enumerate().try_for_each(|(position, place)| place.save(row, position))?;
        self.periods.iter().enumerate().try_for_each(|(position, period)| period.save(row, position))
    }

    fn load(row: &EntryRow) -> rusqlite::Result<Coverage> {
        Ok(Coverage { coverage_type: row.load_term("type")?, text: row.load_texts("coverage")?.pop(), places: Place::load_all(row)?, periods: Period::load_all(row)? })
    }

    fn search_lines(&self) -> Vec<LanguageText> {
        let mut lines: Vec<LanguageText> = self.text.iter().cloned().collect();
        for place in &self.places {
            lines.extend(place.names.iter().map(Name::line));
            lines.extend(place.note.as_deref().map(LanguageText::plain));
        }
        for period in &self.periods {
            lines.extend(period.names.iter().cloned());
            lines.extend(period.dates.as_ref().and_then(|dates| dates.period.as_deref()).map(LanguageText::plain));
        }
        lines
    }

    fn to_xml(&self) -> Element {
        let mut element = Term::to_xml(&self.coverage_type, "type", Element::new("ebucore:coverage"));
        if let Some(text) = &self.text {
            element.push(text.to_xml("dc:coverage"));
        }
        if !self.periods.is_empty() {
            element.push(self.periods.iter().fold(Element::new("ebucore:temporal"), |temporal, period| temporal.child(period.to_xml())));
        }
        if !self.places.is_empty() {
            element.push(self.places.iter().fold(Element::new("ebucore:spatial"), |spatial, place| spatial.child(place.to_xml())));
        }
        element
    }

    fn from_xml(node: Node, not_read: &mut Vec<String>) -> Result<Coverage, String> {
        tell_others(node, "coverage", &["type*", "coverage", "temporal", "spatial"], not_read);
        for temporal in children_named(node, "temporal") {
            tell_others(temporal, "temporal", &["PeriodOfTime"], not_read);
        }
        Ok(Coverage {
            coverage_type: Term::from_xml(node, "type"),
            text: children_named(node, "coverage").next().and_then(LanguageText::from_xml),
            places: children_named(node, "spatial").flat_map(|spatial| children_named(spatial, "location")).map(|location| Place::from_xml(location, not_read)).collect(),
            periods: children_named(node, "temporal").flat_map(|temporal| children_named(temporal, "PeriodOfTime")).map(|period| Period::from_xml(period, not_read)).collect(),
        })
    }
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod tests;
