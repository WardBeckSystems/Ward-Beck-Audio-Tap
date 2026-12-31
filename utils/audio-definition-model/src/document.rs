// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The document in the `axml` chunk: the Audio Definition Model with everything around it.
//!
//! Where the layout comes from: the chunk holds XML (Extensible Markup Language) in UTF-8 (ITU-R BS.2088-2 section 5);
//! all the elements of the model are inside one `audioFormatExtended` (ITU-R BS.2076-3 section 5.12); a new document has
//! the EBUCore (core metadata set of the European Broadcasting Union) elements around it that ITU-R BS.2088-2 section 11 shows. A document that
//! was read keeps its own.

use crate::elements::{ChannelFormat, Content, Object, PackFormat, Programme, StreamFormat, TrackFormat, TrackUnique};
use crate::identifier::{Identifier, IdentifierKind};
use crate::xml::{read_document, write_document, Element, Node};

/// The element that holds the model.
const MODEL_ELEMENT: &str = "audioFormatExtended";
/// The namespace in ITU-R BS.2088-2 section 11.
const CORE_NAMESPACE: &str = "urn:ebu:metadata-schema:ebuCore_2015";
/// The editions of ITU-R BS.2076 that this crate writes. Edition 3 is written only when the document uses a part that came with it.
/// Why: the EBU (European Broadcasting Union) renderer 2.1.0 reads up to edition 2.
const EDITION_2: &str = "ITU-R_BS.2076-2";
const EDITION_3: &str = "ITU-R_BS.2076-3";
/// The elements in `audioFormatExtended` that came with edition 3 (sections 5.10 and 5.11).
const NEW_IN_EDITION_3: [&str; 2] = ["profileList", "tagList"];

/// One thing inside `audioFormatExtended`.
#[derive(Clone, Debug, PartialEq)]
enum Member {
    Programme(Programme),
    Content(Content),
    Object(Object),
    PackFormat(PackFormat),
    ChannelFormat(ChannelFormat),
    StreamFormat(StreamFormat),
    TrackFormat(TrackFormat),
    TrackUnique(TrackUnique),
    /// An element that this crate does not know, a comment, or white space.
    Other(Node),
}

/// The Audio Definition Model of a file: the elements of `audioFormatExtended`, in the order of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioFormatExtended {
    /// The element itself, with its attributes and without its content.
    shell: Element,
    members: Vec<Member>,
}

/// Adds the list of one type of element, and how one is added to it.
macro_rules! members {
    ($($type:ident, $list:ident, $list_to_change:ident, $add:ident;)+) => {
        impl AudioFormatExtended {
            $(
                pub fn $list(&self) -> impl Iterator<Item = &$type> {
                    self.members.iter().filter_map(|member| match member { Member::$type(element) => Some(element), _ => None })
                }

                pub fn $list_to_change(&mut self) -> impl Iterator<Item = &mut $type> {
                    self.members.iter_mut().filter_map(|member| match member { Member::$type(element) => Some(element), _ => None })
                }

                /// Adds the element after the last one of its type, or at the end.
                pub fn $add(&mut self, element: $type) {
                    let after_last = self.members.iter().rposition(|member| matches!(member, Member::$type(_))).map_or(self.members.len(), |last| last + 1);
                    self.members.insert(after_last, Member::$type(element));
                }
            )+

            /// Makes the typed member of `element`, whose name has the prefix of the shell.
            fn typed(element: Element) -> Member {
                match element.local_name() {
                    $($type::XML_NAME => Member::$type($type::from_element(element)),)+
                    _ => Member::Other(Node::Element(element)),
                }
            }

            fn node(member: &Member) -> Node {
                match member {
                    $(Member::$type(element) => Node::Element(element.element().clone()),)+
                    Member::Other(node) => node.clone(),
                }
            }
        }
    };
}

members!(
    Programme, programmes, programmes_to_change, add_programme;
    Content, contents, contents_to_change, add_content;
    Object, objects, objects_to_change, add_object;
    PackFormat, pack_formats, pack_formats_to_change, add_pack_format;
    ChannelFormat, channel_formats, channel_formats_to_change, add_channel_format;
    StreamFormat, stream_formats, stream_formats_to_change, add_stream_format;
    TrackFormat, track_formats, track_formats_to_change, add_track_format;
    TrackUnique, tracks, tracks_to_change, add_track;
);

impl Default for AudioFormatExtended {
    fn default() -> Self {
        AudioFormatExtended { shell: Element::new(MODEL_ELEMENT).with_attribute("version", EDITION_2), members: Vec::new() }
    }
}

impl AudioFormatExtended {
    fn from_element(mut element: Element) -> AudioFormatExtended {
        let prefix = element.prefix().to_string();
        let members = std::mem::take(&mut element.children).into_iter().map(|child| match child {
            Node::Element(child) if child.prefix() == prefix => AudioFormatExtended::typed(child),
            other => Member::Other(other),
        });
        AudioFormatExtended { members: members.collect(), shell: element }
    }

    /// Gives the whole model as one element `audioFormatExtended`, for a program that writes it into a document of its own.
    pub fn to_element(&self) -> Element {
        let mut element = self.shell.clone();
        element.children = self.members.iter().map(AudioFormatExtended::node).collect();
        element
    }

    /// Gives the edition that the document says it follows. None: section 5.12.2 says to take edition 0.
    pub fn version(&self) -> Option<&str> {
        self.shell.attribute("version")
    }

    /// Gives the elements that have no type here, such as `tagList`.
    pub fn other_elements(&self) -> impl Iterator<Item = &Element> {
        self.members.iter().filter_map(|member| match member {
            Member::Other(Node::Element(element)) => Some(element),
            _ => None,
        })
    }

    /// Adds an element that has no type here. The version becomes edition 3 when the element came with it.
    pub fn add_other(&mut self, element: Element) {
        if NEW_IN_EDITION_3.contains(&element.local_name()) {
            self.shell.set_attribute("version", EDITION_3);
        }
        self.members.push(Member::Other(Node::Element(element)));
    }

    /// Gives all the typed elements as XML, for a check that is the same for each.
    pub(crate) fn typed_elements(&self) -> Vec<Element> {
        let typed = self.members.iter().filter(|member| !matches!(member, Member::Other(_)));
        typed.filter_map(|member| if let Node::Element(element) = AudioFormatExtended::node(member) { Some(element) } else { None }).collect()
    }

    pub fn pack_format(&self, identifier: &Identifier) -> Option<&PackFormat> {
        self.pack_formats().find(|pack| pack.identifier().as_ref() == Some(identifier))
    }

    pub fn track(&self, identifier: &Identifier) -> Option<&TrackUnique> {
        self.tracks().find(|track| track.identifier().as_ref() == Some(identifier))
    }

    /// Gives who and what each object was declared as: the tags of ITU-R BS.2076-3 section 5.11 on `object`, by their class.
    pub fn tags_of(&self, object: &Identifier) -> Vec<(String, String)> {
        let groups = self.other_elements().filter(|element| element.local_name() == "tagList").flat_map(|list| list.named("tagGroup"));
        let of_object = groups.filter(|group| group.named("audioObjectIDRef").any(|reference| Identifier::read_kind(&reference.text(), IdentifierKind::Object).as_ref() == Ok(object)));
        of_object.flat_map(|group| group.named("tag")).map(|tag| (tag.attribute("class").unwrap_or_default().to_string(), tag.text())).collect()
    }
}

/// The document of an `axml` chunk. The model in it can be read, changed or replaced, and the rest stays as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    /// The document, with an empty text in the place of the model.
    nodes: Vec<Node>,
    /// Where that place is: the number of the child at each depth.
    place: Vec<usize>,
    model: Option<AudioFormatExtended>,
}

/// Finds the places of all the elements of the model.
fn find_models(nodes: &[Node], place: &mut Vec<usize>, found: &mut Vec<Vec<usize>>) {
    for (number, node) in nodes.iter().enumerate() {
        let Node::Element(element) = node else { continue };
        place.push(number);
        if element.local_name() == MODEL_ELEMENT {
            found.push(place.clone());
        } else {
            find_models(&element.children, place, found);
        }
        place.pop();
    }
}

/// Gives the node at `place`.
fn node_at<'tree>(nodes: &'tree mut [Node], place: &[usize]) -> Option<&'tree mut Node> {
    let (first, rest) = place.split_first()?;
    match nodes.get_mut(*first)? {
        node if rest.is_empty() => Some(node),
        Node::Element(element) => node_at(&mut element.children, rest),
        _ => None,
    }
}

impl Document {
    /// Makes a document for `model` alone.
    pub fn new(model: AudioFormatExtended) -> Document {
        let mut document = Document { nodes: Vec::new(), place: Vec::new(), model: None };
        document.set_model(model);
        document
    }

    /// Reads the content of an `axml` chunk. A document without the model is taken: the chunk can hold other metadata.
    pub fn read(bytes: &[u8]) -> Result<Document, String> {
        let mut nodes = read_document(bytes)?;
        let mut found = Vec::new();
        find_models(&nodes, &mut Vec::new(), &mut found);
        if found.len() > 1 {
            return Err(format!("{} elements {MODEL_ELEMENT}, where one is expected", found.len()));
        }
        let place = found.pop().unwrap_or_default();
        let model = node_at(&mut nodes, &place).map(|node| std::mem::replace(node, Node::Text(String::new())));
        let model = model.and_then(|node| if let Node::Element(element) = node { Some(AudioFormatExtended::from_element(element)) } else { None });
        Ok(Document { nodes, place, model })
    }

    /// Gives the model. None: the document holds only other metadata.
    pub fn model(&self) -> Option<&AudioFormatExtended> {
        self.model.as_ref()
    }

    pub fn model_to_change(&mut self) -> Option<&mut AudioFormatExtended> {
        self.model.as_mut()
    }

    /// Puts `model` in the place of the one that is there. When there is none, new elements around it go to the end.
    pub fn set_model(&mut self, model: AudioFormatExtended) {
        if self.model.is_none() {
            self.place = add_core(&mut self.nodes);
            if let Some(node) = node_at(&mut self.nodes, &self.place) {
                *node = Node::Text(String::new());
            }
        }
        let mut element = model.to_element();
        element.indent(self.place.len() - 1);
        self.model = Some(AudioFormatExtended::from_element(element));
    }

    /// Writes the document, in UTF-8.
    pub fn write(&self) -> Vec<u8> {
        let mut nodes = self.nodes.clone();
        if let (Some(model), Some(node)) = (&self.model, node_at(&mut nodes, &self.place)) {
            *node = Node::Element(model.to_element());
        }
        write_document(&nodes).into_bytes()
    }
}

/// Adds the EBUCore elements that hold the model to the end of `nodes`, and gives the place of the model.
fn add_core(nodes: &mut Vec<Node>) -> Vec<usize> {
    let mut core = Element::new("ebuCoreMain").with_attribute("xmlns", CORE_NAMESPACE);
    let mut metadata = Element::new("coreMetadata");
    let mut format = Element::new("format");
    format.children.push(Node::Element(Element::new(MODEL_ELEMENT)));
    metadata.children.push(Node::Element(format));
    core.children.push(Node::Element(metadata));
    core.indent(0);
    if nodes.is_empty() {
        // The line end behind the XML declaration.
        nodes.push(Node::Text("\n".into()));
    }
    nodes.push(Node::Element(core));
    // `indent` puts one text before each element.
    vec![nodes.len() - 1, 1, 1, 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOREIGN: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<m:core xmlns:m=\"urn:one\" xmlns:x=\"urn:two\">\n <m:title>News</m:title>\n <m:audioFormatExtended version=\"ITU-R_BS.2076-9\" x:maker=\"other\">\n  <!-- PROGRAMMES -->\n  <m:audioProgramme audioProgrammeID=\"APR_1001\" audioProgrammeName=\"A\" x:colour=\"red\"><x:note>kept</x:note><m:audioContentIDRef>ACO_1001</m:audioContentIDRef><m:future/></m:audioProgramme>\n  <x:audioObject/>\n  <m:somethingNew level=\"3\"/>\n </m:audioFormatExtended>\n</m:core>";

    #[test]
    fn what_is_not_known_stays_where_it_was() {
        let mut document = Document::read(FOREIGN.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(document.write()).unwrap(), FOREIGN);
        let model = document.model_to_change().unwrap();
        assert_eq!(model.objects().count(), 0, "an element of another namespace is not an object");
        model.programmes_to_change().next().unwrap().set_language("fr");
        model.programmes_to_change().next().unwrap().add_content_reference(&Identifier::read("ACO_1002").unwrap());
        let written = String::from_utf8(document.write()).unwrap();
        let expected = FOREIGN.replace(" x:colour=\"red\"", " x:colour=\"red\" audioProgrammeLanguage=\"fr\"").replace("</m:audioContentIDRef>", "</m:audioContentIDRef><m:audioContentIDRef>ACO_1002</m:audioContentIDRef>");
        assert_eq!(written, expected);
    }

    #[test]
    fn other_metadata_stays_when_the_model_is_added() {
        let mut document = Document::read(b"<other>1</other>").unwrap();
        assert!(document.model().is_none());
        assert_eq!(document.write(), b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><other>1</other>");
        document.set_model(AudioFormatExtended::default());
        let again = Document::read(&document.write()).unwrap();
        assert_eq!(again.model().unwrap().version(), Some(EDITION_2));
        assert!(String::from_utf8(again.write()).unwrap().contains("<other>1</other><ebuCoreMain"));
    }

    #[test]
    fn two_models_are_refused_and_an_empty_chunk_has_none() {
        assert!(Document::read(b"<a><audioFormatExtended/><audioFormatExtended/></a>").unwrap_err().contains("2 elements"));
        assert!(Document::read(b"").unwrap().model().is_none());
    }

    #[test]
    fn a_part_of_edition_3_changes_the_version() {
        let mut model = AudioFormatExtended::default();
        model.add_other(Element::new("somethingElse"));
        assert_eq!(model.version(), Some(EDITION_2));
        model.add_other(Element::new("tagList"));
        assert_eq!(model.version(), Some(EDITION_3));
    }
}
