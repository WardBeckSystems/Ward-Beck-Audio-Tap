// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of the map and its checks.
//!
//! ```json
//! {
//!   "schema": "wbs-audio-groups/1",
//!   "channel_count": 10,
//!   "groups": [
//!     {"content": "PRM", "layout": "51", "language": "en-CA", "use": "FCMP", "first_channel": 1, "channel_count": 6},
//!     {"content": "PRM", "layout": "ST", "language": "en-CA", "use": "SMPL", "first_channel": 7, "channel_count": 2},
//!     {"content": "DV", "layout": "ST", "language": "en-CA", "first_channel": 9, "channel_count": 2}
//!   ]
//! }
//! ```

use crate::written::{Form, Refusal};
use crate::{Content, Layout, Use, MOST_CHANNELS, MOST_TEXT, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const FORM: Form = Form { name: "wbs-audio-groups", version: SCHEMA_VERSION, most_text: MOST_TEXT };

/// The groups of one flow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioGroups {
    /// The number of channels of the flow.
    pub channel_count: u16,
    pub groups: Vec<Group>,
    /// Fields that this version does not know. They are kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// Channels beside each other that belong together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub content: Content,
    pub layout: Layout,
    /// A language tag, such as `en-CA`. None: no words, or for a main programme that nobody said it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, rename = "use", skip_serializing_if = "Option::is_none")]
    pub usage: Option<Use>,
    /// The first channel of the flow is 1.
    pub first_channel: u16,
    pub channel_count: u16,
    /// It tells two groups with the same content, layout and language apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// Tells whether the text has the form of a language tag (RFC (Request for Comments) 5646). The list of the languages
/// is not looked at.
fn is_language_tag(text: &str) -> bool {
    let mut parts = text.split('-');
    let first_is_right = parts.next().is_some_and(|first| (2..=8).contains(&first.len()) && first.bytes().all(|byte| byte.is_ascii_alphabetic()));
    first_is_right && text.len() <= 64 && parts.all(|part| (1..=8).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

impl Group {
    /// Makes a group with as many channels as its layout has; for `IAB`, which does not say it, one.
    pub fn new(content: Content, layout: Layout, first_channel: u16) -> Group {
        Group { content, layout, language: None, usage: None, first_channel, channel_count: layout.channel_count().unwrap_or(1), note: None, other: BTreeMap::new() }
    }

    /// Gives the short name, for lists and labels: content, layout, language, such as `PRM.51.en-CA`.
    pub fn short_name(&self) -> String {
        match &self.language {
            Some(language) => format!("{}.{}.{language}", self.content, self.layout),
            None => format!("{}.{}", self.content, self.layout),
        }
    }

    fn last_channel(&self) -> u32 {
        u32::from(self.first_channel) + u32::from(self.channel_count) - 1
    }

    fn check(&self, flow_channel_count: u16) -> Result<(), String> {
        // What was built in code can hold a word that nobody could read again.
        Content::try_from(self.content.to_string())?;
        Layout::try_from(self.layout.to_string())?;
        if self.first_channel == 0 || self.channel_count == 0 {
            return Err("the first channel is 1, and a group has one channel or more".into());
        }
        if let Some(count) = self.layout.channel_count().filter(|count| *count != self.channel_count) {
            return Err(format!("the layout {} has {count} channels, not {}", self.layout, self.channel_count));
        }
        if self.last_channel() > u32::from(flow_channel_count) {
            return Err(format!("it has channels {} … {}, and the flow has {flow_channel_count}", self.first_channel, self.last_channel()));
        }
        if self.language.as_ref().is_some_and(|language| !is_language_tag(language)) {
            return Err("the language is a tag such as en-CA".into());
        }
        if self.language.is_none() && self.content.has_words() {
            return Err("it has words and no language; und is the tag for a language that is not known".into());
        }
        if self.usage.is_some_and(|usage| !self.content.allows(usage)) {
            return Err("SMPTE ST 377-41, table 4, does not have this use for this content".into());
        }
        Ok(())
    }
}

impl AudioGroups {
    pub fn new(channel_count: u16, groups: Vec<Group>) -> AudioGroups {
        AudioGroups { channel_count, groups, other: BTreeMap::new() }
    }

    /// Reads a written record and checks it.
    pub fn read(text: &str) -> Result<AudioGroups, Refusal> {
        let map: AudioGroups = FORM.read(text)?;
        map.check()?;
        Ok(map)
    }

    pub fn write(&self) -> Result<String, Refusal> {
        self.check()?;
        FORM.write(self)
    }

    /// Checks each group, and that each channel of the flow is in one group and in one only.
    pub fn check(&self) -> Result<(), Refusal> {
        if !(1..=MOST_CHANNELS).contains(&self.channel_count) {
            return Err(Refusal::TooMany(format!("a flow has 1 … {MOST_CHANNELS} channels, not {}", self.channel_count)));
        }
        let mut group_of_channel: Vec<Option<usize>> = vec![None; usize::from(self.channel_count)];
        let mut names = HashSet::new();
        for (index, group) in self.groups.iter().enumerate() {
            let refuse = |why: String| Refusal::not_valid(format!("group {} ({}): {why}", index + 1, group.short_name()));
            group.check(self.channel_count).map_err(refuse)?;
            for channel in group.first_channel..=group.first_channel + (group.channel_count - 1) {
                if let Some(before) = group_of_channel[usize::from(channel) - 1].replace(index) {
                    return Err(refuse(format!("channel {channel} is in group {} ({}) too", before + 1, self.groups[before].short_name())));
                }
            }
            if !names.insert((group.short_name().to_ascii_lowercase(), group.note.as_deref().unwrap_or("").trim())) {
                return Err(refuse("another group has the same name; a note tells them apart".into()));
            }
        }
        let missing: Vec<_> = group_of_channel.iter().zip(1..).filter(|(group, _)| group.is_none()).map(|(_, channel): (_, u16)| channel.to_string()).collect();
        if !missing.is_empty() {
            return Err(Refusal::not_valid(format!("no group has channel {}; one that is silent on purpose is a group with the content MOS", missing.join(", "))));
        }
        Ok(())
    }

    /// Gives the value of `channel-order` for the description of the stream (ST 2110-30 of SMPTE (Society of Motion Picture
    /// and Television Engineers)), such as
    /// `SMPTE2110.(51,ST,ST)`. A layout that this standard has no word for is an undefined group. The text does not say
    /// which group is the description: only the map does.
    pub fn channel_order(&self) -> Result<String, Refusal> {
        self.check()?;
        let mut groups: Vec<&Group> = self.groups.iter().collect();
        groups.sort_by_key(|group| group.first_channel);
        let words = groups.iter().map(|group| match group.layout.is_in_channel_order() {
            true => group.layout.to_string(),
            false => format!("U{:02}", group.channel_count),
        });
        Ok(format!("SMPTE2110.({})", words.collect::<Vec<_>>().join(",")))
    }
}
