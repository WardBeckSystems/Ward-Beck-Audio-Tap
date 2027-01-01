// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The scheme files of the EBU (European Broadcasting Union), read from a folder that the operator names.
//!
//! Why a separate file: this is the one place that reads what the EBU publishes, the folder `metadata/cs` of
//! <https://github.com/ebu/ebu_cs>. **The lists are not in this repository and nothing made from them is**: remarks inside
//! most of the files name Creative Commons licences that differ from the licence of their repository. So the operator
//! gets the files, and the program reads them where they are.
//!
//! The files are data. One with a DTD (Document Type Definition) is refused before anything in it is used, so no entity
//! is ever expanded, and nothing is fetched. Of a term only the identifier, the labels, the validity and the deprecation
//! date are taken. What is left out or cleaned is told in a remark, never dropped in silence.

use crate::scheme::{ebu_scheme, term_of, Scheme, Term};
use roxmltree::Node;
use std::path::Path;

/// The namespace of the attribute xml:lang.
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
/// The most files of a folder that are read, and the largest of them in bytes. The folder of the EBU has 82 files, the
/// largest of 1.3 megabytes.
const MOST_FILES: usize = 1_000;
const LARGEST_FILE: u64 = 16 * 1024 * 1024;
/// The character that stands where a program lost one.
const LOST_CHARACTER: char = '\u{FFFD}';

/// What was left out of a file or cleaned in it, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remark {
    /// The name of the file, without its folder.
    pub file: String,
    pub text: String,
}

/// The schemes of a folder, and the remarks of the reading.
pub(crate) struct Read {
    pub schemes: Vec<Scheme>,
    pub remarks: Vec<Remark>,
}

/// The text with each run of white space, line ends and tabs too, as one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text without the marks that a word processor left in it, in RTF (Rich Text Format): `\ul`, `\'86`, `\ulnone`.
fn without_formatting(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(place) = rest.find('\\') {
        clean.push_str(&rest[..place]);
        let after = &rest[place + 1..];
        let code = after.strip_prefix('\'').filter(|code| code.len() >= 2 && code.bytes().take(2).all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        let letters = after.bytes().take_while(u8::is_ascii_lowercase).count();
        rest = match code {
            Some(code) => &code[2..],
            None if letters > 0 => after[letters..].trim_start_matches(|character: char| character.is_ascii_digit()),
            None => {
                clean.push('\\');
                after
            }
        };
    }
    clean.push_str(rest);
    clean
}

/// The Creative Commons licence that the file's own remark names, such as `by-sa/3.0`; empty when it names none.
fn licence_note(content: &str) -> String {
    const START: &str = "creativecommons.org/licenses/";
    let Some(place) = content.find(START) else { return String::new() };
    let after = &content[place + START.len()..];
    let name = after.bytes().take_while(|byte| byte.is_ascii_lowercase() || *byte == b'-').count();
    let version = after[name..].strip_prefix('/').map_or(0, |version| version.bytes().take_while(|byte| byte.is_ascii_digit() || *byte == b'.').count());
    if name == 0 || version == 0 {
        return String::new();
    }
    after[..name + 1 + version].to_owned()
}

/// The text of the first child element with this name, as one line.
fn text_of_child(node: Node, name: &str) -> String {
    node.children().find(|child| child.has_tag_name(name)).and_then(|child| child.text()).map(one_line).unwrap_or_default()
}

/// The labels of one term as `language:text`, each once. A label that is cleaned or left out adds a remark.
fn labels_of(term: Node, identifier: &str, remarks: &mut Vec<String>) -> Vec<String> {
    let mut labels = Vec::new();
    for name in term.children().filter(|child| child.has_tag_name("Name")) {
        let language = one_line(name.attribute((XML_NAMESPACE, "lang")).unwrap_or_default()).to_lowercase();
        let written = one_line(name.text().unwrap_or_default());
        let text = one_line(&without_formatting(&written));
        if text != written {
            remarks.push(format!("term {identifier}: word processor formatting taken out of a label"));
        }
        let label = format!("{language}:{text}");
        if text.contains(LOST_CHARACTER) {
            // What the character was is not known, so the label is not repaired; another language takes its place.
            remarks.push(format!("term {identifier}: the label in language {language} has a lost character, left out"));
        } else if !text.is_empty() && !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// One term, or the reason why nothing names it.
fn term_from(node: Node, depth: usize, remarks: &mut Vec<String>) -> Result<Term, String> {
    let identifier = one_line(node.attribute("termID").unwrap_or_default());
    if identifier.is_empty() {
        return Err("a term has no identifier".into());
    }
    let labels = labels_of(node, &identifier, remarks);
    if labels.is_empty() {
        return Err(format!("term {identifier} has no label"));
    }
    let retired = node.children().filter(|child| child.has_tag_name("ValidityFlag")).any(|flag| one_line(flag.text().unwrap_or_default()) == "0");
    Ok(term_of(identifier, depth, retired, text_of_child(node, "DeprecatedVersionDate"), &labels))
}

/// Appends the terms below one element, in the order of the file, each before its own narrower terms.
fn add_terms(parent: Node, depth: usize, terms: &mut Vec<Term>, remarks: &mut Vec<String>) {
    for node in parent.children().filter(|child| child.has_tag_name("Term")) {
        match term_from(node, depth, remarks) {
            Ok(term) => terms.push(term),
            Err(reason) => remarks.push(reason),
        }
        add_terms(node, depth + 1, terms, remarks);
    }
}

/// Tells whether two terms say the same in every part.
fn is_repeat(left: &Term, right: &Term) -> bool {
    left.identifier == right.identifier && left.depth == right.depth && left.retired == right.retired && left.deprecated_on == right.deprecated_on && left.labels == right.labels
}

/// The terms without the repeats of a whole term, and a remark for each term that was repeated.
///
/// Why: the currency list names the euro once for each country that uses it, and a list to pick from needs it once. A
/// term with the same identifier and a different label, depth or state is not a repeat, and stays.
fn keep_repeats_once(terms: Vec<Term>, remarks: &mut Vec<String>) -> Vec<Term> {
    let mut kept: Vec<(Term, usize)> = Vec::new();
    // By identifier first: a comparison of each term with each other would take minutes for a large list.
    let mut places: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for term in terms {
        let same = places.entry(term.identifier.to_string()).or_default();
        match same.iter().find(|place| is_repeat(&kept[**place].0, &term)) {
            Some(place) => kept[*place].1 += 1,
            None => {
                same.push(kept.len());
                kept.push((term, 1));
            }
        }
    }
    for (term, count) in kept.iter().filter(|(_, count)| *count > 1) {
        remarks.push(format!("term {} is there {count} times with the same label, kept once", term.identifier));
    }
    kept.into_iter().map(|(term, _)| term).collect()
}

/// One scheme from the content of its file, or the reason why the file is left out.
fn scheme_from(file_name: &str, content: &str, remarks: &mut Vec<String>) -> Result<Scheme, String> {
    let options = roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(content, options).map_err(|error| format!("it is not read: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name("ClassificationScheme") {
        return Err("its root element is not ClassificationScheme".into());
    }
    let resource_name = one_line(root.attribute("uri").unwrap_or_default());
    if resource_name.is_empty() {
        return Err("the scheme has no uri".into());
    }
    let mut terms = Vec::new();
    add_terms(root, 0, &mut terms, remarks);
    let terms = keep_repeats_once(terms, remarks);
    let version_date = one_line(root.attribute("versionDate").unwrap_or_default());
    ebu_scheme(file_name, resource_name, version_date, licence_note(content), terms).ok_or_else(|| "its name is not ebu_<name>.xml".into())
}

/// The content of one file as text, or the reason why it is not read.
fn content_of(path: &Path) -> Result<String, String> {
    let length = path.metadata().map_err(|error| error.to_string())?.len();
    if length > LARGEST_FILE {
        return Err(format!("it has {length} bytes, more than {LARGEST_FILE}"));
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "it is not UTF-8 (Unicode Transformation Format, 8 bits)".to_owned())?;
    Ok(text.trim_start_matches('\u{FEFF}').to_owned())
}

/// Reads every file `*.xml` of the folder, in the order of the names. A file that cannot be a scheme is left out with a
/// remark; only a folder that cannot be read is a failure.
pub(crate) fn read_folder(folder: &Path) -> Result<Read, String> {
    let listed = std::fs::read_dir(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let mut names: Vec<String> = listed.filter_map(|entry| entry.ok()?.file_name().into_string().ok()).filter(|name| name.ends_with(".xml")).collect();
    names.sort_unstable();
    if names.len() > MOST_FILES {
        return Err(format!("{}: more than {MOST_FILES} files", folder.display()));
    }
    let mut read = Read { schemes: Vec::new(), remarks: Vec::new() };
    for name in names {
        let mut told = Vec::new();
        match content_of(&folder.join(&name)).and_then(|content| scheme_from(&name, &content, &mut told)) {
            Ok(scheme) => read.schemes.push(scheme),
            Err(reason) => told = vec![format!("left out: {reason}")],
        }
        told.dedup();
        read.remarks.extend(told.into_iter().map(|text| Remark { file: name.clone(), text }));
    }
    Ok(read)
}
