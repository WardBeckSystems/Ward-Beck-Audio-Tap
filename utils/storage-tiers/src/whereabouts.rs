// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which tier a place is in, and the places of an asset that cannot be reached now.

use crate::shelf::shelf_of;
use serde::Serialize;
use std::path::{Path, PathBuf};
use wbs_asset_catalogue::{Speed, StorageTier};

/// Gives the tier whose folder the path is in.
pub fn tier_of<'tiers>(path: &Path, tiers: &'tiers [StorageTier]) -> Option<&'tiers StorageTier> {
    tiers.iter().find(|tier| path.starts_with(&tier.folder))
}

/// A place of an asset in a tier that is not connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Away {
    pub tier: String,
    pub path: PathBuf,
}

/// Gives the places in tiers that are not connected.
pub fn away(places: &[PathBuf], tiers: &[StorageTier]) -> Vec<Away> {
    let not_connected: Vec<&StorageTier> = tiers.iter().filter(|tier| places.iter().any(|place| place.starts_with(&tier.folder)) && shelf_of(tier).check_connected().is_err()).collect();
    let tier_away = |place: &PathBuf| not_connected.iter().find(|tier| place.starts_with(&tier.folder)).map(|tier| Away { tier: tier.name.clone(), path: place.clone() });
    places.iter().filter_map(tier_away).collect()
}

impl Away {
    /// Gives the answer for these places: `in tier X, not connected`. None: there are none.
    pub fn text(away: &[Away]) -> Option<String> {
        let mut names: Vec<&str> = away.iter().map(|away| away.tier.as_str()).collect();
        names.dedup();
        (!names.is_empty()).then(|| format!("in tier {}, not connected", names.join(" and in tier ")))
    }
}

/// Puts the places in the order in which a file is looked for: first what is in no tier or in a hot one, last what is cold.
pub fn fastest_first(places: &mut [PathBuf], tiers: &[StorageTier]) {
    places.sort_by_key(|place| tier_of(place, tiers).map_or(Speed::Hot, |tier| tier.speed));
}
