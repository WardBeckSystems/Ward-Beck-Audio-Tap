// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The other groups of EBUCore as linked data (EBU (European Broadcasting Union) Tech 3293,
//! WardBeckSystems/WBSps.ca-Site-building-tools#195): the people, the subjects, the descriptions, the dates, the types, the
//! languages, the relations, the places, the versions, the events, the parts, the text lines and the equipment.
//!
//! Each element is read with the reader of its data type, so this file follows the data types and not the text of the
//! document. A property is written only where the EBUCore ontology has one whose domain is the content (`Asset`,
//! `EditorialObject`) and whose meaning is that of the field. What has no such property is named in the closing comment of the
//! document (linked_data.rs): a relation between two files (`isDerivedFrom`, `isVersionOf`, `hasMaster` …), which the ontology
//! has between media resources only; an action; the statement of the source; a language of one track.
//!
//! `EXPORTED` and `NOT_EXPORTED` name every data type of the catalogue. A test fails when a new data type is in neither.

use super::{add_all, inside, link_property, object, text_property, typed_property, COUNT, FLOAT, NUMBER};
use crate::entry::Entry;
use crate::shared::{Dates, LanguageText, Term};
use crate::timeline::Position;
use crate::types::content_types::ContentType;
use crate::types::coverage::Coverage;
use crate::types::dates::AssetDate;
use crate::types::descriptions::Description;
use crate::types::equipment::Equipment;
use crate::types::events::{Event, Kind as EventKind};
use crate::types::languages::{Language, PlaceKind};
use crate::types::parts::Part;
use crate::types::people::{Kind as PersonKind, Party, Person, Who};
use crate::types::relations::{Relation, Target};
use crate::types::sources::SourceStatement;
use crate::types::subjects::{Kind as SubjectKind, Subject};
use crate::types::text_lines::TextLine;
use crate::types::versions::Version;
use crate::xml::Element;
use roxmltree::Node;

const WHOLE_NUMBER: &str = "http://www.w3.org/2001/XMLSchema#long";
const EDIT_UNITS: &str = "http://www.w3.org/2001/XMLSchema#double";

/// Each data type that is in the linked data, with one class or property of the ontology that its values become. The first
/// eight are written by linked_data.rs, the others here.
pub const EXPORTED: &[(&str, &str)] = &[
    ("titles", "title"), ("identifiers", "hasIdentifier"), ("formats", "MediaResource"), ("loudness", "AudioProgramme"), ("rights", "Rights"),
    ("publication_history", "PublicationHistory"), ("planning", "PublicationPlan"), ("ratings", "Rating"),
    ("people", "hasContributor"), ("subjects", "tag"), ("descriptions", "synopsis"), ("dates", "dateIssued"), ("types", "hasGenre"),
    ("languages", "language"), ("relations", "hasRelatedAsset"), ("coverage", "Location"), ("versions", "version"), ("events", "Event"),
    ("parts", "Part"), ("text_lines", "TextLine"), ("equipment", "Artefact"),
];

/// Each data type that is not in the linked data, with what the closing comment of the document names it by. An empty name: the
/// data type is not in the EBUCore document either, so the comment has nothing to name (README.md, "Vocabularies and extensions").
pub const NOT_EXPORTED: &[(&str, &str)] = &[
    // The ontology has the statement of the source for a file only.
    ("sources", "source"),
    // The classes of the ontology for the Audio Definition Model are older than the model that is written.
    ("audio_definition_model", "audioFormatExtended"),
    ("lifecycle", ""), ("holds", ""), ("music", ""),
];

/// Tells whether an element of `coreMetadata` with this name is read here.
pub(super) fn reads(name: &str) -> bool {
    let relations = <Relation as Entry>::ELEMENTS;
    let others: [&[&str]; 13] = [
        Person::ELEMENTS, Subject::ELEMENTS, Description::ELEMENTS, AssetDate::ELEMENTS, ContentType::ELEMENTS, SourceStatement::ELEMENTS, Language::ELEMENTS,
        Coverage::ELEMENTS, Version::ELEMENTS, Event::ELEMENTS, Part::ELEMENTS, TextLine::ELEMENTS, Equipment::ELEMENTS,
    ];
    relations.contains(&name) || others.iter().any(|elements| elements.contains(&name))
}

/// What is written, and what is named as left out.
struct Linked<'told> {
    properties: Vec<Element>,
    left_out: &'told mut Vec<String>,
}

impl Linked<'_> {
    fn add(&mut self, property: Option<Element>) {
        self.properties.extend(property);
    }

    /// Names each of these parts of an element that is there and has no place in the ontology.
    fn leave_out(&mut self, element: &str, parts: &[(&str, bool)]) {
        self.left_out.extend(parts.iter().filter(|(_, is_there)| *is_there).map(|(part, _)| format!("{element}: {part}")));
    }

    /// Reads each element of one data type. One that cannot be read is named.
    fn read<Kind: Entry>(&mut self, core: Node) -> Vec<Kind> {
        let mut values = Vec::new();
        for node in Kind::find(core) {
            match Kind::from_xml(node, &mut Vec::new()) {
                Ok(value) => values.push(value),
                Err(reason) => self.left_out.push(format!("{}: {reason}", node.tag_name().name())),
            }
        }
        values
    }
}

/// Gives a property whose value is a term: its link with its label, or the one that is there.
fn term(name: &str, term: Option<&Term>) -> Option<Element> {
    let term = term?;
    match (&term.label, &term.link) {
        (Some(label), Some(link)) => Some(inside(name, Element::new("rdf:Description").attribute("rdf:about", Some(link)).child(Element::new("rdfs:label").text(label)))),
        (label, link) => link_property(name, link.clone()).or_else(|| text_property(name, label.clone())),
    }
}

/// Gives each text with its language as the property `name` of the ontology.
fn lines<'text>(name: &str, texts: impl IntoIterator<Item = &'text LanguageText>) -> Vec<Option<Element>> {
    texts.into_iter().map(|text| Some(text.to_xml(&format!("ec:{name}")))).collect()
}

/// Gives a person or an organisation with its names and its roles. Only one that may be named is in the document.
fn party(property: &str, party: &Party) -> Element {
    let (class, name) = if party.who == Who::Person { ("Person", "personName") } else { ("Organisation", "organisationName") };
    let names = party.names.iter().map(|text| Some(text.line().to_xml(&format!("ec:{name}"))));
    let roles = party.roles.iter().map(|role| term("hasRole", Some(role)));
    inside(property, add_all(add_all(object(class, party.link.clone()), names), roles))
}

/// Gives the label of a type in small letters, to compare it.
fn label_of(term: &Option<Term>) -> String {
    term.as_ref().and_then(|term| term.label.as_deref()).unwrap_or_default().to_lowercase()
}

/// Gives one moment as text: the day with its time, the day, or the year. None: a period, or nothing.
fn moment(dates: &Dates) -> Option<String> {
    match (&dates.date, &dates.time, &dates.year) {
        (Some(date), Some(time), _) => Some(format!("{date}T{time}")),
        (Some(date), None, _) => Some(date.clone()),
        (None, _, year) => year.clone(),
    }
}

/// Gives the start and the duration in samples, with the edit unit that the ontology asks for: one sample in seconds.
fn range(position: &Position) -> [Option<Element>; 3] {
    [
        typed_property("startEditUnits", EDIT_UNITS, Some(position.sample.to_string())),
        typed_property("durationEditUnits", COUNT, position.duration_samples.map(|samples| samples.to_string())),
        typed_property("editUnit", FLOAT, Some(format!("{:E}", 1.0 / f64::from(position.sample_rate)))),
    ]
}

fn people(linked: &mut Linked, core: Node) {
    for person in linked.read::<Person>(core) {
        let property = match person.kind {
            PersonKind::Creator => "hasCreator",
            PersonKind::Contributor => "hasContributor",
            PersonKind::Publisher => "hasPublisher",
        };
        linked.leave_out("contributor", &[("type", person.party.party_type.is_some()), ("type of the name", person.party.names.iter().any(|name| name.name_type.is_some()))]);
        linked.add(Some(party(property, &person.party)));
    }
}

fn subjects(linked: &mut Linked, core: Node) {
    for subject in linked.read::<Subject>(core) {
        let is_tag = label_of(&subject.subject_type) == "tag";
        let property = match subject.kind {
            SubjectKind::Topic => "ec:hasTopic",
            SubjectKind::Theme => "ec:hasTheme",
            SubjectKind::Subject if is_tag => "ec:tag",
            // The element of EBUCore is that of Dublin Core, and the ontology has no other property for it.
            SubjectKind::Subject => "dc:subject",
        };
        subject.texts.iter().for_each(|text| linked.add(Some(text.to_xml(property))));
        let has_other_type = subject.subject_type.is_some() && !is_tag;
        linked.leave_out("subject", &[("link", subject.link.is_some()), ("definition", !subject.definitions.is_empty()), ("type", has_other_type), ("attributor", subject.attributor.is_some()), ("note", subject.note.is_some())]);
    }
}

fn descriptions(linked: &mut Linked, core: Node) {
    for description in linked.read::<Description>(core) {
        let label = label_of(&description.description_type);
        let named = [("synopsis", "synopsis"), ("summary", "summary"), ("script", "script"), ("shot log", "shotLog")].into_iter().find(|(name, _)| *name == label);
        let property = named.map_or("editorialObjectDescription", |(_, property)| property);
        lines(property, &description.texts).into_iter().for_each(|line| linked.add(line));
        let has_scope = description.geographical_scope.is_some() || description.geographical_exclusion_scope.is_some();
        linked.leave_out("description", &[
            ("type", description.description_type.is_some() && named.is_none()), ("attributor", description.attributor.is_some()), ("date", description.dates.is_some()),
            ("length", description.length.is_some()), ("geographical scope", has_scope), ("note", description.note.is_some()),
        ]);
    }
}

fn dates(linked: &mut Linked, core: Node) {
    // The other kinds: the ontology has them for a file (digitised, ingested), or not at all.
    const KINDS: [(&str, &str); 7] = [("created", "dateCreated"), ("issued", "dateIssued"), ("modified", "dateModified"), ("released", "dateReleased"), ("archived", "dateArchived"), ("deleted", "dateDeleted"), ("produced", "dateProduced")];
    for date in linked.read::<AssetDate>(core) {
        let property = KINDS.iter().find(|(kind, _)| *kind == date.kind).map(|(_, property)| *property);
        match (property, moment(&date.dates)) {
            (Some(property), Some(moment)) => linked.add(text_property(property, Some(moment))),
            (Some(_), None) => linked.left_out.push(format!("date: {} as a period", date.kind)),
            (None, _) => linked.left_out.push(format!("date: {}", date.kind)),
        }
        linked.leave_out("date", &[("broadcast day", date.broadcast_day.is_some()), ("precision", date.precision.is_some()), ("note", date.note.is_some())]);
    }
}

fn content_types(linked: &mut Linked, core: Node) {
    for content_type in linked.read::<ContentType>(core) {
        let property = match content_type.kind.as_str() {
            "genre" => "hasGenre",
            "objectType" => "hasObjectType",
            "targetAudience" => "hasTargetAudience",
            other => {
                linked.left_out.push(format!("type: {other}"));
                continue;
            }
        };
        linked.add(term(property, Some(&content_type.term)));
        let has_more = content_type.level.is_some() || content_type.system.is_some() || content_type.reason.is_some() || content_type.note.is_some();
        linked.leave_out("type", &[("level, system, reason or note", has_more)]);
    }
}

fn languages(linked: &mut Linked, core: Node) {
    for language in linked.read::<Language>(core) {
        if language.on.kind == PlaceKind::Recording {
            linked.add(Some(Element::new("dc:language").text(&language.language)));
        }
        linked.leave_out("language", &[("of one track or bus", language.on.kind != PlaceKind::Recording), ("purpose", language.purpose.is_some()), ("note", language.note.is_some())]);
    }
}

fn relations(linked: &mut Linked, core: Node) {
    // The relations that the ontology has from one asset to another. Every other one it has between two files, or not at all.
    const BETWEEN_ASSETS: [(&str, &str); 6] = [
        ("relation", "hasRelatedAsset"), ("isRelatedTo", "hasRelatedAsset"), ("isNextInSequence", "isNextInSequence"), ("followsInSequence", "followsInSequence"),
        ("isMemberOf", "isMemberOf"), ("isEpisodeOf", "isEpisodeOf"),
    ];
    for relation in linked.read::<Relation>(core) {
        let property = BETWEEN_ASSETS.iter().find(|(name, _)| *name == relation.relation).map(|(_, property)| *property);
        let target = match &relation.target {
            Target::Asset(asset) => Some(format!("urn:uuid:{}", asset.as_str())),
            Target::Link(link) => Some(link.clone()),
            Target::Identifier { .. } | Target::Text(_) => None,
        };
        match (property, target) {
            (Some(property), Some(target)) => linked.add(link_property(property, Some(target))),
            (Some(_), None) => linked.left_out.push(format!("{}: to an identifier or a text", relation.relation)),
            (None, _) => linked.left_out.push(format!("{}: the ontology has it between two files, or not", relation.relation)),
        }
        let has_order = relation.running_order_number.is_some() || relation.total_number_of_group_members.is_some() || relation.ordered_group.is_some();
        linked.leave_out(&relation.relation, &[("type", relation.relation_type.is_some()), ("order", has_order), ("note", relation.note.is_some())]);
    }
}

fn coverage(linked: &mut Linked, core: Node) {
    for coverage in linked.read::<Coverage>(core) {
        for place in &coverage.places {
            let names = place.names.iter().map(|name| Some(name.line().to_xml("ec:locationName")));
            let location = add_all(add_all(object("Location", place.link.clone()), names), [
                term("locationType", place.place_type.as_ref()),
                text_property("locationId", place.code.clone()),
                typed_property("locationLatitude", FLOAT, place.coordinates.as_ref().map(|coordinates| coordinates.latitude.to_string())),
                typed_property("locationLongitude", FLOAT, place.coordinates.as_ref().map(|coordinates| coordinates.longitude.to_string())),
            ]);
            linked.add(Some(inside("hasRelatedLocation", location)));
            linked.leave_out("coverage", &[("note of a place", place.note.is_some())]);
        }
        linked.leave_out("coverage", &[("type", coverage.coverage_type.is_some()), ("text", coverage.text.is_some()), ("temporal", !coverage.periods.is_empty())]);
    }
}

fn versions(linked: &mut Linked, core: Node) {
    for version in linked.read::<Version>(core) {
        linked.add(Some(Element::new("ec:version").attribute("xml:lang", version.language.as_ref()).text(&version.label)));
        linked.leave_out("version", &[("type", version.version_type.is_some())]);
    }
}

fn events(linked: &mut Linked, core: Node) {
    for event in linked.read::<Event>(core) {
        if event.kind == EventKind::Action {
            // The ontology has the class `Action`, and no property from an asset to one.
            linked.left_out.push("action".into());
            continue;
        }
        let described = add_all(add_all(object("Event", None), lines("eventName", &event.names)), lines("eventDescription", &event.descriptions));
        let described = add_all(described, [
            term("eventType", event.event_type.as_ref()),
            text_property("eventId", event.identifier.clone()),
            text_property("eventStartDate", event.start_date.clone()),
            text_property("eventEndDate", event.end_date.clone()),
        ]);
        let agent = event.agent.as_ref().map(|agent| party("hasEventRelatedAgent", agent));
        linked.add(Some(inside("hasRelatedEvent", add_all(described, [agent]))));
        linked.leave_out("event", &[("timestamp", event.position.is_some()), ("note", event.note.is_some())]);
    }
}

fn parts(linked: &mut Linked, core: Node) {
    for part in linked.read::<Part>(core) {
        let described = add_all(object("Part", None), [
            text_property("partName", part.name.clone()),
            text_property("partDefinition", part.definition.clone()),
            text_property("partId", part.identifier.clone()),
            typed_property("partNumber", NUMBER, part.number.map(|number| number.to_string())),
            typed_property("partTotalNumber", NUMBER, part.total_number.map(|number| number.to_string())),
            term("hasPartType", part.part_type.as_ref()),
        ]);
        // The virtual clip that the part is a piece of: the ontology has the same property for an identifier of any asset.
        let clip = part.clip.as_ref().map(|clip| inside("hasIdentifier", add_all(object("Identifier", None), [text_property("identifierValue", Some(format!("urn:uuid:{}", clip.as_str())))])));
        let described = add_all(add_all(add_all(described, lines("title", &part.titles)), range(&part.position)), [clip]);
        linked.add(Some(inside("hasPart", described)));
        linked.leave_out("part", &[("timecode", part.position.timecode.is_some())]);
    }
}

fn text_lines(linked: &mut Linked, core: Node) {
    for line in linked.read::<TextLine>(core) {
        let end = line.position.duration_samples.map(|samples| (line.position.sample + samples).to_string());
        let described = add_all(object("TextLine", line.link.clone()), [
            Some(Element::new("ec:textLineContent").attribute("xml:lang", line.language.as_ref()).text(&line.text)),
            typed_property("textLineStartEditUnits", WHOLE_NUMBER, Some(line.position.sample.to_string())),
            typed_property("textLineEndEditUnits", WHOLE_NUMBER, end),
            text_property("textLineOrder", line.order.clone()),
            line.agent.as_ref().map(|agent| party("hasTextLineRelatedAgent", agent)),
        ]);
        linked.add(Some(inside("hasRelatedTextLine", described)));
        // The edit unit has no property for a text line: the sample rate is that of the file.
        linked.leave_out("textLine", &[
            ("type", line.line_type.is_some()), ("textLineId", line.identifier.is_some()), ("the time of writing and the state", line.written_at.is_some() || line.state.is_some()),
            ("answers", !line.answers.is_empty()), ("timecode", line.position.timecode.is_some()),
        ]);
    }
}

fn equipment(linked: &mut Linked, core: Node) {
    for device in linked.read::<Equipment>(core) {
        let described = add_all(add_all(object("Artefact", None), lines("artefactName", &device.names)), lines("artefactDescription", &device.descriptions));
        let described = add_all(described, [
            term("artefactType", device.equipment_type.as_ref()),
            text_property("artefactBrand", device.brand.clone()),
            text_property("artefactModel", device.model.clone()),
            text_property("artefactReference", device.reference.clone()),
            device.agent.as_ref().map(|agent| party("hasArtefactRelatedAgent", agent)),
        ]);
        linked.add(Some(inside("hasRelatedArtefact", described)));
        linked.leave_out("artefact", &[("timestamp", device.position.is_some())]);
    }
}

/// Gives the properties of the content for the groups of this file, and names what is left out.
pub(super) fn properties(core: Node, left_out: &mut Vec<String>) -> Vec<Element> {
    let mut linked = Linked { properties: Vec::new(), left_out };
    people(&mut linked, core);
    subjects(&mut linked, core);
    descriptions(&mut linked, core);
    dates(&mut linked, core);
    content_types(&mut linked, core);
    if !linked.read::<SourceStatement>(core).is_empty() {
        linked.left_out.push("source".into());
    }
    languages(&mut linked, core);
    relations(&mut linked, core);
    coverage(&mut linked, core);
    versions(&mut linked, core);
    events(&mut linked, core);
    parts(&mut linked, core);
    text_lines(&mut linked, core);
    equipment(&mut linked, core);
    linked.properties
}
