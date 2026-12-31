// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The EBUCore data types (EBU (European Broadcasting Union) Tech 3293), one file each. README.md, "CONTRIBUTING: add a data
//! type", shows the steps.

/// Names the file of each data type and puts its structure in the list.
macro_rules! data_types {
    ($($file:ident :: $entry:ident,)*) => {
        $(pub mod $file;)*
        /// Every data type of the catalogue.
        pub static DATA_TYPES: &[crate::entry::DataType] = &[$(crate::entry::DataType::of::<$file::$entry>(),)*];
    };
}

// One line for each data type, under its own comment. The comments stay: with one between any two lines, two branches
// that each add a line merge without a conflict.
data_types! {
    // #171 title, alternativeTitle
    titles::Title,
    // #172 identifier
    identifiers::Identifier,
    // #173 creator, contributor, publisher
    people::Person,
    // #174 subject, topic, theme
    subjects::Subject,
    // #175 description
    descriptions::Description,
    // #176 date
    dates::AssetDate,
    // #177 type
    content_types::ContentType,
    // #178 format: files and audio
    formats::TechnicalFormat,
    // #179 format: audioFormatExtended (inside the parent element of #178)
    audio_definition_model::AudioDeclaration,
    // #180 format: loudness (inside the parent element of #178)
    loudness::Loudness,
    // #181 dc:source
    sources::SourceStatement,
    // #182 language
    languages::Language,
    // #183 relation, isVersionOf, hasPart and the other relations
    relations::Relation,
    // #184 coverage
    coverage::Coverage,
    // #185 rights
    rights::Rights,
    // #186 version
    versions::Version,
    // #187 publicationHistory
    publication_history::Publication,
    // #188 planning
    planning::PlannedEvent,
    // #189 rating, audienceRating
    ratings::Rating,
    // #190 event, action
    events::Event,
    // #191 part
    parts::Part,
    // #192 textLine
    text_lines::TextLine,
    // #193 artefact, costume, food, animal and the stage properties
    equipment::Equipment,
    // #153 the states of an asset, and the legal holds (not in EBUCore)
    lifecycle::LifecycleChange,
    holds::HoldEvent,
    // #151 tempo and key
    music::Music,
    // #194: there is no data type of Ward-Beck extensions. What is not EBUCore goes into no document (README.md,
    // "Vocabularies and extensions"), and the terms are checked in vocabularies.rs.
}
