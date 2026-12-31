// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! XML (Extensible Markup Language) as a tree that keeps all that it read: unknown elements, attributes, comments and
//! the white space between them, in their order.
//!
//! Why a tree of our own: the typed elements (elements.rs) are views of this tree, so what they do not know is still
//! there when the document is written again. The tokens come from quick-xml.
//!
//! A document type definition is refused. Why: it can define entities that grow without end, and no file of audio needs
//! one. Only UTF-8 (Unicode Transformation Format, 8 bits) is read, as ITU-R BS.2088 section 2.1 asks for.

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

/// The most elements inside each other. Why: a damaged or hostile file must not exhaust the stack.
const MOST_DEPTH: usize = 64;

/// One thing inside an element.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Element(Element),
    /// Text, with its entities already replaced.
    Text(String),
    /// Text that stood in a CDATA (character data) section.
    CharacterData(String),
    Comment(String),
    /// A processing instruction, without its marks.
    Instruction(String),
}

/// An element, with its attributes and its content in the order of the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    /// The name as the file has it, with its namespace prefix.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element { name: name.into(), ..Element::default() }
    }

    /// Gives an element that holds only `text`.
    pub fn with_text(name: &str, text: &str) -> Element {
        Element { name: name.into(), attributes: Vec::new(), children: vec![Node::Text(text.into())] }
    }

    /// Adds an attribute to a new element.
    pub fn with_attribute(mut self, name: &str, value: &str) -> Element {
        self.set_attribute(name, value);
        self
    }

    /// Gives the namespace prefix of the name, with its colon. Empty: there is none.
    pub fn prefix(&self) -> &str {
        self.name.find(':').map_or("", |colon| &self.name[..=colon])
    }

    /// Gives the name without its namespace prefix.
    pub fn local_name(&self) -> &str {
        &self.name[self.prefix().len()..]
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(attribute, _)| attribute == name).map(|(_, value)| value.as_str())
    }

    pub fn set_attribute(&mut self, name: &str, value: &str) {
        match self.attributes.iter_mut().find(|(attribute, _)| attribute == name) {
            Some((_, old)) => *old = value.into(),
            None => self.attributes.push((name.into(), value.into())),
        }
    }

    pub fn remove_attribute(&mut self, name: &str) {
        self.attributes.retain(|(attribute, _)| attribute != name);
    }

    /// Gives the text directly in this element, without the white space around it.
    pub fn text(&self) -> String {
        let text: String = self
            .children
            .iter()
            .filter_map(|child| match child {
                Node::Text(text) | Node::CharacterData(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        text.trim().to_string()
    }

    /// Gives all the elements directly in this one.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|child| match child {
            Node::Element(element) => Some(element),
            _ => None,
        })
    }

    /// Tells whether `child` is the element `name` in the namespace prefix of this one.
    fn is_named(&self, child: &Node, name: &str) -> bool {
        matches!(child, Node::Element(element) if element.prefix() == self.prefix() && element.local_name() == name)
    }

    /// Gives the elements `name` directly in this one, with its namespace prefix.
    pub fn named<'tree>(&'tree self, name: &'tree str) -> impl Iterator<Item = &'tree Element> {
        self.elements().filter(move |element| element.prefix() == self.prefix() && element.local_name() == name)
    }

    pub fn first(&self, name: &str) -> Option<&Element> {
        self.elements().find(|element| element.prefix() == self.prefix() && element.local_name() == name)
    }

    pub fn first_to_change(&mut self, name: &str) -> Option<&mut Element> {
        let position = self.children.iter().position(|child| self.is_named(child, name))?;
        match &mut self.children[position] {
            Node::Element(element) => Some(element),
            _ => None,
        }
    }

    /// Removes the elements `name` directly in this one.
    pub fn remove(&mut self, name: &str) {
        let children = std::mem::take(&mut self.children);
        self.children = children.into_iter().filter(|child| !self.is_named(child, name)).collect();
    }

    /// Gives `element`, which has no namespace prefix, the prefix of this one.
    fn adopt(&self, element: &mut Element) {
        if element.prefix().is_empty() {
            element.name = format!("{}{}", self.prefix(), element.name);
        }
        for child in &mut element.children {
            if let Node::Element(child) = child {
                self.adopt(child);
            }
        }
    }

    /// Puts `element` in this one at its place in `order`, a list of names: after the elements of the same or an earlier
    /// name. A name that `order` does not have goes to the end.
    pub fn insert(&mut self, mut element: Element, order: &[&str]) {
        self.adopt(&mut element);
        let rank = |name: &str| order.iter().position(|known| *known == name).unwrap_or(order.len());
        let own_rank = rank(element.local_name());
        let is_earlier = |child: &Node| matches!(child, Node::Element(child) if rank(child.local_name()) <= own_rank);
        let first_later = self.children.iter().position(|child| matches!(child, Node::Element(child) if rank(child.local_name()) > own_rank));
        let position = match self.children.iter().rposition(is_earlier) {
            Some(last_earlier) => last_earlier + 1,
            None => first_later.unwrap_or(self.children.len()),
        };
        self.children.insert(position, Node::Element(element));
    }

    /// Puts `element` in the place of the first element with its name, and removes the others of that name.
    pub fn replace(&mut self, mut element: Element, order: &[&str]) {
        let name = element.local_name().to_string();
        let Some(position) = self.children.iter().position(|child| self.is_named(child, &name)) else { return self.insert(element, order) };
        self.adopt(&mut element);
        self.remove(&name);
        self.children.insert(position, Node::Element(element));
    }

    /// Gives the first element `name` at any depth in this one, whatever its prefix.
    pub fn descendant(&self, name: &str) -> Option<&Element> {
        self.elements().find_map(|child| if child.local_name() == name { Some(child) } else { child.descendant(name) })
    }

    /// Adds line ends and indents to this element, which has none. Why: people read these files too.
    pub fn indent(&mut self, depth: usize) {
        if self.children.is_empty() || self.children.iter().any(|child| matches!(child, Node::Text(_) | Node::CharacterData(_))) {
            return;
        }
        let line = |depth: usize| Node::Text(format!("\n{}", "  ".repeat(depth)));
        let children = std::mem::take(&mut self.children);
        for mut child in children {
            if let Node::Element(element) = &mut child {
                element.indent(depth + 1);
            }
            self.children.extend([line(depth + 1), child]);
        }
        self.children.push(line(depth));
    }

    fn write(&self, text: &mut String) {
        text.push('<');
        text.push_str(&self.name);
        for (name, value) in &self.attributes {
            text.push_str(&format!(" {name}=\""));
            escape(value, true, text);
            text.push('"');
        }
        if self.children.is_empty() {
            return text.push_str("/>");
        }
        text.push('>');
        write_nodes(&self.children, text);
        text.push_str(&format!("</{}>", self.name));
    }
}

/// Tells whether XML 1.0 may hold `letter` at all, even as a reference.
pub fn is_permitted(letter: char) -> bool {
    matches!(letter, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// Adds `value` to `text` with the marks of XML replaced.
fn escape(value: &str, in_attribute: bool, text: &mut String) {
    for letter in value.chars() {
        match letter {
            '&' => text.push_str("&amp;"),
            '<' => text.push_str("&lt;"),
            '>' => text.push_str("&gt;"),
            '"' if in_attribute => text.push_str("&quot;"),
            // A reader changes these into other white space unless they are references.
            '\n' | '\t' if in_attribute => text.push_str(&format!("&#{};", u32::from(letter))),
            '\r' => text.push_str("&#13;"),
            _ => text.push(letter),
        }
    }
}

fn write_nodes(nodes: &[Node], text: &mut String) {
    for node in nodes {
        match node {
            Node::Element(element) => element.write(text),
            Node::Text(value) => escape(value, false, text),
            Node::CharacterData(value) => text.push_str(&format!("<![CDATA[{value}]]>")),
            Node::Comment(value) => text.push_str(&format!("<!--{value}-->")),
            Node::Instruction(value) => text.push_str(&format!("<?{value}?>")),
        }
    }
}

/// Writes `nodes` as a document in UTF-8, with the XML declaration.
pub fn write_document(nodes: &[Node]) -> String {
    let mut text = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    write_nodes(nodes, &mut text);
    text
}

/// The elements that are open while a document is read. The first one stands for the document itself.
struct Builder {
    open: Vec<Element>,
}

impl Builder {
    fn add(&mut self, node: Node) {
        let children = &mut self.open.last_mut().expect("the document itself is always open").children;
        // References split a text in pieces.
        if let (Some(Node::Text(text)), Node::Text(more)) = (children.last_mut(), &node) {
            text.push_str(more);
        } else {
            children.push(node);
        }
    }

    fn open(&mut self, start: &BytesStart) -> Result<(), String> {
        if self.open.len() > MOST_DEPTH {
            return Err(format!("more than {MOST_DEPTH} elements inside each other"));
        }
        self.open.push(element_of(start)?);
        Ok(())
    }

    fn close(&mut self) {
        // The reader has matched the end with its start, so there are at least two.
        let element = self.open.pop().expect("the reader has matched the end with its start");
        self.add(Node::Element(element));
    }

    /// Takes one token. Gives false at the end.
    fn take(&mut self, event: Event) -> Result<bool, String> {
        match event {
            Event::Start(start) => self.open(&start)?,
            Event::Empty(start) => {
                self.open(&start)?;
                self.close();
            }
            Event::End(_) => self.close(),
            Event::Text(text) => self.add(Node::Text(text.xml10_content().into_owned())),
            Event::GeneralRef(reference) => {
                let character = reference.resolve_char_ref().map_err(|error| error.to_string())?;
                let text = character.map(String::from).or_else(|| quick_xml::escape::resolve_predefined_entity(&reference).map(String::from));
                self.add(Node::Text(text.ok_or_else(|| format!("the entity {} is not defined", &*reference))?));
            }
            Event::CData(data) => self.add(Node::CharacterData(data.xml10_content().into_owned())),
            Event::Comment(comment) => self.add(Node::Comment(comment.xml10_content().into_owned())),
            Event::PI(instruction) => self.add(Node::Instruction(instruction.into_inner().into_owned())),
            Event::Decl(declaration) => check_encoding(declaration.encoding().transpose().map_err(|error| error.to_string())?.as_deref())?,
            Event::DocType(_) => return Err("a document type definition is not read".into()),
            Event::Eof => return Ok(false),
        }
        Ok(true)
    }
}

fn check_encoding(encoding: Option<&str>) -> Result<(), String> {
    match encoding {
        Some(name) if !["utf-8", "us-ascii"].contains(&name.to_ascii_lowercase().as_str()) => Err(format!("the encoding {name} is not read, only UTF-8")),
        _ => Ok(()),
    }
}

fn element_of(start: &BytesStart) -> Result<Element, String> {
    let mut element = Element::new(start.name().as_ref());
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| error.to_string())?;
        let value = attribute.normalized_value(XmlVersion::Implicit1_0).map_err(|error| error.to_string())?;
        element.attributes.push((attribute.key.as_ref().to_string(), value.into_owned()));
    }
    Ok(element)
}

/// Reads a document. Gives the elements at its top, with the comments and the white space around them.
///
/// More than one element at the top is taken: ITU-R BS.2088 section 5.1 lets the chunk hold "XML fragments from more than one
/// Schema". Zero bytes after the end are left out, since some programs fill the chunk with them.
pub fn read_document(bytes: &[u8]) -> Result<Vec<Node>, String> {
    let end = bytes.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1);
    let bytes = bytes[..end].strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes[..end]);
    let text = std::str::from_utf8(bytes).map_err(|error| format!("not UTF-8 after byte {}", error.valid_up_to()))?;
    let mut reader = Reader::from_str(text);
    let mut builder = Builder { open: vec![Element::default()] };
    loop {
        let event = reader.read_event().map_err(|error| format!("at byte {}: {error}", reader.error_position()))?;
        if !builder.take(event).map_err(|error| format!("at byte {}: {error}", reader.buffer_position()))? {
            break;
        }
    }
    match builder.open.as_slice() {
        [document] if document.children.iter().any(|node| matches!(node, Node::Text(text) if !text.trim().is_empty())) => Err("text outside the elements".into()),
        [_] => Ok(builder.open.remove(0).children),
        [.., last] => Err(format!("the element {} has no end", last.name)),
        [] => Err("no document".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(text: &str) -> String {
        let mut written = String::new();
        write_nodes(&read_document(text.as_bytes()).unwrap(), &mut written);
        written
    }

    #[test]
    fn all_that_is_read_is_written() {
        for text in [
            "<a xmlns:x=\"urn:x\" b=\"1 &amp; &quot;2&quot;&#10;\"><!-- note --><x:c/>text &lt; more<![CDATA[<raw>]]><?work now?></a>",
            "\n<one/>\n<two> </two>\n",
            "<a>\u{e9}\u{1F3A7} &#13; line\nline</a>",
        ] {
            assert_eq!(again(text), text);
        }
        assert_eq!(again("<a b='it&apos;s'>&#x41;&amp;</a >"), "<a b=\"it's\">A&amp;</a>");
    }

    #[test]
    fn damaged_documents_are_refused() {
        for (text, reason) in [
            ("<a><b></a>", ""),
            ("<a>", "no end"),
            ("</a>", ""),
            ("<a b=1/>", ""),
            ("<a b=\"1\" b=\"2\"/>", ""),
            ("<a>&unknown;</a>", "not defined"),
            ("<!DOCTYPE a [<!ENTITY b \"c\">]><a>&b;</a>", "document type"),
            ("<?xml version=\"1.0\" encoding=\"UTF-16\"?><a/>", "UTF-16"),
            ("words", "outside"),
            ("<a", ""),
        ] {
            let error = read_document(text.as_bytes()).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
        assert!(read_document(b"<a>\xFF</a>").unwrap_err().contains("not UTF-8"));
        let deep = "<a>".repeat(100_000);
        assert!(read_document(deep.as_bytes()).unwrap_err().contains("inside each other"));
    }

    #[test]
    fn a_new_element_gets_its_place_and_the_prefix() {
        let mut nodes = read_document(b"<m:a><m:one/><other/><m:three/></m:a>").unwrap();
        let Node::Element(element) = &mut nodes[0] else { panic!() };
        let order = ["one", "two", "three"];
        element.insert(Element::with_text("two", "2"), &order);
        element.insert(Element::new("three"), &order);
        element.replace(Element::with_text("one", "1"), &order);
        let mut text = String::new();
        element.write(&mut text);
        assert_eq!(text, "<m:a><m:one>1</m:one><m:two>2</m:two><other/><m:three/><m:three/></m:a>");
    }
}
