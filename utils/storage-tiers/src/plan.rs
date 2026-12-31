// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The dry run: what the rules for the states would move, and why. It reads, and changes nothing.

use crate::in_use;
use crate::mover::Mover;
use crate::removal::{question_for, stays_anyway};
use serde::Serialize;
use std::path::PathBuf;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::{Purpose, Result, StorageTier};

/// One asset that the rules would move.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Planned {
    pub asset: String,
    pub state: State,
    pub since: String,
    pub tier: String,
    pub why: String,
    /// The old copy. None: it cannot be moved now.
    pub from: Option<PathBuf>,
    pub files: Vec<String>,
    pub bytes: u64,
    /// True: a copy is in the tier already, and only the old one would go.
    pub is_there: bool,
    /// Why it cannot be moved now. None: it can.
    pub blocked: Option<String>,
    pub old_copy_goes: bool,
    /// What would become of the old copy, as far as it can be told now.
    pub old_copy: String,
}

/// What the rules would do.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Plan {
    /// All that would move, also what is not in this part of the list.
    pub count: usize,
    /// The assets with a rule that are in their tier already.
    pub there_already: usize,
    pub moves: Vec<Planned>,
    /// The bytes of the moves in this part of the list that are not blocked and not there yet.
    pub bytes: u64,
}

impl Mover<'_> {
    /// Gives what the rules would move: `limit` of it after the first `offset`.
    pub fn plan(&self, offset: usize, limit: usize) -> Result<Plan> {
        let (takes_old_away, mut plan) = (self.store.takes_old_away()?, Plan::default());
        for (state, tier) in self.store.storage_tier_rules()? {
            for (asset, since) in self.store.assets_in_state(state)? {
                let places = self.store.places(&asset)?.0;
                let is_there = places.iter().any(|place| place.starts_with(&tier.folder));
                if is_there && (!takes_old_away || places.iter().all(|place| place.starts_with(&tier.folder))) {
                    plan.there_already += 1;
                    continue;
                }
                plan.count += 1;
                if plan.count > offset && plan.moves.len() < limit {
                    let planned = self.planned(asset, state, since, &tier, is_there, takes_old_away);
                    if planned.blocked.is_none() && !is_there {
                        plan.bytes += planned.bytes;
                    }
                    plan.moves.push(planned);
                }
            }
        }
        Ok(plan)
    }

    fn planned(&self, asset: String, state: State, since: String, tier: &StorageTier, is_there: bool, takes_old_away: bool) -> Planned {
        let why = format!("the state is {} since {since}, and the rule for it is the tier {}", state.name(), tier.name);
        let mut planned = Planned { asset, state, since, tier: tier.name.clone(), why, from: None, files: Vec::new(), bytes: 0, is_there, blocked: None, old_copy_goes: false, old_copy: String::new() };
        let shelf = (self.shelf_of)(tier);
        let source = match self.source(&planned.asset, tier) {
            Ok(source) => source,
            Err(error) => {
                planned.blocked = Some(error.to_string());
                planned.old_copy = "nothing changes".into();
                return planned;
            }
        };
        (planned.bytes, planned.files) = (source.bytes(), source.files.iter().map(|file| file.name.clone()).collect());
        let path = source.files[0].path.clone();
        let ready = shelf.check_connected().and_then(|()| if is_there { Ok(()) } else { shelf.check_room(planned.bytes) });
        planned.blocked = ready.err().map(|error| error.to_string());
        let stays = stays_anyway(Purpose::Lifecycle, takes_old_away).map(String::from);
        let stays = stays.or_else(|| (self.guard)(&question_for(&planned.asset, source.facts.source.clone(), &path)).err().map(|reason| format!("it stays: {reason}")));
        let stays = stays.or_else(|| in_use::alone(&path).err().map(|reason| format!("it stays: {reason}")));
        planned.old_copy_goes = stays.is_none();
        planned.old_copy = stays.unwrap_or_else(|| "it goes, after the new copy was checked again".into());
        planned.from = Some(path);
        planned
    }
}
