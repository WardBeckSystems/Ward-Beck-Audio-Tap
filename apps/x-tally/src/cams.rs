// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTZ (Pan-Tilt-Zoom) lamps: which TALLY MASTER lamp lights which PTZ camera's key, kept in the STATEBASE (XTM.WBSps.ca#203:
//! "who keeps the source→camera map for the PTZ lamps").
//!
//! Why the TALLY bucket: it already maps the mixer's sources to its sixteen lamps (master.rs), and LIVE / REH / TEST
//! ALL are its rules; a lamp's camera is one more column of that map. The PTZ engine only takes
//! `POST /api/ptz {"tally": {camera, pgm, pvw}}` (apps/x-ptz), so the map stays out of it. Source → lamp → camera.
//!
//! Why the STATEBASE (the umbrella's rule, #185: "names and picks in STATEBASE"): the pick lives once, in every window,
//! and a .WBS console file carries it (statebase.json, /api/settings). Key `tally.cams`: an array of 16 camera
//! numbers, lamp 1 first (0 = no camera). As with the intercom's venues (Microcom kept.rs): at the start a thread asks
//! the STATEBASE until it answers (it can be another rack's process); saves wait until then, so a fresh start does
//! not overwrite the kept map. The STATEBASE is another module repository, so this crate talks to it over its API (Application Programming Interface).
//!
//! The lamp → source map (`tally.map`) and the TSL destinations' names (`tally.names`) are kept there the same way;
//! tally.json holds them too, and what the STATEBASE holds wins at the start.
//!
//! What goes to a camera: programme when its lamp is red (amber in REH, as the IS-07 lamp tally `program`), preview when green.
//! Two lamps on one camera: either lights it. A camera that leaves the map is sent dark once. Each change goes at once;
//! every `RESEND` all go again (a PTZ engine that restarted). No PTZ plugin in this Tap: nothing is sent.

use crate::master::{Lamp, Master};
use crate::tsl::Colour;
use crate::{DESTINATIONS, LAMPS};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The STATEBASE key of the map. Why: one name for the save, the restore and the .WBS.
pub const KEY: &str = "tally.cams";
/// The STATEBASE key of the lamp → source map (a pick), lamp 1 first. Why: the umbrella's rule, as `KEY`.
pub const MAP_KEY: &str = "tally.map";
/// The STATEBASE key of the TSL (Television Systems Limited tally protocol) destinations' names, destination 1 first. Why: the umbrella's rule, as `KEY`.
pub const NAMES_KEY: &str = "tally.names";
/// The longest wait for the STATEBASE at the start. Why: the racks start together; after this the Tap goes on without.
pub const WAIT: Duration = Duration::from_secs(60);
/// All cameras' lamps go again after this time. Why: a PTZ engine that restarted has them dark.
pub const RESEND: Duration = Duration::from_secs(5);

/// True once the restore is done (or given up). Why: no save before, see the file comment.
static RESTORED: AtomicBool = AtomicBool::new(false);

/// What one camera's key shows: (programme, preview).
pub type Lit = (bool, bool);

/// Gives the kept map from a GET /api/statebase answer ({rev, values}), or None when it holds none. A number past
/// `CAMERAS` or not a number is 0. Why: a hand-edited or older .WBS must not light a camera that cannot be.
pub fn cams_of(statebase: &Value) -> Option<[u32; LAMPS]> {
    let numbers = statebase["values"][KEY].as_array()?;
    let mut cameras = [0u32; LAMPS];
    for (slot, value) in cameras.iter_mut().zip(numbers) {
        *slot = value.as_u64().filter(|number| *number <= crate::master::CAMERAS as u64).unwrap_or(0) as u32;
    }
    Some(cameras)
}

/// Puts the kept lamp → source map and destination names of a GET /api/statebase answer into `master`; what the
/// answer does not hold stays as tally.json gave it. Each goes through `Master::apply`. Why: the same checks as a POST.
pub fn apply_kept(statebase: &Value, master: &mut Master) {
    let values = &statebase["values"];
    if let Some(cameras) = cams_of(statebase) {
        master.cams = cameras;
    }
    for (index, source) in values[MAP_KEY].as_array().into_iter().flatten().enumerate().take(LAMPS) {
        if let Some(request) = json!({"lamp": index + 1, "source": source}).as_object() {
            let _ = master.apply(request);
        }
    }
    for (index, name) in values[NAMES_KEY].as_array().into_iter().flatten().enumerate().take(DESTINATIONS) {
        if let Some(request) = json!({"dest": index + 1, "name": name}).as_object() {
            let _ = master.apply(request);
        }
    }
}

/// Gives the body of the save: the three kept keys. Why: one form for the save and the tests.
pub fn body(master: &Master) -> Value {
    json!({ KEY: master.cams, MAP_KEY: master.map, NAMES_KEY: master.destinations.iter().map(|destination| destination.name.as_str()).collect::<Vec<_>>() })
}

/// Saves the picks and names in the STATEBASE. Gives true when they were saved, false before the restore or when the
/// STATEBASE did not answer. Why: post() calls it after a change of one of them.
pub fn save(body: &Value) -> bool {
    if !RESTORED.load(Ordering::Acquire) {
        return false;
    }
    matches!(wbs_plugin::route_post("/api/statebase", &body.to_string()), Some(Ok(_)))
}

/// Starts the restore thread: it asks the STATEBASE for the kept picks and names and puts them in the master. Why: start() calls it.
pub fn restore_later() {
    let spawned = std::thread::Builder::new().name("tally-cams".into()).spawn(|| {
        let started = Instant::now();
        while started.elapsed() < WAIT {
            if let Some(Ok(wbs_plugin::Reply::Json(_, body_bytes))) = wbs_plugin::route_get("/api/statebase", "") {
                let answer: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                crate::restore_kept(&answer);
                RESTORED.store(true, Ordering::Release);
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        wbs_log::warn("tally", "no STATEBASE answered: the lamp maps and names are not kept there this run");
        RESTORED.store(true, Ordering::Release);
    });
    if spawned.is_err() {
        RESTORED.store(true, Ordering::Release);
    }
}

/// Gives what each mapped camera's key should show from the lamps. Why: the one rule of the file's comment.
pub fn wants(lamps: &[Lamp], cams: &[u32; LAMPS]) -> BTreeMap<u32, Lit> {
    let mut wanted: BTreeMap<u32, Lit> = BTreeMap::new();
    for (lamp, camera) in lamps.iter().zip(cams) {
        if *camera == 0 {
            continue;
        }
        let lit = wanted.entry(*camera).or_default();
        lit.0 |= matches!(lamp.colour, Colour::Red | Colour::Amber);
        lit.1 |= lamp.colour == Colour::Green;
    }
    wanted
}

/// Gives what to send: each camera whose state changed from `last`, every camera of `want` when `all`, and each camera
/// of `last` that left the map, dark. Why: only the changes go at once; the rest at each RESEND.
pub fn changes(want: &BTreeMap<u32, Lit>, last: &BTreeMap<u32, Lit>, all: bool) -> Vec<(u32, Lit)> {
    let mut out: Vec<(u32, Lit)> = want.iter().filter(|(camera, lit)| all || last.get(camera) != Some(lit)).map(|(camera, lit)| (*camera, *lit)).collect();
    out.extend(last.keys().filter(|camera| !want.contains_key(camera)).map(|camera| (*camera, (false, false))));
    out
}

/// Sends one camera's lamps to the PTZ engine. Gives false when no PTZ plugin answered (or it refused: no such camera).
pub fn send(camera: u32, (pgm, pvw): Lit) -> bool {
    let request = json!({"tally": {"camera": camera, "pgm": pgm, "pvw": pvw}});
    matches!(wbs_plugin::route_post("/api/ptz", &request.to_string()), Some(Ok(wbs_plugin::Reply::Json(200, _))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(colour: Colour) -> Lamp {
        Lamp { source: 1, name: String::new(), colour }
    }

    /// The kept map comes back in range; no key gives None; the save's body holds the same keys.
    #[test]
    fn kept_map_in_range() {
        let statebase = json!({"rev": 2, "values": {"tally.cams": [3, 0, 99, "x", 1], "tally.map": [5, 99, 0], "tally.names": ["wall"]}});
        let cameras = cams_of(&statebase).unwrap();
        assert_eq!(&cameras[..5], &[3, 0, 0, 0, 1]);
        assert_eq!(cameras[15], 0);
        assert!(cams_of(&json!({"rev": 0, "values": {}})).is_none());
        let mut master = Master::default();
        apply_kept(&statebase, &mut master);
        // a source that cannot be keeps the lamp's own
        assert_eq!(&master.map[..4], &[5, 2, 0, 4]);
        assert_eq!(master.destinations[0].name, "WALL");
        assert_eq!(master.destinations[1].name, "REPLAY");
        assert_eq!(body(&master)["tally.cams"][0], 3);
        assert_eq!(body(&master)["tally.map"][0], 5);
        assert_eq!(body(&master)["tally.names"][0], "WALL");
        assert!(!save(&body(&master)), "no save before the restore");
    }

    /// Red and amber are programme, green preview; two lamps on one camera both count; unmapped lamps light nothing.
    #[test]
    fn lamps_to_cameras() {
        let mut lamps = vec![lamp(Colour::Off); LAMPS];
        lamps[0] = lamp(Colour::Red);
        lamps[1] = lamp(Colour::Green);
        lamps[2] = lamp(Colour::Amber);
        lamps[3] = lamp(Colour::Green);
        let mut cams = [0u32; LAMPS];
        cams[0] = 1;
        cams[1] = 2;
        cams[2] = 3;
        cams[3] = 1;
        let wanted = wants(&lamps, &cams);
        assert_eq!(wanted.get(&1), Some(&(true, true)));
        assert_eq!(wanted.get(&2), Some(&(false, true)));
        assert_eq!(wanted.get(&3), Some(&(true, false)));
        assert_eq!(wanted.len(), 3);
    }

    /// Only changes go, all at a resend, and a camera that left the map goes dark once.
    #[test]
    fn only_changes_then_dark() {
        let last: BTreeMap<u32, Lit> = [(1, (true, false)), (2, (false, true)), (4, (true, false))].into();
        let want: BTreeMap<u32, Lit> = [(1, (true, false)), (2, (false, false))].into();
        assert_eq!(changes(&want, &last, false), vec![(2, (false, false)), (4, (false, false))]);
        assert_eq!(changes(&want, &last, true).len(), 3);
        assert!(changes(&want, &want, false).is_empty());
    }
}
