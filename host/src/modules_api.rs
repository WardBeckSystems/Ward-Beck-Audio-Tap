// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GET and POST /api/modules: the install choice while the Tap runs (Ward-Beck-Audio-Tap#84).
//!
//! Why a separate file, and in the host: the supervisor answers, as it is the process that starts and stops the others.
//!
//! - GET gives `{catalogue, costs, asked, processes, fixed_by_environment}`: the table (linux/tap-modules.tsv), the
//!   measured cost of each process, the saved names (empty: everything) and the processes of the choice that runs (null:
//!   all of them).
//! - POST `{"modules": ["ROUTER", "coms"]}` (from this machine only) saves the names in tap.json; `[]` is everything.
//!   A split Tap on Linux then applies it at once (racks/roll.rs); otherwise the answer says `restart_needed`.

use serde_json::{json, Value};
use wbs_common::modules;
use wbs_plugin::reply::{json_error, Reply};

/// Answers GET /api/modules. Why: see the file comment.
pub fn get() -> Reply {
    let running = modules::current();
    wbs_plugin::json_reply(&json!({
        "catalogue": modules::catalogue_json(),
        "costs": modules::costs_json(),
        "asked": modules::current_names(&modules::asked_names()),
        "processes": running.limited().then(|| running.json()["processes"].clone()),
        "fixed_by_environment": modules::environment_names().is_some(),
    }))
}

/// Gives the names of a POST body, or why it has none. Why: a body with no `modules` must not mean "everything".
fn names_of(body: &str) -> Result<Vec<String>, &'static str> {
    let parsed: Value = serde_json::from_str(body).map_err(|_| "not JSON")?;
    let listed = parsed["modules"].as_array().ok_or("modules: a list of names")?;
    listed.iter().map(|name| name.as_str().map(String::from).ok_or("modules: a list of names")).collect()
}

/// Answers POST /api/modules. Why: see the file comment.
pub fn post(body: &str) -> Reply {
    if modules::environment_names().is_some() {
        return json_error(409, "WBS_MODULES sets the choice of this Tap: tap.json would not be read");
    }
    let names = match names_of(body) {
        Ok(names) => names,
        Err(why) => return json_error(400, why),
    };
    // Asked before the save, so that "try again" leaves nothing half done on a split Tap.
    let apply = crate::racks::roll::can_apply_choice();
    if crate::racks::is_supervisor() {
        if let Err(why) = apply {
            return json_error(409, why);
        }
    }
    let choice = match modules::save(&names) {
        Ok(choice) => choice,
        Err(why) => return json_error(400, &why),
    };
    wbs_log::information("modules", &format!("install choice saved: {}", if choice.limited() { choice.asked.join(", ") } else { "everything".into() }));
    if apply.is_ok() {
        crate::racks::roll::request_choice();
    }
    wbs_plugin::json_reply(&json!({"asked": choice.asked, "restart_needed": apply.is_err()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a list of names is a choice.
    #[test]
    fn a_body_needs_a_list_of_names() {
        assert_eq!(names_of(r#"{"modules":["router"]}"#), Ok(vec!["router".to_string()]));
        assert_eq!(names_of(r#"{"modules":[]}"#), Ok(Vec::new()));
        for body in ["", "{}", r#"{"modules":"router"}"#, r#"{"modules":[1]}"#] {
            assert!(names_of(body).is_err(), "{body}");
        }
    }
}
