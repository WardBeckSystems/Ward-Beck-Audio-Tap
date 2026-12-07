// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Crosspoint routing: configuration + live key/trigger state -> active routes and relays.
//! MODEL marks behaviour the hardware documentation does not pin down.

use crate::config::{slice, FacilityConfig};
use crate::js::num;
use crate::omap::OMap;
use crate::profile::{pad2, Profile};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

pub const TALK_KINDS: [&str; 10] = ["talk", "grp", "call", "cam", "iso", "conf", "event", "perm", "xt", "ext"];
pub const LISTEN_KINDS: [&str; 2] = ["listen", "listen-lm"];

pub fn is_talk(kind: &str) -> bool {
    TALK_KINDS.contains(&kind)
}

#[derive(Clone, Debug)]
pub struct Route {
    pub src: i64,
    pub dst: i64,
    pub kind: &'static str,
    pub via: String,
    pub gain: f64,
}

impl Route {
    /// [src, dst, kind, gain, via]
    pub fn json(&self) -> Value {
        json!([self.src, self.dst, self.kind, num((self.gain * 1000.0).round() / 1000.0), self.via])
    }
}

/// A matrix-level extended key (cross-production).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtKey {
    pub label: String,
    pub targets: Vec<i64>,
    pub talk: Option<bool>,
    pub listen: Option<bool>,
}

impl ExtKey {
    pub fn json(&self) -> Value {
        let mut o = serde_json::Map::new();
        o.insert("label".into(), json!(self.label));
        o.insert("targets".into(), json!(self.targets));
        if let Some(t) = self.talk {
            o.insert("talk".into(), json!(t));
        }
        if let Some(l) = self.listen {
            o.insert("listen".into(), json!(l));
        }
        Value::Object(o)
    }
}

/// live keys: (gid, slot) -> "latch" | "press"
pub type Active = OMap<(i64, i64), &'static str>;
pub type Routes = OMap<(i64, i64), Route>;
/// (facility, relay 1-12) -> closed
pub type Relays = OMap<(i64, i64), bool>;

struct Adder<'a> {
    routes: &'a mut Routes,
}

impl Adder<'_> {
    fn add(&mut self, src: Option<i64>, dst: Option<i64>, kind: &'static str, via: impl FnOnce() -> String, gain: f64) {
        let (Some(src), Some(dst)) = (src, dst) else { return };
        if src == 0 || dst == 0 || src == dst {
            return;
        }
        let k = (src, dst);
        let replace = match self.routes.get(&k) {
            None => true,
            Some(cur) => gain > cur.gain || ((cur.kind == "cpl" || cur.kind == "pgm") && is_talk(kind)),
        };
        if replace {
            self.routes.set(k, Route { src, dst, kind, via: via(), gain });
        }
    }
}

/// The routes and relays for the current configuration and live state.
pub fn compute(
    profile: &Profile,
    facilities: &[FacilityConfig],
    active: &Active,
    xt: &HashSet<(i64, i64)>,
    ext_keys: &BTreeMap<i64, Vec<ExtKey>>,
    talent_muted: &HashSet<i64>,
) -> (Routes, Relays) {
    let mut routes = Routes::new();
    let mut a = Adder { routes: &mut routes };
    let mut inhibit: Vec<(Option<i64>, Option<i64>)> = Vec::new();
    let mut conferences: OMap<(i64, i64), Vec<i64>> = OMap::new();
    let mut events_on: HashSet<(i64, i64)> = HashSet::new();

    // ---- static routes: EPC permanent / external, camera party lines, IFB program feeds -----
    for (f, cfg) in facilities.iter().enumerate() {
        let fi = f as i64;
        let g = |b: i64| profile.gid(fi, b);
        let fname = profile.fname(fi);
        for e in &cfg.epc {
            let (src, dst) = (g(e.inp), g(e.out));
            match e.typ {
                0x40 => a.add(src, dst, "perm", || format!("{fname} EPC PERM"), 1.0),
                0x41 => inhibit.push((src, dst)),
                0x42 if xt.contains(&(fi, e.ext)) => {
                    a.add(src, dst, "xt", || format!("{fname} EPC XT{}", pad2(e.ext)), 1.0)
                }
                _ => {}
            }
        }
        for arr in 0..8usize {
            // MODEL: CPL = cameras hear each other
            let cams: Vec<Option<i64>> =
                slice(&cfg.cam, arr * 12, (arr + 1) * 12).iter().filter(|&&c| c != 0).map(|&c| g(c)).collect();
            if cfg.cam_flags.get(arr).copied().unwrap_or(0) & 0x80 != 0 && cams.len() > 1 {
                for &s in &cams {
                    for &d in &cams {
                        a.add(s, d, "cpl", || format!("{fname} CMA{} CPL", arr + 1), 0.7);
                    }
                }
            }
        }
        for i in 0..48usize {
            // MODEL: IFB bus carries program
            let bus = cfg.ifb_bus.get(i).copied().unwrap_or(0);
            let pgm = cfg.ifb_pgm.get(i).copied().unwrap_or(0);
            if bus != 0 && pgm != 0 && bus != 0xff && pgm != 0xff {
                a.add(g(pgm), g(bus), "pgm", || format!("{fname} IFB{} PGM", pad2(i as i64 + 1)), 1.0);
            }
        }
    }

    // ---- keys --------------------------------------------------------------------------
    for &(gid, slot) in active.keys() {
        let Ok(port) = profile.port(gid) else { continue };
        let (f, b) = (port.facility, port.local);
        let fi = f as i64;
        let cfg = &facilities[f];
        let g = |x: i64| profile.gid(fi, x);
        if slot >= 100 {
            // matrix-level extended key
            let ek = ext_keys.get(&gid).map(Vec::as_slice).unwrap_or(&[]);
            if let Some(key) = ek.get((slot - 100) as usize) {
                for &t in &key.targets {
                    if key.talk.unwrap_or(true) {
                        a.add(Some(gid), Some(t), "ext", || format!("{} {}", port.label, key.label), 1.0);
                    }
                    if key.listen == Some(true) {
                        a.add(Some(t), Some(gid), "listen", || format!("{} {}", port.label, key.label), 1.0);
                    }
                }
            }
            continue;
        }
        let Some(keys) = cfg.keys.get(&b) else { continue };
        if slot < 0 || slot as usize >= keys.len() {
            continue;
        }
        let [code, attr] = keys[slot as usize];
        if code == 0 || code == 0xff {
            continue;
        }
        let via = format!("{} key {}", port.label, slot + 1);
        if attr & 0x05 != 0 {
            // phantom code
            if attr == 0xc1 {
                let grp = cfg.groups.get(&b).map(Vec::as_slice).unwrap_or(&[]);
                let (s0, s1) = (((code - 1) * 6).max(0) as usize, (code * 6).max(0) as usize);
                for &t in slice(grp, s0, s1) {
                    if t != 0 {
                        a.add(Some(gid), g(t), "grp", || format!("{via} GRP{code}"), 1.0);
                    }
                }
            } else if attr == 0xc4 && (1..=12).contains(&code) {
                for &t in cfg.call.get((code - 1) as usize).map(Vec::as_slice).unwrap_or(&[]) {
                    if t != 0 {
                        a.add(Some(gid), g(t), "call", || format!("{via} CA{}", pad2(code)), 1.0);
                    }
                }
            } else if attr == 0xc3 && (1..=8).contains(&code) {
                for &t in slice(&cfg.cam, ((code - 1) * 12) as usize, (code * 12) as usize) {
                    if t != 0 {
                        a.add(Some(gid), g(t), "cam", || format!("{via} CMA{code}"), 1.0);
                    }
                }
            } else if attr == 0xcb && (1..=24).contains(&code) {
                let t = cfg.iso.get((code - 1) as usize).copied().unwrap_or(0);
                a.add(Some(gid), g(t), "iso", || format!("{via} IS{}", pad2(code)), 1.0);
            } else if attr == 0xc5 {
                let ck = (fi, code);
                if !conferences.contains_key(&ck) {
                    conferences.set(ck, Vec::new());
                }
                let m = conferences.get_mut(&ck).expect("just set");
                if !m.contains(&gid) {
                    m.push(gid);
                }
            } else if attr == 0xc6 {
                events_on.insert((fi, code));
            }
            continue;
        }
        let Some(target) = g(code) else { continue };
        if attr & 0x40 != 0 {
            a.add(Some(gid), Some(target), "talk", || via.clone(), 1.0);
        }
        if attr & 0x80 != 0 {
            a.add(Some(target), Some(gid), if attr & 0x20 != 0 { "listen-lm" } else { "listen" }, || via.clone(), 1.0);
        }
    }

    // ---- conferences and pegboard events ---------------------------------------------------
    for (&(f, n), members) in conferences.iter() {
        // MODEL: party line among members
        for &s in members {
            for &d in members {
                a.add(Some(s), Some(d), "conf", || format!("{} CNF{n}", profile.fname(f)), 1.0);
            }
        }
    }
    for (f, cfg) in facilities.iter().enumerate() {
        let fi = f as i64;
        for e in &cfg.epc {
            let t = e.typ;
            if t & 0x06 == 0x04 && events_on.contains(&(fi, e.ext)) {
                let (src, dst) = (profile.gid(fi, e.inp), profile.gid(fi, e.out));
                let via = || format!("{} EPC EV{}", profile.fname(fi), pad2(e.ext));
                if t & 0x40 != 0 {
                    a.add(src, dst, "event", via, 1.0);
                }
                if t & 0x80 != 0 {
                    a.add(dst, src, if t & 0x20 != 0 { "listen-lm" } else { "listen" }, via, 1.0);
                }
            }
        }
    }

    // ---- post-processing: L/M muting, IFB interrupt, inhibits ---------------------------------
    let mut talkers = HashSet::new();
    let mut talked_to = HashSet::new();
    for r in routes.values() {
        if is_talk(r.kind) {
            talkers.insert(r.src);
            talked_to.insert(r.dst);
        }
    }
    for r in routes.values_mut() {
        if r.kind == "listen-lm" && talkers.contains(&r.dst) {
            r.gain = 0.0; // listen/mute: muted while talking
        }
        if r.kind == "pgm" && talked_to.contains(&r.dst) {
            r.gain = 0.1; // MODEL: IFB interrupt dims program
        }
    }
    for (s, d) in inhibit {
        if let (Some(s), Some(d)) = (s, d) {
            routes.remove(&(s, d));
        }
    }

    // ---- talent microphones (IFB/Mic ports) are listen sources only; cough / MIC OFF mutes them --------
    let keys: Vec<(i64, i64)> = routes.keys().copied().collect();
    for k in keys {
        let r = routes.get_mut(&k).expect("listed");
        if profile.port(r.src).map(|p| p.kind) != Ok("ifb") {
            continue;
        }
        if !LISTEN_KINDS.contains(&r.kind) {
            routes.remove(&k);
        } else if talent_muted.contains(&r.src) {
            r.gain = 0.0;
        }
    }

    // ---- relays: close when a selected input talks to the relay's output bus ----------------
    let mut relays = Relays::new();
    for (f, cfg) in facilities.iter().enumerate() {
        let fi = f as i64;
        for r in 0..12usize {
            let out = cfg.relay_out.get(r).copied().unwrap_or(0);
            if out == 0 || out == 0xff {
                continue;
            }
            let dst = profile.gid(fi, out);
            let closed = routes.values().any(|rt| {
                Some(rt.dst) == dst
                    && is_talk(rt.kind)
                    && rt.gain > 0.0
                    && profile.port(rt.src).map(|sp| sp.facility == f && cfg.mask_bit(r, sp.local)).unwrap_or(false)
            });
            relays.set((fi, r as i64 + 1), closed);
        }
    }
    (routes, relays)
}
