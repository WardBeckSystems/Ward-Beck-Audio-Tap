// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which tiers a caller may change (WardBeckSystems/WBSps.ca-Site-building-tools#161), as data: roles.json, or a file of the owner.
//!
//! The Tap has no users. A role belongs to a kind of caller that the guard of the Tap can tell apart (`CALLERS`), and never
//! to a person. The descriptive tier needs no role: everybody who may use the Tap may edit it.
//!
//! README.md, "Who may change what", says what this cannot protect.

use crate::entry::Tier;
use crate::error::{refused, Error, Result};
use crate::shared::check_text;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The kinds of callers, from the one that proves the least. `inside`: a control protocol, a LOGIC program or another part
/// of the Tap.
pub const CALLERS: [&str; 4] = [INSIDE, "another-computer", "this-computer", "this-computer-with-token"];
const INSIDE: &str = "inside";
/// The roles when the owner has no file.
const DELIVERED: &str = include_str!("../roles.json");
/// The longest reason, in bytes.
const LONGEST_REASON: usize = 2000;

/// The roles, and which kind of caller has which.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles {
    /// The tiers of each role.
    roles: BTreeMap<String, Vec<Tier>>,
    /// The role of each of `CALLERS`.
    callers: BTreeMap<String, String>,
}

/// The right to change more than the descriptive tier, for one action with its reason. Only `Roles::privilege` makes one.
#[derive(Debug, Clone, PartialEq)]
pub struct Privilege {
    pub(crate) tiers: Vec<Tier>,
    pub(crate) role: String,
    pub(crate) caller: String,
    /// What the caller says of itself: the name of its window, or its address. Nobody checked it.
    pub(crate) client: Option<String>,
    pub(crate) reason: String,
}

impl Roles {
    /// Gives the roles of roles.json: only a caller on this computer that gives the token has more than the descriptive tier.
    pub fn delivered() -> Roles {
        Roles::parse(DELIVERED).expect("roles.json is tested")
    }

    /// Reads the roles. Every kind of caller must be there, with a role that exists.
    pub fn parse(text: &str) -> Result<Roles> {
        let roles: Roles = serde_json::from_str(text).map_err(|error| Error::Refused(format!("the roles: {error}")))?;
        if let Some(name) = roles.callers.keys().find(|name| !CALLERS.contains(&name.as_str())) {
            return refused(format!("the roles: {name}: a caller is one of {}", CALLERS.join(", ")));
        }
        for caller in CALLERS {
            let Some(role) = roles.callers.get(caller) else { return refused(format!("the roles: {caller} has no role")) };
            let Some(tiers) = roles.roles.get(role) else { return refused(format!("the roles: {caller} has the role {role}, which is not there")) };
            // Whoever can write a LOGIC program or reach a control protocol would have it.
            if caller == INSIDE && tiers.iter().any(|tier| *tier != Tier::Descriptive) {
                return refused("the roles: inside has the descriptive tier only");
            }
        }
        Ok(roles)
    }

    /// Gives the right to one privileged action. Refused: the role of this kind of caller has only the descriptive tier, or
    /// there is no reason.
    pub fn privilege(&self, caller: &str, client: Option<String>, reason: &str) -> Result<Privilege> {
        let role = self.callers.get(caller).ok_or_else(|| Error::Refused(format!("{caller}: no such kind of caller")))?;
        let tiers = self.roles.get(role).cloned().unwrap_or_default();
        if tiers.iter().all(|tier| *tier == Tier::Descriptive) {
            return refused(format!("a privileged action is not for {caller}: its role {role} has the descriptive tier only"));
        }
        check_text("the reason of a privileged action", reason).map_err(Error::Refused)?;
        if reason.len() > LONGEST_REASON {
            return refused(format!("the reason of a privileged action is longer than {LONGEST_REASON} bytes"));
        }
        Ok(Privilege { tiers, role: role.clone(), caller: caller.into(), client, reason: reason.trim().into() })
    }
}
