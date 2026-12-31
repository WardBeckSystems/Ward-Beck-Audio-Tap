// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A small writer of XML (Extensible Markup Language), and helpers to read it.

use roxmltree::Node;

/// The namespace of the attribute xml:lang.
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";
/// The start of the EBUCore namespace, in small letters. Why the start: older versions add their year to it.
const EBUCORE_NAMESPACE: &str = "urn:ebu:metadata-schema:ebucore";

/// One element to write. Its name has its prefix: `ebucore:title`, `dc:title`.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element { name: name.into(), attributes: Vec::new(), text: String::new(), children: Vec::new() }
    }

    /// Adds an attribute. A value that is absent adds nothing.
    pub fn attribute<Text: ToString>(mut self, name: &str, value: Option<Text>) -> Element {
        self.attributes.extend(value.map(|value| (name.to_string(), value.to_string())));
        self
    }

    pub fn text(mut self, text: &str) -> Element {
        self.text.push_str(text);
        self
    }

    pub fn child(mut self, child: Element) -> Element {
        self.children.push(child);
        self
    }

    pub fn push(&mut self, child: Element) {
        self.children.push(child);
    }

    /// Gives the first child with this name, made when there is none. Why: data types that share a parent element, as
    /// the technical format, the audio definition model and the loudness share `ebucore:format`.
    pub fn child_named(&mut self, name: &str) -> &mut Element {
        let position = self.children.iter().position(|child| child.name == name).unwrap_or_else(|| {
            self.children.push(Element::new(name));
            self.children.len() - 1
        });
        &mut self.children[position]
    }

    /// Writes the element into `out`.
    pub fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (name, value) in &self.attributes {
            out.push_str(&format!(" {name}=\"{}\"", escape(value).replace('"', "&quot;").replace('\n', "&#10;").replace('\t', "&#9;")));
        }
        if self.text.is_empty() && self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        out.push_str(&escape(&self.text));
        for child in &self.children {
            child.write(out);
        }
        out.push_str(&format!("</{}>", self.name));
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\r', "&#13;")
}

/// Tells whether `node` is the EBUCore element `name`, of any version of EBUCore.
pub fn is_ebucore(node: Node, name: &str) -> bool {
    let namespace = node.tag_name().namespace().unwrap_or_default().to_ascii_lowercase();
    node.is_element() && node.tag_name().name() == name && namespace.starts_with(EBUCORE_NAMESPACE)
}

/// Gives the child elements of `node` with this name, of any namespace.
pub fn children_named<'node, 'input: 'node>(node: Node<'node, 'input>, name: &'static str) -> impl Iterator<Item = Node<'node, 'input>> {
    node.children().filter(move |child| child.is_element() && child.tag_name().name() == name)
}

/// Gives the elements at the end of this path of names under `node`, through every element on the way.
pub fn elements_at<'node, 'input: 'node>(node: Node<'node, 'input>, path: &[&'static str]) -> Vec<Node<'node, 'input>> {
    path.iter().fold(vec![node], |around, name| around.into_iter().flat_map(|node| children_named(node, name)).collect())
}

/// Gives all the text in `node`, without the spaces around it. None: there is none.
pub fn text_of(node: Node) -> Option<String> {
    let text: String = node.descendants().filter(Node::is_text).filter_map(|part| part.text()).collect();
    Some(text.trim().to_string()).filter(|text| !text.is_empty())
}

/// Gives an attribute without the spaces around it. None: it is not there or is empty.
pub fn attribute_of(node: Node, name: &str) -> Option<String> {
    node.attribute(name).map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
}

/// Gives the language of `node`: its own xml:lang, or that of the nearest element around it.
pub fn language_of(node: Node) -> Option<String> {
    node.ancestors().find_map(|around| around.attribute((XML_NAMESPACE, "lang"))).map(str::to_string).filter(|language| !language.is_empty())
}

/// Tells which attributes and child elements of `node` are not in `kept`, so that no loss is silent. `type*` in `kept` is
/// each name that starts with `type`. Only names are told and never a value: it can be the name of a person.
pub fn tell_others(node: Node, what: &str, kept: &[&str], not_read: &mut Vec<String>) {
    let is_kept = |name: &str| kept.iter().any(|kept| kept.strip_suffix('*').map_or(*kept == name, |start| name.starts_with(start)));
    let attributes = node.attributes().filter(|attribute| attribute.namespace().is_none()).map(|attribute| attribute.name());
    let elements = node.children().filter(Node::is_element).map(|child| child.tag_name().name());
    let mut lost: Vec<&str> = attributes.chain(elements).filter(|name| !is_kept(name)).collect();
    lost.sort_unstable();
    lost.dedup();
    if !lost.is_empty() {
        not_read.push(format!("{what}: not kept: {}", lost.join(", ")));
    }
}
