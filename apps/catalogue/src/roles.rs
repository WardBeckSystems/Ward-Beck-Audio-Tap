// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Who may do a privileged action (WardBeckSystems/WBSps.ca-Site-building-tools#161): what the guard of the Tap tells of the caller, and
//! the roles of the crate wbs-asset-catalogue or of the owner.
//!
//! The owner's roles are the file catalogue-roles.json beside the database, in the form of utils/asset-catalogue/roles.json.
//! No route writes it: a caller must not be able to give itself a role. It is read at each action, so a change needs no
//! restart. A file that cannot be read closes every privileged action, and the descriptive tier stays open.

use crate::file;
use serde_json::{json, Value};
use std::path::PathBuf;
use wbs_asset_catalogue::{Authority, Error, Result, Roles};
use wbs_common::guard::{policy, Caller};

/// The route of the catalogue. Only a caller that asked this one can have more than the role of `inside`.
const ROUTE: &str = "/api/catalogue";

fn roles_file() -> PathBuf {
    file().with_file_name("catalogue-roles.json")
}

fn roles() -> Result<Roles> {
    let path = roles_file();
    match std::fs::read_to_string(&path) {
        Ok(text) => Roles::parse(&text).map_err(|error| Error::Refused(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Roles::delivered()),
        Err(error) => Err(Error::Refused(format!("{}: {error}", path.display()))),
    }
}

/// Gives the name of the caller in the roles.
fn name_of(caller: Caller) -> &'static str {
    match caller {
        Caller::Inside => "inside",
        Caller::AnotherComputer => "another-computer",
        Caller::ThisComputer => "this-computer",
        Caller::ThisComputerWithToken => "this-computer-with-token",
    }
}

/// Gives the authority for the request that this thread serves. With no reason it is that of a person at a page.
pub fn authority(reason: Option<&str>) -> Result<Authority> {
    let Some(reason) = reason else { return Ok(Authority::Operator) };
    let client = Some(wbs_plugin::rewindle::client().name).filter(|name| !name.is_empty());
    roles()?.privilege(name_of(wbs_plugin::caller::of(ROUTE)), client, reason).map(Authority::Privileged)
}

/// Gives the roles for a page: `{roles, callers, from, has_token, error}`.
pub fn status() -> Value {
    let mut answer = match roles() {
        Ok(roles) => {
            let mut answer = json!(roles);
            answer["error"] = Value::Null;
            answer
        }
        Err(error) => json!({"roles": null, "callers": null, "error": error.to_string()}),
    };
    answer["from"] = json!(if roles_file().exists() { "file" } else { "delivered" });
    answer["has_token"] = json!(policy().token.is_some());
    answer
}
