// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The EBUCore document of an asset (EBU (European Broadcasting Union) Tech 3293, schema 1.10.1): `ebuCoreMain` with one
//! `coreMetadata`. Each data type writes and reads its own elements; this file puts them together.
//!
//! What belongs to the document and not to a data type is in exchange.rs: who provides it, and the checksum of the audio.
//!
//! The same asset at the same revision, with the same provider, always gives the same text. Why: the write-back then sees that a file has it.

use crate::entry::{DataType, Entry, Tier};
use crate::error::{refused, Error, Result};
use crate::exchange;
use crate::fields::without_tier;
use crate::store::{add_beside, changed, check_edit, role_of, uuid_of, values, Edit, Store};
use crate::types::formats::TechnicalFormat;
use crate::types::DATA_TYPES;
use crate::xml::{is_ebucore, Element};
use roxmltree::Document;
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::Value;

/// The program that writes the documents: the attribute writingLibraryName. The write-back knows its own chunk by it.
pub(crate) const WRITER: &str = "Ward-Beck Audio Tap";
const SCHEMA: &str = "https://www.ebu.ch/metadata/schemas/EBUCore/ebucore.xsd";
const SCHEMA_VERSION: &str = "1.10.1";
/// The most elements and attributes of a document that is read. Why: a damaged or hostile one must not fill the memory.
const MOST_NODES: u32 = 1_000_000;
/// The most declarations of a namespace in it. Why: each element with one gets a copy of all that it inherits.
const MOST_NAMESPACES: usize = 1_000;
/// The most elements inside each other. Why: some readers call themselves for each, and a full stack ends the program.
const MOST_DEPTH: usize = 64;
/// The most values that one import adds or compares: more than the lines of a day of programmes would be.
pub(crate) const MOST_VALUES: usize = 10_000;

/// What came of an import.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Imported {
    pub added: usize,
    /// Values that the asset had already.
    pub known: usize,
    /// What the document has and the catalogue did not take, with the reason.
    pub not_read: Vec<String>,
}

/// Gives the first element of a document: the names of EBUCore and of Dublin Core are known in it.
fn with_namespaces(name: &str) -> Element {
    Element::new(name).attribute("xmlns:ebucore", Some("urn:ebu:metadata-schema:ebucore")).attribute("xmlns:dc", Some("http://purl.org/dc/elements/1.1/"))
}

/// Gives a value as its own document gives it back. Why: a document can say less than the catalogue (nothing in EBUCore
/// says that a person agreed to be named), and a value that comes back from it must not be added a second time.
pub(crate) fn read_back(data_type: &DataType, value: &Value) -> Option<Value> {
    let mut core = with_namespaces("ebucore:coreMetadata");
    (data_type.write_xml)(value, &mut core).ok()?;
    let mut text = String::new();
    core.write(&mut text);
    (data_type.read_xml)(parse(&text).ok()?.root_element(), &mut Vec::new()).into_iter().next()?.ok()
}

/// Writes the document of the asset with these data types. None: all of them. Values that may not leave are left out.
///
/// With a list the document goes into a file, and then no field of the tier `Rights` is in it, whatever the list says: not
/// the rights, and not the names of the rights in a planned or a published event.
pub(crate) fn document(transaction: &Transaction, uuid: &str, data_types: Option<&[String]>) -> Result<String> {
    compose(transaction, uuid, data_types, data_types.is_none_or(|chosen| chosen.iter().any(|name| name == TechnicalFormat::NAME)))
}

/// Writes the document for a sidecar: that of a file, and the checksum of the audio always. Why: it says which audio it is about.
pub(crate) fn sidecar_document(transaction: &Transaction, uuid: &str, data_types: &[String]) -> Result<String> {
    compose(transaction, uuid, Some(data_types), true)
}

fn compose(transaction: &Transaction, uuid: &str, data_types: Option<&[String]>, has_checksum: bool) -> Result<String> {
    role_of(transaction, uuid)?;
    let changed_at: String = transaction.query_row("SELECT changed_at FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0))?;
    let (date, time) = changed_at.split_once('T').unwrap_or_default();
    let mut core = Element::new("ebucore:coreMetadata");
    for data_type in DATA_TYPES {
        for value in (data_type.always)(uuid) {
            (data_type.write_xml)(&value, &mut core)?;
        }
        if data_types.is_some_and(|chosen| !chosen.iter().any(|name| name == data_type.name)) {
            continue;
        }
        for kept in values(transaction, uuid, data_type)? {
            if !(data_type.may_leave)(&kept.value) {
                continue;
            }
            let value = if data_types.is_some() { without_tier(&kept.value, data_type.fields, data_type.tier, Tier::Rights) } else { Some(kept.value) };
            if let Some(value) = value {
                (data_type.write_xml)(&value, &mut core)?;
            }
        }
    }
    if has_checksum {
        exchange::write_checksum(transaction, uuid, &mut core)?;
    }
    let main = with_namespaces("ebucore:ebuCoreMain")
        .attribute("schema", Some(SCHEMA))
        .attribute("version", Some(SCHEMA_VERSION))
        .attribute("dateLastModified", Some(date))
        .attribute("timeLastModified", Some(time))
        .attribute("documentId", Some(format!("urn:uuid:{uuid}")))
        .attribute("writingLibraryName", Some(WRITER))
        .child(core);
    let main = exchange::provider(transaction)?.iter().fold(main, |main, provider| main.child(provider.to_xml("ebucore:metadataProvider")));
    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    main.write(&mut text);
    text.push('\n');
    Ok(text)
}

/// Reads XML (Extensible Markup Language). A document with a DTD (Document Type Definition) is refused, so no entity can grow.
pub(crate) fn parse(text: &str) -> std::result::Result<Document<'_>, String> {
    if text.matches("xmlns").nth(MOST_NAMESPACES).is_some() {
        return Err(format!("it declares more than {MOST_NAMESPACES} namespaces"));
    }
    let options = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: MOST_NODES, ..Default::default() };
    let document = Document::parse_with_options(text, options).map_err(|error| error.to_string())?;
    if is_too_deep(&document) {
        return Err(format!("it has more than {MOST_DEPTH} elements inside each other"));
    }
    Ok(document)
}

/// Tells whether more than MOST_DEPTH elements are inside each other.
fn is_too_deep(document: &Document) -> bool {
    // The element before in the document, and what it is in.
    let mut open = Vec::new();
    for element in document.descendants().filter(|node| node.is_element()) {
        while open.last().is_some_and(|last| Some(*last) != element.parent_element()) {
            open.pop();
        }
        open.push(element);
        if open.len() > MOST_DEPTH {
            return true;
        }
    }
    false
}

impl Store {
    /// Gives the EBUCore document of the asset.
    pub fn ebucore(&self, uuid: &str) -> Result<String> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| document(transaction, &uuid, None))
    }

    /// Gives the EBUCore document of the asset with these data types and no others, for a file or a package that leaves
    /// (WBSps.ca-Site-building-tools#159). Rights are refused: they stay in the catalogue.
    pub fn ebucore_of(&self, uuid: &str, data_types: &[String]) -> Result<String> {
        let uuid = uuid_of(uuid)?;
        for name in data_types {
            match DATA_TYPES.iter().find(|data_type| data_type.name == name) {
                None => return refused(format!("no data type {name}")),
                Some(data_type) if data_type.tier == Tier::Rights => return refused(format!("{name} stay in the catalogue")),
                Some(_) => {}
            }
        }
        self.read(|transaction| document(transaction, &uuid, Some(data_types)))
    }

    /// Adds the values in an EBUCore document to the asset. It removes nothing, and the same document twice adds nothing
    /// the second time. A value of a tier that the edit may not change is left out and told.
    pub fn import_ebucore(&self, uuid: &str, text: &str, edit: &Edit) -> Result<(Imported, Value)> {
        let uuid = uuid_of(uuid)?;
        let parsed = parse(text).map_err(|error| Error::Refused(format!("not an EBUCore document: {error}")))?;
        let Some(core) = parsed.descendants().find(|node| is_ebucore(*node, "coreMetadata")) else { return refused("not an EBUCore document: it has no coreMetadata") };
        let mut imported = Imported::default();
        let mut unknown: Vec<&str> = core.children().filter(|node| node.is_element()).map(|node| node.tag_name().name()).filter(|name| !DATA_TYPES.iter().any(|data_type| data_type.elements.contains(name))).collect();
        unknown.sort_unstable();
        unknown.dedup();
        imported.not_read.extend(unknown.iter().map(|name| format!("{name}: not in this catalogue yet")));
        let mut count = 0;
        self.write(|transaction| {
            role_of(transaction, &uuid)?;
            exchange::compare(transaction, &uuid, core, &mut imported.not_read)?;
            for data_type in DATA_TYPES {
                let found = (data_type.read_xml)(core, &mut imported.not_read);
                if found.is_empty() {
                    continue;
                }
                count += found.len();
                if count > MOST_VALUES {
                    return refused(format!("the document has more than {MOST_VALUES} values"));
                }
                match check_edit(transaction, &uuid, data_type, edit) {
                    Err(Error::Refused(reason)) => {
                        // A hold has the same reason for each data type.
                        if !imported.not_read.contains(&reason) {
                            imported.not_read.push(reason);
                        }
                        continue;
                    }
                    result => result?,
                }
                // Read once, and not for each value: the catalogue waits for this import.
                let mut present: Vec<Value> = values(transaction, &uuid, data_type)?.into_iter().map(|kept| kept.value).collect();
                let known: Vec<Value> = present.iter().filter_map(|value| read_back(data_type, value)).collect();
                present.extend((data_type.always)(&uuid));
                for value in found {
                    match value.and_then(|value| Ok(!known.contains(&value) && add_beside(transaction, &uuid, data_type, &value, edit, &mut present)?)) {
                        Ok(true) => imported.added += 1,
                        Ok(false) => imported.known += 1,
                        Err(Error::Refused(reason)) => imported.not_read.push(reason),
                        Err(error) => return Err(error),
                    }
                }
            }
            if imported.added > 0 {
                changed(transaction, &uuid)?;
            }
            Ok(())
        })?;
        Ok((imported, self.asset(&uuid)?))
    }
}
