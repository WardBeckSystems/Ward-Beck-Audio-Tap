// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The PTZ lamps: which TALLY MASTER lamp lights which PTZ camera's key, kept in the STATEBASE (XTM.WBSps.ca#203:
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
//! not overwrite the kept map. The STATEBASE is another module repo, so this crate talks to it over its API.
//!
//! What goes to a camera: PGM when its lamp is red (amber in REH, as the IS-07 lamp tally `program`), PVW when green.
//! Two lamps on one camera: either lights it. A camera that leaves the map is sent dark once. Each change goes at once;
//! every `RESEND` all go again (a PTZ engine that restarted). No PTZ plugin in this Tap: nothing is sent.

use crate::master::Lamp;
use crate::tsl::Colour;
use crate::LAMPS;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The STATEBASE key of the map. Why: one name for the save, the restore and the .WBS.
pub const KEY: &str = "tally.cams";
/// The longest wait for the STATEBASE at the start. Why: the racks start together; after this the Tap goes on without.
pub const WAIT: Duration = Duration::from_secs(60);
/// All cameras' lamps go again after this time. Why: a PTZ engine that restarted has them dark.
pub const RESEND: Duration = Duration::from_secs(5);

/// True once the restore is done (or given up). Why: no save before, see the file comment.
static RESTORED: AtomicBool = AtomicBool::new(false);

/// What one camera's key shows: (pgm, pvw).
pub type Lit = (bool, bool);

/// Gives the kept map from a GET /api/statebase answer ({rev, values}), or None when it holds none. A number past
/// `CAMERAS` or not a number is 0. Why: a hand-edited or older .WBS must not light a camera that cannot be.
pub fn cams_of(statebase: &Value) -> Option<[u32; LAMPS]> {
    let a = statebase["values"][KEY].as_array()?;
    let mut out = [0u32; LAMPS];
    for (x, v) in out.iter_mut().zip(a) {
        *x = v.as_u64().filter(|n| *n <= crate::master::CAMERAS as u64).unwrap_or(0) as u32;
    }
    Some(out)
}

/// Gives the body of the save. Why: one form for the save and the tests.
pub fn body(cams: &[u32; LAMPS]) -> Value {
    json!({ KEY: cams })
}

/// Saves the map in the STATEBASE. Gives true when it was saved, false before the restore or when the STATEBASE did
/// not answer. Why: post() calls it after a change of a lamp's camera.
pub fn save(cams: &[u32; LAMPS]) -> bool {
    if !RESTORED.load(Ordering::Acquire) {
        return false;
    }
    matches!(wbs_plugin::route_post("/api/statebase", &body(cams).to_string()), Some(Ok(_)))
}

/// Starts the restore thread: it asks the STATEBASE for the kept map and puts it in the master. Why: start() calls it.
pub fn restore_later() {
    let spawned = std::thread::Builder::new().name("tally-cams".into()).spawn(|| {
        let t0 = Instant::now();
        while t0.elapsed() < WAIT {
            if let Some(Ok(wbs_plugin::Reply::Json(_, b))) = wbs_plugin::route_get("/api/statebase", "") {
                let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
                if let Some(c) = cams_of(&v) {
                    crate::set_cams(c);
                }
                RESTORED.store(true, Ordering::Release);
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        wbs_log::warn("tally", "no STATEBASE answered: the PTZ lamp map is not kept this run");
        RESTORED.store(true, Ordering::Release);
    });
    if spawned.is_err() {
        RESTORED.store(true, Ordering::Release);
    }
}

/// Gives what each mapped camera's key should show from the lamps. Why: the one rule of the file's comment.
pub fn wants(lamps: &[Lamp], cams: &[u32; LAMPS]) -> BTreeMap<u32, Lit> {
    let mut out: BTreeMap<u32, Lit> = BTreeMap::new();
    for (l, c) in lamps.iter().zip(cams) {
        if *c == 0 {
            continue;
        }
        let e = out.entry(*c).or_default();
        e.0 |= matches!(l.colour, Colour::Red | Colour::Amber);
        e.1 |= l.colour == Colour::Green;
    }
    out
}

/// Gives what to send: each camera whose state changed from `last`, every camera of `want` when `all`, and each camera
/// of `last` that left the map, dark. Why: only the changes go at once; the rest at each RESEND.
pub fn changes(want: &BTreeMap<u32, Lit>, last: &BTreeMap<u32, Lit>, all: bool) -> Vec<(u32, Lit)> {
    let mut out: Vec<(u32, Lit)> = want.iter().filter(|(c, w)| all || last.get(c) != Some(w)).map(|(c, w)| (*c, *w)).collect();
    out.extend(last.keys().filter(|c| !want.contains_key(c)).map(|c| (*c, (false, false))));
    out
}

/// Sends one camera's lamps to the PTZ engine. Gives false when no PTZ plugin answered (or it refused: no such camera).
pub fn send(camera: u32, (pgm, pvw): Lit) -> bool {
    let b = json!({"tally": {"camera": camera, "pgm": pgm, "pvw": pvw}});
    matches!(wbs_plugin::route_post("/api/ptz", &b.to_string()), Some(Ok(wbs_plugin::Reply::Json(200, _))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(colour: Colour) -> Lamp {
        Lamp { source: 1, name: String::new(), colour }
    }

    /// The kept map comes back in range; no key gives None; the save's body is the same key.
    #[test]
    fn kept_map_in_range() {
        let v = json!({"rev": 2, "values": {"tally.cams": [3, 0, 99, "x", 1]}});
        let c = cams_of(&v).unwrap();
        assert_eq!(&c[..5], &[3, 0, 0, 0, 1]);
        assert_eq!(c[15], 0);
        assert!(cams_of(&json!({"rev": 0, "values": {}})).is_none());
        assert_eq!(body(&c)["tally.cams"][0], 3);
        assert!(!save(&c), "no save before the restore");
    }

    /// Red and amber are PGM, green PVW; two lamps on one camera both count; unmapped lamps light nothing.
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
        let w = wants(&lamps, &cams);
        assert_eq!(w.get(&1), Some(&(true, true)));
        assert_eq!(w.get(&2), Some(&(false, true)));
        assert_eq!(w.get(&3), Some(&(true, false)));
        assert_eq!(w.len(), 3);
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
