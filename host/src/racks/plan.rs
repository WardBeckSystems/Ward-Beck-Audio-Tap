// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rack plan: which plugin crate runs in which rack process. build.rs writes it from host/racks.toml.
//!
//! Why a separate file: the plan is data, decided beside Cargo.toml. The other files only ask it.

include!(concat!(env!("OUT_DIR"), "/racks_plan.rs"));

/// Gives the rack of the plugin crate `krate` (the first rack when no rack names it; build.rs already put each
/// plugged crate in a rack). Why: `racks::plugs` decides the plug-in from it.
pub fn rack_of(krate: &str) -> &'static str {
    PLAN.iter().find(|(_, cs)| cs.contains(&krate)).map(|(r, _)| *r).unwrap_or(PLAN[0].0)
}

/// Gives the names of the racks, in the start order. Why: the supervisor starts one child for each.
pub fn racks() -> Vec<&'static str> {
    PLAN.iter().filter(|(_, cs)| !cs.is_empty()).map(|(r, _)| *r).collect()
}

/// Gives the crates of `rack`. Why: GET /api/racks lists them.
pub fn crates_of(rack: &str) -> &'static [&'static str] {
    PLAN.iter().find(|(r, _)| *r == rack).map(|(_, cs)| *cs).unwrap_or(&[])
}

/// Tells if `rack` holds the parameter registry, its change log and the plugin catalogue. Why: see racks.toml.
pub fn is_master(rack: &str) -> bool {
    rack == MASTER
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each plugged crate is in exactly one rack, and the master rack is a rack. Why: a crate in two racks would run two times.
    #[test]
    fn each_crate_in_one_rack() {
        let mut seen = std::collections::BTreeSet::new();
        for (_, cs) in PLAN {
            for c in *cs {
                assert!(seen.insert(*c), "{c} is in two racks");
            }
        }
        assert!(racks().contains(&MASTER), "master {MASTER} is not a rack");
        assert!(racks().len() >= 8, "the plan has {} racks", racks().len());
    }
}
