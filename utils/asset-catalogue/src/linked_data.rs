// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The EBUCore document of an asset as linked data: RDF (Resource Description Framework) in its XML (Extensible Markup
//! Language) form, with the classes and the properties of the EBUCore ontology (EBU (European Broadcasting Union) Tech
//! 3293 §3.23 and annex B, WardBeckSystems/WBSps.ca-Site-building-tools#195).
//!
//! It is made from the EBUCore document, so what may not leave the catalogue is not here either. The content is an
//! `EditorialObject` and its file is a `MediaResource`, as §3.23 says. The ontology has no place for all that the document
//! has. What is left out is named in a comment at the end, so that no loss is silent.
//!
//! To add a data type: write its function in linked_data_groups.rs beside the others, and name the data type in `EXPORTED` or
//! in `NOT_EXPORTED` there. A test fails when it is in neither.

use crate::ebucore::{document, parse};
use crate::error::{Error, Result};
use crate::store::{uuid_of, Store};
use crate::types::people::{Party, Who};
use crate::xml::{attribute_of, children_named, elements_at, tell_others, text_of, Element};
use roxmltree::Node;

const NUMBER: &str = "http://www.w3.org/2001/XMLSchema#integer";
const COUNT: &str = "http://www.w3.org/2001/XMLSchema#nonNegativeInteger";
const DECIMAL: &str = "http://www.w3.org/2001/XMLSchema#double";
const FLOAT: &str = "http://www.w3.org/2001/XMLSchema#float";
const FLAG: &str = "http://www.w3.org/2001/XMLSchema#boolean";

/// The attributes of a type that `term` writes.
const TERM_ATTRIBUTES: [&str; 2] = ["typeLabel", "typeLink"];

/// Gives a property with text.
fn text_property(name: &str, text: Option<String>) -> Option<Element> {
    text.map(|text| Element::new(&format!("ec:{name}")).text(&text))
}

/// Gives a property with a value of this type.
fn typed_property(name: &str, kind: &str, text: Option<String>) -> Option<Element> {
    text_property(name, text).map(|element| element.attribute("rdf:datatype", Some(kind)))
}

/// Gives a property that points to something else by its link.
fn link_property(name: &str, link: Option<String>) -> Option<Element> {
    link.map(|link| Element::new(&format!("ec:{name}")).attribute("rdf:resource", Some(link)))
}

/// Gives a property whose value is a term: its link with its label, or the label alone.
fn term_property(name: &str, node: Option<Node>, prefix: &str) -> Option<Element> {
    let node = node?;
    let (label, link) = (attribute_of(node, &format!("{prefix}Label")), attribute_of(node, &format!("{prefix}Link")));
    match (label, link) {
        (Some(label), Some(link)) => Some(Element::new(&format!("ec:{name}")).child(Element::new("rdf:Description").attribute("rdf:about", Some(link)).child(Element::new("rdfs:label").text(&label)))),
        (label, link) => link_property(name, link).or_else(|| text_property(name, label)),
    }
}

/// Gives a property with something inside.
fn inside(name: &str, object: Element) -> Element {
    Element::new(&format!("ec:{name}")).child(object)
}

/// Starts something of the class `class`. Without a link it has no name of its own.
fn object(class: &str, link: Option<String>) -> Element {
    Element::new(&format!("ec:{class}")).attribute("rdf:about", link)
}

fn first<'node, 'input: 'node>(node: Node<'node, 'input>, name: &'static str) -> Option<Node<'node, 'input>> {
    children_named(node, name).next()
}

fn child_text(node: Node, name: &'static str) -> Option<String> {
    first(node, name).and_then(text_of)
}

fn add_all(object: Element, properties: impl IntoIterator<Item = Option<Element>>) -> Element {
    properties.into_iter().flatten().fold(object, Element::child)
}

/// Gives each child `name`, a text with its language, as the property `property`.
fn texts(node: Node, name: &'static str, property: &str) -> Vec<Option<Element>> {
    children_named(node, name).filter_map(crate::shared::LanguageText::from_xml).map(|text| Some(text.to_xml(&format!("ec:{property}")))).collect()
}

fn agent(property: &str, node: Node, left_out: &mut Vec<String>) -> Option<Element> {
    let what = node.tag_name().name();
    let party = Party::from_xml(node, left_out).map_err(|reason| left_out.push(reason)).ok()?;
    let has_more = [("role", !party.roles.is_empty()), ("type", party.party_type.is_some()), ("type of the name", party.names.iter().any(|name| name.name_type.is_some()))];
    left_out.extend(has_more.into_iter().filter(|(_, is_there)| *is_there).map(|(part, _)| format!("{what}: {part}")));
    let (class, name) = if party.who == Who::Person { ("Person", "personName") } else { ("Organisation", "organisationName") };
    let names = party.names.iter().map(|text| Some(text.line().to_xml(&format!("ec:{name}"))));
    Some(inside(property, add_all(object(class, party.link), names)))
}

/// Gives the countries in these regions, as text or as links.
fn countries(regions: &[Node], property: &str) -> Vec<Option<Element>> {
    regions.iter().flat_map(|region| children_named(*region, "country")).map(|country| term_property(property, Some(country), "type")).collect()
}

fn identifier(node: Node, left_out: &mut Vec<String>) -> Element {
    tell_others(node, "identifier", &[&["identifier"][..], &TERM_ATTRIBUTES[..]].concat(), left_out);
    inside("hasIdentifier", add_all(object("Identifier", None), [text_property("identifierValue", child_text(node, "identifier")), term_property("hasIdentifierType", Some(node), "type")]))
}

/// Gives the loudness of the whole file as that of a programme.
fn loudness(node: Node) -> Element {
    let programme = object("AudioProgramme", None);
    let method = text_property("loudnessMethod", attribute_of(node, "loudnessMethod"));
    let readings = [
        ("integratedLoudness", "loudnessIntegratedLoudness"), ("loudnessRange", "loudnessRange"), ("maxTruePeak", "loudnessMaxTruepeak"), ("maxMomentary", "loudnessMaxMomentary"), ("maxShortTerm", "loudnessMaxShortTerm"),
    ];
    let readings = readings.map(|(element, property)| typed_property(property, FLOAT, child_text(node, element)));
    inside("hasRelatedAudioProgramme", add_all(add_all(programme, [method]), readings))
}

/// Gives the file of the asset.
fn media_resource(node: Node, left_out: &mut Vec<String>) -> Element {
    tell_others(node, "format", &["audioFormat", "audioFormatExtended", "containerFormat", "fileSize", "mimeType", "locator", "duration", "hash", "formatId"], left_out);
    let mut resource = object("MediaResource", attribute_of(node, "formatId"));
    for audio in children_named(node, "audioFormat") {
        let children = ["audioEncoding", "audioTrackConfiguration", "samplingRate", "sampleSize", "sampleType", "bitRate", "bitRateMode", "channels"];
        tell_others(audio, "audioFormat", &children, left_out);
        resource = add_all(resource, [
            term_property("hasAudioEncodingFormat", first(audio, "audioEncoding"), "type"),
            text_property("audioTrackConfiguration", first(audio, "audioTrackConfiguration").and_then(|configuration| attribute_of(configuration, "typeLabel"))),
            typed_property("sampleRate", NUMBER, child_text(audio, "samplingRate")),
            typed_property("sampleSize", NUMBER, child_text(audio, "sampleSize")),
            text_property("sampleType", child_text(audio, "sampleType")),
            typed_property("audioBitRate", COUNT, child_text(audio, "bitRate")),
            text_property("audioBitRateMode", child_text(audio, "bitRateMode")),
            typed_property("audioChannelNumber", COUNT, child_text(audio, "channels")),
        ]);
    }
    for container in children_named(node, "containerFormat") {
        tell_others(container, "containerFormat", &["containerEncoding"], left_out);
        resource = add_all(resource, [term_property("hasContainerEncodingFormat", first(container, "containerEncoding"), "format")]);
    }
    for extended in children_named(node, "audioFormatExtended") {
        let measured = elements_at(extended, &["audioProgramme", "loudnessMetadata"]);
        // The programme, its content and its object are there only because the schema asks for them.
        if attribute_of(extended, "audioFormatExtendedName").as_deref() != Some(crate::types::loudness::NAME_IN_EBUCORE) {
            left_out.push("audioFormatExtended".into());
        } else if attribute_of(extended, "audioFormatExtendedDefinition").is_some() {
            left_out.push("audioFormatExtended: audioFormatExtendedDefinition".into());
        }
        resource = measured.into_iter().map(loudness).fold(resource, Element::child);
    }
    if first(node, "hash").is_some() {
        left_out.push("hash: hashFunction".into());
    }
    let locators = children_named(node, "locator").map(|locator| link_property("hasLocator", text_of(locator)));
    let units = elements_at(node, &["duration", "editUnitNumber"]).into_iter().find_map(text_of);
    let resource = add_all(resource, [
        typed_property("durationEditUnits", COUNT, units),
        typed_property("fileSize", DECIMAL, child_text(node, "fileSize")),
        text_property("hasMimeType", first(node, "mimeType").and_then(|mime_type| attribute_of(mime_type, "typeLabel"))),
        text_property("hashValue", elements_at(node, &["hash", "hashValue"]).into_iter().find_map(text_of)),
    ]);
    inside("isInstantiatedBy", add_all(resource, locators))
}

/// Gives a set of rights.
fn rights(node: Node, left_out: &mut Vec<String>) -> Element {
    // rightsClearanceFlag: the ontology and the schema give it opposite meanings, so it is not carried over.
    tell_others(node, "rights", &[&["rights", "rightsLink", "rightsHolder", "coverage"][..], &TERM_ATTRIBUTES[..], &["rightsID"]].concat(), left_out);
    let period = elements_at(node, &["coverage", "temporal", "PeriodOfTime"]).into_iter().next();
    // A date with its time when both are there, as ISO (International Organization for Standardization) 8601 joins them.
    let moment = |date: &str, time: &str| {
        let date = attribute_of(period?, date)?;
        Some(attribute_of(period?, time).map_or(date.clone(), |time| format!("{date}T{time}")))
    };
    let mut set = object("Rights", attribute_of(node, "rightsID"));
    set = add_all(set, texts(node, "rights", "rightsExpression"));
    set = add_all(set, [
        term_property("rightsType", Some(node), "type"),
        link_property("rightsLink", child_text(node, "rightsLink")),
        text_property("rightsStartDateTime", moment("startDate", "startTime")),
        text_property("rightsEndDateTime", moment("endDate", "endTime")),
    ]);
    set = add_all(set, countries(&elements_at(node, &["coverage", "spatial", "location", "region"]), "rightsTerritoryIncludes"));
    let holders: Vec<Option<Element>> = children_named(node, "rightsHolder").map(|holder| agent("hasRightsHolder", holder, left_out)).collect();
    inside("isCoveredBy", add_all(set, holders))
}

/// Gives a publication, or a planned one, of the asset `asset`.
fn publication_event(node: Node, asset: &str, start: &str, left_out: &mut Vec<String>) -> Element {
    let children = ["publicationDate", "publicationTime", "publicationDuration", "scheduleDate", "publicationService", "publicationMedium", "publicationChannel", "publicationRegion", "relatedPublicationEvent"];
    tell_others(node, "publicationEvent", &[&children[..], &["publicationEventId", "publicationEventName", "firstShowing", "live", "free", "formatIdRef", "rightsIDRefs"][..]].concat(), left_out);
    let date = child_text(node, "publicationDate");
    let moment = date.map(|date| child_text(node, "publicationTime").map_or(date.clone(), |time| format!("{date}T{time}")));
    let is_set = |property: &str| typed_property(property, FLAG, attribute_of(node, property));
    let mut event = add_all(object("PublicationEvent", attribute_of(node, "publicationEventId")), [
        text_property("publicationEventName", attribute_of(node, "publicationEventName")),
        text_property(start, moment),
        text_property("publicationDuration", child_text(node, "publicationDuration")),
        text_property("publicationScheduleDate", child_text(node, "scheduleDate")),
        is_set("firstShowing"),
        is_set("live"),
        is_set("free"),
        link_property("publishes", Some(asset.to_string())),
        link_property("playsOut", attribute_of(node, "formatIdRef")),
        text_property("hasPublicationMedium", child_text(node, "publicationMedium")),
        text_property("isReleasedBy", first(node, "publicationService").and_then(|service| child_text(service, "publicationServiceName"))),
    ]);
    for outlet in ["publicationService", "publicationMedium"] {
        children_named(node, outlet).for_each(|found| tell_others(found, outlet, &["publicationServiceName"], left_out));
    }
    if let Some(channel) = first(node, "publicationChannel") {
        let named = text_property("publicationChannelName", text_of(channel));
        let kind = term_property("publicationChannelType", Some(channel), "type");
        event.push(inside("hasRelatedPublicationChannel", add_all(object("PublicationChannel", attribute_of(channel, "publicationChannelId")), [named, kind])));
    }
    event = add_all(event, countries(&elements_at(node, &["publicationRegion"]), "hasPublicationRegion"));
    let references = |text: Option<String>, property: &str| text.unwrap_or_default().split_whitespace().map(|link| link_property(property, Some(link.into()))).collect::<Vec<_>>();
    event = add_all(event, references(attribute_of(node, "rightsIDRefs"), "isCoveredBy"));
    let related = children_named(node, "relatedPublicationEvent").map(|related| link_property("hasRelatedPublicationEvent", attribute_of(related, "publicationEventId")));
    inside("hasPublicationEvent", add_all(event, related))
}

fn rating(node: Node, left_out: &mut Vec<String>) -> Element {
    let is_score = node.tag_name().name() == "rating";
    let children = ["ratingValue", "ratingScaleMaxValue", "ratingScaleMinValue", "ratingProvider"];
    tell_others(node, node.tag_name().name(), &[&children[..], &TERM_ATTRIBUTES[..], &["ratingSystem", "ratingEnvironment", "reason"]].concat(), left_out);
    let mut rating = add_all(object(if is_score { "Rating" } else { "AudienceRating" }, None), texts(node, "ratingValue", "ratingValue"));
    rating = add_all(rating, [
        text_property("ratingScaleMin", child_text(node, "ratingScaleMinValue")),
        text_property("ratingScaleMax", child_text(node, "ratingScaleMaxValue")),
        term_property("ratingType", Some(node), "type"),
        text_property("ratingSystemName", attribute_of(node, "ratingSystem")),
        text_property("ratingSystemEnvironment", attribute_of(node, "ratingEnvironment")),
        text_property("ratingDescription", attribute_of(node, "reason")),
    ]);
    let provider = first(node, "ratingProvider").and_then(|provider| agent("hasRatingProvider", provider, left_out));
    inside("hasRating", add_all(rating, [provider]))
}

/// Gives the asset, and beside it the plan of its publications: the ontology has no property from the one to the other.
fn editorial_object(core: Node, asset: &str, left_out: &mut Vec<String>) -> Vec<Element> {
    let mut content = object("EditorialObject", Some(asset.to_string()));
    let mut plan = object("PublicationPlan", None);
    let mut has_plan = false;
    for node in core.children().filter(Node::is_element) {
        match node.tag_name().name() {
            name @ ("title" | "alternativeTitle") => {
                tell_others(node, name, &["title"], left_out);
                content = add_all(content, texts(node, "title", name));
            }
            "identifier" => content.push(identifier(node, left_out)),
            "format" => content.push(media_resource(node, left_out)),
            "rights" => content.push(rights(node, left_out)),
            "publicationHistory" => {
                let events = children_named(node, "publicationEvent").map(|event| publication_event(event, asset, "publicationStartDateTime", left_out));
                content.push(inside("hasPublicationHistory", events.fold(object("PublicationHistory", None), Element::child)));
            }
            "planning" => {
                has_plan = true;
                plan = children_named(node, "publicationEvent").map(|event| publication_event(event, asset, "publishedStartDateTime", left_out)).fold(plan, Element::child);
            }
            "rating" | "audienceRating" => content.push(rating(node, left_out)),
            other if groups::reads(other) => {}
            other => left_out.push(other.to_string()),
        }
    }
    content = groups::properties(core, left_out).into_iter().fold(content, Element::child);
    std::iter::once(content).chain(has_plan.then_some(plan)).collect()
}

/// Writes this EBUCore document as linked data.
fn linked_data(text: &str, asset: &str) -> Result<String> {
    let parsed = parse(text).map_err(|error| Error::Storage(format!("the document of the asset cannot be read: {error}")))?;
    let main = parsed.root_element();
    let mut left_out = Vec::new();
    let mut objects = first(main, "coreMetadata").map(|core| editorial_object(core, asset, &mut left_out)).unwrap_or_default();
    if first(main, "metadataProvider").is_some() {
        left_out.push("metadataProvider".into());
    }
    if let Some(content) = objects.first_mut() {
        let modified = attribute_of(main, "dateLastModified").zip(attribute_of(main, "timeLastModified")).map(|(date, time)| format!("{date}T{time}"));
        text_property("dateModified", modified).into_iter().for_each(|modified| content.push(modified));
    }
    let root = Element::new("rdf:RDF")
        .attribute("xmlns:rdf", Some("http://www.w3.org/1999/02/22-rdf-syntax-ns#"))
        .attribute("xmlns:rdfs", Some("http://www.w3.org/2000/01/rdf-schema#"))
        .attribute("xmlns:dc", Some("http://purl.org/dc/elements/1.1/"))
        .attribute("xmlns:ec", Some("http://www.ebu.ch/metadata/ontologies/ebucore/ebucore#"));
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    objects.into_iter().fold(root, Element::child).write(&mut out);
    left_out.sort_unstable();
    left_out.dedup();
    if !left_out.is_empty() {
        // Two hyphens would end the comment.
        out.push_str(&format!("\n<!-- In the EBUCore document and not here: {} -->", left_out.join("; ").replace("--", "- -")));
    }
    out.push('\n');
    Ok(out)
}

impl Store {
    /// Gives the EBUCore document of the asset as linked data (RDF in XML).
    pub fn ebucore_linked_data(&self, uuid: &str) -> Result<String> {
        let uuid = uuid_of(uuid)?;
        let text = self.read(|transaction| document(transaction, &uuid, None))?;
        linked_data(&text, &format!("urn:uuid:{uuid}"))
    }
}

#[path = "linked_data_groups.rs"]
pub(crate) mod groups;

#[cfg(test)]
#[path = "linked_data_tests.rs"]
mod tests;
