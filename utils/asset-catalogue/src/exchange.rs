// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What an EBUCore document has beside the data types (EBU (European Broadcasting Union) Tech 3293 annex A and §3.22,
//! WardBeckSystems/WBSps.ca-Site-building-tools#195): who provides it, and the checksum of the audio.
//!
//! - **The provider** is declared once for the whole catalogue. Until then a document has none.
//! - **The checksum** is `format`, `hash`, with its value and its function, as Tech 3293 §3.22 has it for the chunks of a
//!   Broadcast WAVE file. It is that of the audio alone, and stays when the metadata in the file changes. The example in the
//!   standard has spaces in the value; the schema (hexBinary) does not take them, so there are none here.

use crate::error::{refused, Error, Result};
use crate::store::Store;
use crate::types::people::Party;
use crate::write_back;
use crate::xml::{attribute_of, elements_at, is_ebucore, text_of, Element};
use roxmltree::Node;
use rusqlite::{OptionalExtension, Transaction};

/// The tables of this file.
pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/exchange/1.sql")];
/// The identifier of SHA-256 (Secure Hash Algorithm, 256 bits) that the World Wide Web Consortium gives.
const CHECKSUM_LINK: &str = "http://www.w3.org/2001/04/xmlenc#sha256";
pub(crate) const CHECKSUM_NAME: &str = "SHA-256";

/// Gives who provides the documents. None: nobody declared it.
pub(crate) fn provider(transaction: &Transaction) -> Result<Option<Party>> {
    let kept: Option<String> = transaction.query_row("SELECT party FROM metadata_provider", [], |row| row.get(0)).optional()?;
    kept.map(|party| serde_json::from_str(&party).map_err(|error| Error::Storage(format!("the provider cannot be read: {error}")))).transpose()
}

fn checksum_of(transaction: &Transaction, uuid: &str) -> Result<Option<String>> {
    Ok(transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [uuid], |row| row.get(0))?)
}

/// Puts the checksum of the audio into the element `format`. Nothing, when the asset has none.
pub(crate) fn write_checksum(transaction: &Transaction, uuid: &str, core: &mut Element) -> Result<()> {
    let Some(checksum) = checksum_of(transaction, uuid)? else { return Ok(()) };
    let function = Element::new("ebucore:hashFunction")
        .attribute("typeLabel", Some(CHECKSUM_NAME))
        .attribute("typeDefinition", Some("Of the audio data alone: the content of the chunk data"))
        .attribute("typeLink", Some(CHECKSUM_LINK));
    core.child_named("ebucore:format").push(Element::new("ebucore:hash").child(Element::new("ebucore:hashValue").text(&checksum)).child(function));
    Ok(())
}

/// Gives each checksum in `coreMetadata`: its value in small letters without spaces, and the name of its function.
pub(crate) fn checksums_in(core: Node) -> Vec<(String, String)> {
    let hashes = core.children().filter(|child| is_ebucore(*child, "format")).flat_map(|format| elements_at(format, &["hash"]));
    let read = |hash: Node| {
        let value = elements_at(hash, &["hashValue"]).into_iter().filter_map(text_of).flat_map(|text| text.to_ascii_lowercase().chars().collect::<Vec<_>>()).filter(|letter| !letter.is_whitespace()).collect();
        let function = elements_at(hash, &["hashFunction"]).into_iter().find_map(|function| attribute_of(function, "typeLabel")).unwrap_or_default();
        (value, function)
    };
    hashes.map(read).collect()
}

/// Tells what the document says of its provider and its checksum. Neither is taken: a provider is declared here, and a
/// checksum is measured.
pub(crate) fn compare(transaction: &Transaction, uuid: &str, core: Node, not_read: &mut Vec<String>) -> Result<()> {
    let known = checksum_of(transaction, uuid)?;
    for (value, function) in checksums_in(core) {
        not_read.extend(match &known {
            Some(known) if *known == value => None,
            Some(_) if function == CHECKSUM_NAME => Some("format: hash, which is not that of the audio of this asset".to_string()),
            _ => Some(format!("format: hash {function}, which cannot be compared")),
        });
    }
    let main = core.parent().filter(|main| is_ebucore(*main, "ebuCoreMain"));
    let ours = provider(transaction)?.map(|provider| (provider.names, provider.link));
    for named in main.into_iter().flat_map(|main| elements_at(main, &["metadataProvider"])) {
        let name = Party::from_xml(named, &mut Vec::new()).ok().map(|provider| (provider.names, provider.link));
        if name != ours {
            not_read.push("metadataProvider: declare it as the source of the import".into());
        }
    }
    Ok(())
}

impl Store {
    /// Declares who provides the documents of this catalogue. None: nobody. The export files are written again.
    pub fn set_provider(&self, provider: Option<&Party>) -> Result<()> {
        if let Some(provider) = provider {
            provider.check("the provider").map_err(Error::Refused)?;
            if !provider.may_leave() {
                return refused("the provider is in every document: a person must agree to be named there (agreed)");
            }
        }
        self.write(|transaction| {
            transaction.execute("DELETE FROM metadata_provider", [])?;
            if let Some(provider) = provider {
                transaction.execute("INSERT INTO metadata_provider VALUES (1, ?1)", [serde_json::json!(provider).to_string()])?;
            }
            write_back::queue_all(transaction)
        })
    }

    /// Gives who provides the documents. None: nobody declared it.
    pub fn provider(&self) -> Result<Option<Party>> {
        self.read(provider)
    }
}
