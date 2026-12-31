// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One entry of the as-run log, as it stands in the chain.

use crate::local_time::LocalTime;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wbs_as_run::{Event, Failure, Note};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Started,
    /// Played to its end.
    Ended,
    /// Stopped, and nothing took its place.
    Stopped,
    /// Something else took its place, or it began again.
    Cut,
    /// The Tap stopped while it played.
    ProgramStopped,
    /// It was to be played, and could not be.
    Failed,
    /// The checksum of a file is known now. It says nothing new of the airings.
    Identified,
    /// Notes of a player found no room in the queue: `notes` of them.
    Lost,
}

/// An entry. A value that is not known is absent. An entry of an end says everything of the airing again.
///
/// The name of the file is that in the library of the player, never its whole path. There are no names of people.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub event: EventKind,
    /// The airing: a UUID (Universally Unique Identifier) of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airing: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<String>,
    /// The flow that it was played on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// True: the name was longer than a note holds, and is cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub item_is_cut: bool,
    #[serde(flatten)]
    pub identity: Identity,
    /// Local time with its distance from UTC (Coordinated Universal Time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played_samples: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_samples: Option<u64>,
    /// True: it was played from its start to its end at least once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub played_through: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<u64>,
}

/// Which recording a file is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    /// The UUID that the recorder wrote into the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<Uuid>,
    /// The SHA-256 (Secure Hash Algorithm, 256 bits) of the audio alone, for a WAVE file without a UUID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    /// The SHA-256 of the whole file, for any other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_sha256: Option<String>,
    /// Why there is only the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_identified: Option<String>,
}

impl Identity {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Identity::default()
    }

    pub(crate) fn unknown(reason: impl std::fmt::Display) -> Identity {
        Identity { not_identified: Some(reason.to_string()), ..Identity::default() }
    }
}

impl Entry {
    pub(crate) fn empty(event: EventKind) -> Entry {
        Entry {
            event,
            airing: None,
            player: None,
            output: None,
            item: None,
            item_is_cut: false,
            identity: Identity::default(),
            started_at: None,
            ended_at: None,
            played_samples: None,
            sample_rate: None,
            length_samples: None,
            played_through: false,
            reason: None,
            notes: None,
        }
    }

    /// Gives the entry of a note of a player.
    pub(crate) fn of(note: &Note, airing: Uuid, identity: Identity) -> Entry {
        let (event, reason) = match note.event {
            Event::Started => (EventKind::Started, None),
            Event::Ended => (EventKind::Ended, None),
            Event::Stopped => (EventKind::Stopped, Some("stopped")),
            Event::Cut => (EventKind::Cut, Some("something took its place, or it began again")),
            Event::ProgramStopped => (EventKind::ProgramStopped, Some("the Tap stopped")),
            Event::Failed(Failure::NotReadable) => (EventKind::Failed, Some("the file could not be opened or decoded")),
            Event::Failed(Failure::NoAudio) => (EventKind::Failed, Some("the file has no sound")),
            Event::Failed(Failure::NoChannel) => (EventKind::Failed, Some("the output has no channel left for it")),
        };
        let is_over = !matches!(event, EventKind::Started | EventKind::Failed);
        let time = |nanoseconds| LocalTime::of(nanoseconds).map(LocalTime::text);
        Entry {
            airing: Some(airing),
            player: Some(note.player.into()),
            output: Some(note.output.as_str().into()),
            item: Some(crate::identity::name_of(note).into()),
            item_is_cut: note.item.is_cut(),
            identity,
            // For a failure: when it was to be played.
            started_at: time(note.started),
            ended_at: time(note.until).filter(|_| is_over),
            played_samples: is_over.then_some(note.played_samples),
            sample_rate: is_over.then_some(note.sample_rate),
            length_samples: note.length_samples.filter(|_| is_over),
            played_through: is_over && note.is_through,
            reason: reason.map(Into::into),
            ..Entry::empty(event)
        }
    }
}
