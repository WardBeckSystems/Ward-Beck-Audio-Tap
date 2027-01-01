// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every field of every data type has a tier (WardBeckSystems/WBSps.ca-Site-building-tools#161). A deserializer that answers every question of a
//! structure finds its fields, so a new one is found here without a word about it anywhere.

use crate::types::formats::AttributeValue;
use crate::types::loudness::Reading;
use crate::types::DATA_TYPES;
use serde::de::value::Error;
use serde::de::{DeserializeSeed, Deserializer, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess, Visitor};
use serde_json::{json, Value};
use wbs_audio_definition_model::Position;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// How often each data type is read. Each time another variant of every enumeration is chosen: more than any of them has.
const ROUNDS: usize = 12;
/// Good for every text that is checked while it is read.
const TEXT: &str = "019b7212-0000-7000-8000-000000000001";

/// Gives a value to a structure, and notes the path of each field that the structure asks for.
#[derive(Clone)]
pub(crate) struct Tracer {
    path: String,
    round: usize,
    found: Rc<RefCell<BTreeSet<String>>>,
}

impl Tracer {
    /// Notes the field `name` and gives the deserializer of its value.
    fn inside(&self, name: &str) -> Tracer {
        let path = if self.path.is_empty() { name.into() } else { format!("{}.{name}", self.path) };
        self.found.borrow_mut().insert(path.clone());
        Tracer { path, ..self.clone() }
    }
}

macro_rules! give {
    ($($method:ident $visit:ident $value:expr;)*) => {
        $(fn $method<Kind: Visitor<'de>>(self, visitor: Kind) -> Result<Kind::Value, Error> { visitor.$visit($value) })*
    };
}

/// The method for a list. Its name is that of serde, and is given from outside, because the naming rule of this repository does not know it.
macro_rules! list_method {
    ($method:ident) => {
        fn $method<Kind: Visitor<'de>>(self, visitor: Kind) -> Result<Kind::Value, Error> {
            visitor.visit_seq(One(Some(self)))
        }
    };
}

impl<'de> Deserializer<'de> for Tracer {
    type Error = Error;

    give! {
        deserialize_bool visit_bool true;
        deserialize_i64 visit_i64 1;
        deserialize_u16 visit_u16 1;
        deserialize_u32 visit_u32 1;
        deserialize_f64 visit_f64 1.0;
        deserialize_str visit_str TEXT;
        deserialize_string visit_str TEXT;
    }

    /// The structures that look at the whole value before they choose: their fields cannot be found, so each has its own check here.
    fn deserialize_any<Kind: Visitor<'de>>(self, visitor: Kind) -> Result<Kind::Value, Error> {
        let value = if ["integrated_loudness", "loudness_range", "true_peak", "maximum_momentary", "maximum_short_term"].contains(&self.path.as_str()) {
            for name in fields_of_a_reading(&Reading::NotMeasured { reason: String::new() }) {
                self.inside(name);
            }
            json!({"state": "not_measured", "reason": "a test"})
        } else if self.path.ends_with("object.position") {
            let polar = Position::Polar { azimuth: 0.0, elevation: 0.0, distance: None };
            for name in fields_of_a_position(&polar) {
                self.inside(name);
            }
            json!(polar)
        } else if self.path.ends_with("attributes.value") {
            has_no_fields(&AttributeValue::Boolean(true));
            json!(true)
        } else {
            panic!("{}: this enumeration needs a check of its own here", self.path)
        };
        value.deserialize_any(visitor).map_err(|error: serde_json::Error| serde::de::Error::custom(error))
    }

    fn deserialize_option<Kind: Visitor<'de>>(self, visitor: Kind) -> Result<Kind::Value, Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<Kind: Visitor<'de>>(self, _name: &'static str, visitor: Kind) -> Result<Kind::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    list_method! { deserialize_seq }

    fn deserialize_struct<Kind: Visitor<'de>>(self, _name: &'static str, fields: &'static [&'static str], visitor: Kind) -> Result<Kind::Value, Error> {
        visitor.visit_map(Fields { tracer: self, fields: fields.iter(), value: None })
    }

    fn deserialize_enum<Kind: Visitor<'de>>(self, _name: &'static str, variants: &'static [&'static str], visitor: Kind) -> Result<Kind::Value, Error> {
        let variant = variants[self.round % variants.len()];
        visitor.visit_enum(Variant { tracer: self, variant })
    }

    serde::forward_to_deserialize_any! { i8 i16 i32 u8 u64 f32 char bytes byte_buf unit unit_struct tuple tuple_struct map identifier ignored_any }
}

/// A list of one value.
struct One(Option<Tracer>);

impl<'de> SeqAccess<'de> for One {
    type Error = Error;

    fn next_element_seed<Seed: DeserializeSeed<'de>>(&mut self, seed: Seed) -> Result<Option<Seed::Value>, Error> {
        self.0.take().map(|tracer| seed.deserialize(tracer)).transpose()
    }
}

/// Every field of a structure, once.
struct Fields {
    tracer: Tracer,
    fields: std::slice::Iter<'static, &'static str>,
    value: Option<Tracer>,
}

impl<'de> MapAccess<'de> for Fields {
    type Error = Error;

    fn next_key_seed<Seed: DeserializeSeed<'de>>(&mut self, seed: Seed) -> Result<Option<Seed::Value>, Error> {
        let Some(name) = self.fields.next() else { return Ok(None) };
        self.value = Some(self.tracer.inside(name));
        seed.deserialize((*name).into_deserializer()).map(Some)
    }

    fn next_value_seed<Seed: DeserializeSeed<'de>>(&mut self, seed: Seed) -> Result<Seed::Value, Error> {
        seed.deserialize(self.value.take().unwrap())
    }
}

/// One variant of an enumeration. Only one that holds something is a field.
struct Variant {
    tracer: Tracer,
    variant: &'static str,
}

impl<'de> EnumAccess<'de> for Variant {
    type Error = Error;
    type Variant = Variant;

    fn variant_seed<Seed: DeserializeSeed<'de>>(self, seed: Seed) -> Result<(Seed::Value, Variant), Error> {
        Ok((seed.deserialize(self.variant.into_deserializer())?, self))
    }
}

impl<'de> VariantAccess<'de> for Variant {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        Ok(())
    }

    fn newtype_variant_seed<Seed: DeserializeSeed<'de>>(self, seed: Seed) -> Result<Seed::Value, Error> {
        seed.deserialize(self.tracer.inside(self.variant))
    }

    fn tuple_variant<Kind: Visitor<'de>>(self, _length: usize, _visitor: Kind) -> Result<Kind::Value, Error> {
        panic!("{}: a variant with several values has no names for them", self.tracer.path)
    }

    fn struct_variant<Kind: Visitor<'de>>(self, fields: &'static [&'static str], visitor: Kind) -> Result<Kind::Value, Error> {
        self.tracer.inside(self.variant).deserialize_struct(self.variant, fields, visitor)
    }
}

/// A new field of `Reading` does not compile here: then add it to the list, and to `READING` in types/loudness.rs.
fn fields_of_a_reading(reading: &Reading) -> [&'static str; 4] {
    match reading {
        Reading::Measured { value: _, unit: _ } | Reading::MinusInfinity { unit: _ } | Reading::NotMeasured { reason: _ } => ["state", "value", "unit", "reason"],
    }
}

/// A new field of `Position` does not compile here: then add it to the list, and to `POSITION` in
/// types/audio_definition_model.rs.
fn fields_of_a_position(position: &Position) -> [&'static str; 6] {
    match position {
        Position::Polar { azimuth: _, elevation: _, distance: _ } | Position::Cartesian { right: _, front: _, up: _ } => ["azimuth", "elevation", "distance", "right", "front", "up"],
    }
}

/// A new form of `AttributeValue` does not compile here: only one with fields needs a tier.
fn has_no_fields(value: &AttributeValue) {
    match value {
        AttributeValue::Boolean(_) | AttributeValue::Integer(_) | AttributeValue::Number(_) | AttributeValue::Text(_) => {}
    }
}

#[test]
fn every_field_of_every_data_type_has_a_tier() {
    for data_type in DATA_TYPES {
        let found = Rc::new(RefCell::new(BTreeSet::new()));
        for round in 0..ROUNDS {
            (data_type.trace)(Tracer { path: String::new(), round, found: found.clone() }).unwrap_or_else(|error| panic!("{}: {error}", data_type.name));
        }
        let (found, listed) = (found.take(), data_type.every_field());
        let named: BTreeSet<String> = listed.iter().map(|(path, _)| path.clone()).collect();
        let missing: Vec<_> = found.difference(&named).collect();
        assert!(missing.is_empty(), "{}: these fields have no tier; add them to its FIELDS: {missing:?}", data_type.name);
        let gone: Vec<_> = named.difference(&found).collect();
        assert!(gone.is_empty(), "{}: FIELDS has what the structure does not have: {gone:?}", data_type.name);
        assert_eq!(named.len(), listed.len(), "{}: a field is there twice", data_type.name);
        assert_eq!(listed.iter().map(|(_, tier)| *tier).min(), Some(data_type.tier), "{}: TIER is the lowest tier of its fields", data_type.name);
    }
}

/// A stack is no data type, and a person makes and changes one (#158): each of its fields has the descriptive tier.
#[test]
fn every_field_of_a_stack_has_a_tier() {
    let found = Rc::new(RefCell::new(BTreeSet::new()));
    for round in 0..ROUNDS {
        serde::Deserialize::deserialize(Tracer { path: String::new(), round, found: found.clone() }).map(|_: crate::Stack| ()).unwrap();
    }
    let listed = crate::fields_of_a_stack();
    // The place of a member has its own action, and is in the answers.
    let named: BTreeSet<String> = listed.iter().map(|(path, _)| path.clone()).filter(|path| path != "members.place").collect();
    assert_eq!((found.take(), listed.len()), (named, 11));
    assert!(listed.iter().all(|(_, tier)| *tier == crate::Tier::Descriptive));
}

/// What the issue names: timecode and rights are not for everybody.
#[test]
fn every_timecode_is_technical_and_everything_about_rights_has_its_tier() {
    use crate::Tier;
    let mut timecodes = 0;
    for data_type in DATA_TYPES {
        for (path, tier) in data_type.every_field() {
            if path.contains("timecode") {
                assert_eq!(tier, Tier::Technical, "{}.{path}", data_type.name);
                timecodes += 1;
            }
            if data_type.name == "rights" || path.contains("rights") {
                assert_eq!(tier, Tier::Rights, "{}.{path}", data_type.name);
            }
            if data_type.name == "formats" || data_type.name == "loudness" {
                assert_eq!(tier, Tier::Technical, "{}.{path}", data_type.name);
            }
        }
    }
    assert_eq!(timecodes, 4 * 6, "the timecode and its five fields, in events, parts, text lines and equipment");
    // A field that nobody listed is closed.
    let value: Value = json!({"kind": "main", "invented": 1});
    let titles = &DATA_TYPES[0];
    assert_eq!(crate::fields::changed_tiers(titles.fields, titles.tier, None, Some(&value))[1], (Tier::Rights, "invented".into()));
}
