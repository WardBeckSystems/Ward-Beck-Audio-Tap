// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Each group of a map to an output of its own (WardBeckSystems/WBSps.ca-Site-building-tools#168): which player takes
//! which tracks of a recording that has the groups of the map.
//!
//! Nothing is mixed: a group that is wider than an output is not given to one, and the reason says so. A group that is
//! silent on purpose (`MOS`) takes no output.

use crate::{AudioGroups, Content, Refusal};

/// One group at its output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routed {
    /// The number of the group in the map; the first is 1.
    pub group: usize,
    /// Its short name, such as `PRM.ST.en-CA`.
    pub name: String,
    /// The number of the output; the first is 1.
    pub output: usize,
    /// The tracks of the recording for the channels of the output, in their order; the first track is 1.
    pub tracks: Vec<u16>,
}

/// A group that has no output, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRouted {
    pub group: usize,
    pub name: String,
    pub reason: String,
}

/// The plan of a map over outputs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outputs {
    pub routed: Vec<Routed>,
    pub not_routed: Vec<NotRouted>,
}

impl AudioGroups {
    /// Gives each group its own output, in the order of the map: the first group that can have one takes the output
    /// `first_output`, the next one the output after it, until `output_count` outputs are taken. An output has
    /// `output_channels` channels. `only`: the numbers of the groups that are wanted (the first is 1); None: all.
    pub fn outputs(&self, first_output: usize, output_count: usize, output_channels: usize, only: Option<&[usize]>) -> Result<Outputs, Refusal> {
        self.check()?;
        if let Some(unknown) = only.into_iter().flatten().find(|number| !(1..=self.groups.len()).contains(*number)) {
            return Err(Refusal::not_valid(format!("the map has no group {unknown}; it has {}", self.groups.len())));
        }
        let mut plan = Outputs::default();
        for (group, number) in self.groups.iter().zip(1..) {
            if only.is_some_and(|only| !only.contains(&number)) {
                continue;
            }
            let reason = if group.content == Content::Silence {
                Some("it is silent on purpose".to_string())
            } else if usize::from(group.channel_count) > output_channels {
                Some(format!("it has {} channels and an output has {output_channels}; nothing is mixed down", group.channel_count))
            } else if plan.routed.len() >= output_count {
                Some(format!("no output is left: there {}", if output_count == 1 { "is 1".to_string() } else { format!("are {output_count}") }))
            } else {
                None
            };
            match reason {
                Some(reason) => plan.not_routed.push(NotRouted { group: number, name: group.short_name(), reason }),
                None => {
                    let tracks = (group.first_channel..group.first_channel + group.channel_count).collect();
                    plan.routed.push(Routed { group: number, name: group.short_name(), output: first_output + plan.routed.len(), tracks });
                }
            }
        }
        Ok(plan)
    }
}
