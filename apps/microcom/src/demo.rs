// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Demo programming for every production, so a fresh matrix has something to route. Within each
//! production: 1-24 panels (1 = director, 2 = producer, 3 = TD, 4 = audio, 5-12 cameras CAM1-8,
//! 13-24 misc), 25-32 IFB/Mic, 33-48 remotes, 49-64 utility. Plus the MicroCOM 2026 people and places.

use crate::config::{key_labels, Epc, FacilityConfig};
use crate::js::num;
use crate::profile::{pad2, pad3, Profile};
use crate::routing::ExtKey;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const ROLES: [&str; 24] = [
    "DIR", "PRD", "TD", "AUD", "CAM1", "CAM2", "CAM3", "CAM4", "CAM5", "CAM6", "CAM7", "CAM8", "FM1", "FM2", "GFX",
    "VTR", "LD", "EVS", "SHD", "TX", "ENG", "RF", "CAP", "STG",
];
const TL: i64 = 0xc0;

fn ljust4(s: &str) -> String {
    format!("{s:<4}").chars().take(4).collect()
}

pub type Demo = (Vec<FacilityConfig>, BTreeMap<i64, Vec<ExtKey>>, BTreeMap<i64, String>);

fn ext(label: String, targets: Vec<i64>, listen: bool) -> ExtKey {
    ExtKey { label, targets, talk: Some(true), listen: Some(listen) }
}

pub fn build(profile: &Profile) -> Demo {
    let mut facs = Vec::new();
    let slice = profile.slice as usize;
    for f in 0..profile.facilities {
        let mut c = FacilityConfig { size: profile.mcom_size.min(96), ..Default::default() };
        for p in &profile.port_list[f * slice..(f + 1) * slice] {
            let b = p.local;
            let mn = match p.kind {
                "panel" if b as usize <= ROLES.len() => ROLES[b as usize - 1].to_string(),
                "panel" => format!("P{}", pad3(b)),
                "ifb" => format!("IF{}", pad2(b - 24)),
                "remote" => format!("R{}", pad2(b - 32)),
                "util" => format!("U{}", pad2(b - 48)),
                _ => format!("${}", pad3(b)),
            };
            c.mnemonic.insert(b, ljust4(&mn));
            c.attr.insert(b, TL | if p.kind == "ifb" { 0x02 } else { 0 });
            c.desc.insert(b, format!("{} {}", p.label, p.kind));
            c.term.insert(b, "0".into());
        }
        // panels: one of every 7800-series station across the production
        let types: [(i64, &str); 8] =
            [(1, "6"), (2, "4"), (3, "2"), (4, "8"), (13, "3"), (14, "9"), (15, "7"), (16, "5")];
        for b in 1..=24i64 {
            let t = types.iter().find(|(n, _)| *n == b).map(|(_, t)| *t).unwrap_or("1");
            c.term.insert(b, t.into());
            let mut keys = vec![[0i64, 0i64]; 40];
            let tl = |v: std::ops::Range<i64>| v.map(|t| (t, TL)).collect::<Vec<_>>();
            let plan: Vec<(i64, i64)> = match b {
                1 => vec![
                    (5, TL),
                    (6, TL),
                    (7, TL),
                    (8, TL),
                    (3, TL),
                    (4, TL),
                    (2, TL),
                    (25, TL),
                    (1, 0xc1),
                    (2, 0xc1),
                    (1, 0xc4),
                    (1, 0xc3),
                    (1, 0xc5),
                    (1, 0xc6),
                    (1, 0xcb),
                    (33, TL),
                ],
                2 => [vec![(1, TL), (4, TL)], tl(25..33), vec![(1, 0xc1), (1, 0xc5), (34, TL)]].concat(),
                3 => vec![(1, TL), (4, TL), (26, TL), (1, 0xc1), (1, 0xc5), (34, TL)],
                5..=12 => vec![(1, TL), (3, TL), (1, 0xc5)],
                _ => vec![(1, TL), (2, TL), (if b + 24 <= 48 { b + 24 } else { 33 }, TL)],
            };
            let labels = key_labels(t).unwrap_or_default();
            let slots: Vec<usize> = labels.iter().enumerate().filter(|(_, l)| !l.is_empty()).map(|(i, _)| i).collect();
            let extra: Vec<(i64, i64)> = (13..25).filter(|&t| t != b).map(|t| (t, TL)).chain(tl(26..33)).collect();
            let all = [plan, extra].concat();
            for i in 0..slots.len().min(all.len()) {
                keys[slots[i]] = [all[i].0, all[i].1];
            }
            c.keys.insert(b, keys);
            let mut g = vec![5, 6, 7, 8, 9, 10, 2, 3, 4];
            g.resize(24, 0);
            c.groups.insert(b, g);
        }
        c.call[0] = [vec![5, 6, 7, 8, 9, 10, 11, 12], vec![0; 16]].concat();
        c.call[1] = [vec![33, 34, 35, 36], vec![0; 20]].concat();
        c.cam[..8].copy_from_slice(&[5, 6, 7, 8, 9, 10, 11, 12]);
        c.cam_flags = vec![0x81, 0, 0, 0, 0, 0, 0, 0];
        c.iso[..8].copy_from_slice(&[5, 6, 7, 8, 9, 10, 11, 12]);
        for i in 0..8 {
            // IFB n -> bus 25+n, program from remote 41+n
            c.ifb_bus[i] = 25 + i as i64;
            c.ifb_pgm[i] = 41 + i as i64;
        }
        c.ifb_mode = 1;
        c.pgm_limit = 48;
        c.relay_out[0] = 49; // relay 1 follows talk into UTL01 (e.g. a cue light)
        c.relay_mask[0] = "ff".repeat(30);
        let e = |inp, out, typ, ext, comment: &str| Epc { inp, out, typ, ext, comment: comment.into() };
        c.epc = vec![
            e(33, 4, 0x40, 0xff, "R01 to AUD perm"),
            e(1, 49, 0xc4, 1, "EV01 DIR<>UTL01"),
            e(34, 1, 0x42, 1, "XT01 R02 to DIR"),
        ];
        c.keypad = ["$0..", "$1..", "$2.."].iter().map(|s| s.to_string()).collect();
        c.keypad.extend(std::iter::repeat_n("    ".to_string(), 12));
        c.keypad.extend(["IF..", "    ", "    "].iter().map(|s| s.to_string()));
        for (i, s) in ["CAMS", "PROD", "    ", "    "].iter().enumerate() {
            c.phantom[i] = s.to_string();
        }
        facs.push(c);
    }
    // cross-production extended keys: each director can talk to the next production's director and a
    // shared master control (last production, panel 1)
    let mut ext_keys: BTreeMap<i64, Vec<ExtKey>> = BTreeMap::new();
    let nf = profile.facilities as i64;
    let last = nf - 1;
    let g1 = |f: i64| profile.gid(f, 1).expect("panel 1");
    for f in 0..nf {
        let nxt = g1((f + 1) % nf);
        ext_keys.insert(
            g1(f),
            vec![ext(format!("P{}", pad2((f + 1) % nf + 1)), vec![nxt], true), ext("MCR".into(), vec![g1(last)], true)],
        );
    }
    // matrix panel models: every producer gets a 32-key M7832; master control gets a 64-key M7864
    let mut models: BTreeMap<i64, String> = BTreeMap::new();
    for f in 0..nf {
        let prd = profile.gid(f, 2).expect("panel 2");
        models.insert(prd, "M7832".into());
        ext_keys.insert(
            prd,
            (1..17).map(|i| ext(format!("D{}", pad2((f + i) % nf + 1)), vec![g1((f + i) % nf)], true)).collect(),
        );
    }
    models.insert(profile.gid(0, 2).expect("panel 2"), "M2026P".into()); // PROD01 producer: MicroCOM 2026 producer panel
    models.insert(profile.gid(0, 4).expect("panel 4"), "M2026".into()); // PROD01 audio: MicroCOM 2026 station
    let mcr = g1(last);
    models.insert(mcr, "M7864".into());
    let mut m: Vec<ExtKey> = (0..nf - 1).map(|f| ext(format!("D{}", pad2(f + 1)), vec![g1(f)], true)).collect();
    m.push(ext("ALL".into(), (0..nf - 1).map(g1).collect(), false));
    ext_keys.insert(mcr, m);
    (facs, ext_keys, models)
}

// ---- MicroCOM 2026 demo: people and places --------------------------------------------------------
const SITES: [(&str, &str, f64, f64); 8] = [
    ("Toronto", "Broadcast Centre", 43.6426, -79.3871),
    ("Vancouver", "Pacific Studios", 49.2827, -123.1207),
    ("Montreal", "Maison Radio", 45.5163, -73.5536),
    ("New York", "West 57th Studios", 40.7655, -73.9800),
    ("London", "White City", 51.5094, -0.2264),
    ("Sydney", "Harbour Studios", -33.8688, 151.2093),
    ("Tokyo", "Shibuya Broadcast", 35.6580, 139.7016),
    ("Calgary", "Foothills Centre", 51.0447, -114.0719),
];
const SHOWS: [&str; 32] = [
    "Hockey Night",
    "Morning Live",
    "Evening News",
    "Studio 4 Talk",
    "The Big Game",
    "Market Watch",
    "Late Show",
    "Weather Centre",
    "Drive Home",
    "Kids Club",
    "Election Desk",
    "Cooking Live",
    "Concert Hall",
    "Sports Desk",
    "Breakfast Show",
    "Arts Hour",
    "Global Report",
    "Soccer Sunday",
    "Tech Today",
    "Quiz Night",
    "Nature Live",
    "Courtside",
    "Health Matters",
    "Racing Live",
    "Comedy Hour",
    "World Cup",
    "News at Noon",
    "Music Awards",
    "Travel Show",
    "Science Now",
    "Gala Night",
    "Master Control",
];
const FIRST: [&str; 25] = [
    "Ava", "Ben", "Chloe", "Dev", "Elena", "Femi", "Grace", "Hiro", "Isla", "Jamal", "Kira", "Liam", "Maya", "Noah",
    "Olu", "Priya", "Quinn", "Rosa", "Sam", "Tara", "Uma", "Victor", "Wen", "Yara", "Zane",
];
const LAST: [&str; 26] = [
    "Adams", "Brooks", "Chen", "Dubois", "Evans", "Fischer", "Gupta", "Haddad", "Ito", "Jensen", "Kowalski", "Lopez",
    "Moreau", "Nakamura", "Okafor", "Patel", "Quinn", "Rossi", "Singh", "Tremblay", "Ueda", "Vargas", "Walsh", "Xu",
    "Young", "Zimmer",
];

fn role_of(mn: &str) -> Option<(&'static str, &'static str)> {
    Some(match mn {
        "DIR" => ("Director", "\u{1f3ac}"),
        "PRD" => ("Producer", "\u{1f4cb}"),
        "TD" => ("Technical Director", "\u{1f39b}\u{fe0f}"),
        "AUD" => ("Audio", "\u{1f39a}\u{fe0f}"),
        "FM1" => ("Floor Manager", "\u{1f9ed}"),
        "FM2" => ("Floor Manager 2", "\u{1f9ed}"),
        "GFX" => ("Graphics", "\u{1f5bc}\u{fe0f}"),
        "VTR" => ("Replay", "\u{23ea}"),
        "LD" => ("Lighting", "\u{1f4a1}"),
        "EVS" => ("Slo-mo", "\u{1f422}"),
        "SHD" => ("Shader", "\u{1f3a8}"),
        "TX" => ("Transmission", "\u{1f4e1}"),
        "ENG" => ("Engineer", "\u{1f527}"),
        "RF" => ("RF", "\u{1f4f6}"),
        "CAP" => ("Captions", "\u{1f4ac}"),
        "STG" => ("Stage", "\u{1f3ad}"),
        _ => return None,
    })
}

fn obj(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

pub type Meta = BTreeMap<i64, Map<String, Value>>;

pub fn build_meta(profile: &Profile, facs: &[FacilityConfig]) -> (Meta, Meta) {
    let (mut meta, mut fac_meta) = (Meta::new(), Meta::new());
    let mut n = 0usize;
    let slice = profile.slice as usize;
    let cam_no = |mn: &str| -> i64 { mn.get(3..).filter(|s| !s.is_empty()).and_then(|s| s.parse().ok()).unwrap_or(0) };
    for f in 0..profile.facilities {
        let (city, building, lat, lon) = SITES[(f / 4) % SITES.len()];
        fac_meta.insert(
            f as i64,
            obj(vec![
                ("name", json!(SHOWS[f % SHOWS.len()])),
                ("site", json!(city)),
                ("building", json!(building)),
                ("lat", num(lat)),
                ("lon", num(lon)),
            ]),
        );
        let floor = (f % 4) as i64 + 1;
        for p in &profile.port_list[f * slice..(f + 1) * slice] {
            let b = p.local;
            let mn = facs[f].mnemonic.get(&b).map(|s| s.trim().to_string()).unwrap_or_default();
            let mut person = format!("{} {}", FIRST[n % FIRST.len()], LAST[(n * 7) % LAST.len()]);
            n += 1;
            let base = || {
                obj(vec![
                    ("site", json!(city)),
                    ("building", json!(building)),
                    ("floor", json!(floor)),
                    ("lat", num(lat)),
                    ("lon", num(lon)),
                ])
            };
            let mut loc = base();
            let with = |mut l: Map<String, Value>, extra: Vec<(&str, Value)>| {
                for (k, v) in extra {
                    l.insert(k.into(), v);
                }
                l
            };
            let (role, emoji): (String, &str);
            if p.kind == "panel" {
                let cam = mn.starts_with("CAM");
                (role, emoji) = match role_of(&mn) {
                    Some((r, e)) => (r.to_string(), e),
                    None if cam => (format!("Camera {}", &mn[3..]), "\u{1f3a5}"),
                    None => ("Crew".into(), "\u{1f3a7}"),
                };
                if cam {
                    let c = cam_no(&mn);
                    loc = with(
                        loc,
                        vec![
                            ("room", json!(format!("Studio {}", f + 1))),
                            ("row", json!(1)),
                            ("seat", json!(c)),
                            ("x", json!(2 + 3 * c)),
                            ("y", json!(8)),
                        ],
                    );
                } else {
                    let i = if b <= 4 { b - 1 } else { b - 9 };
                    loc = with(
                        loc,
                        vec![
                            ("room", json!(format!("Control Room {}", f + 1))),
                            ("row", json!(i / 4 + 1)),
                            ("seat", json!(i % 4 + 1)),
                            ("x", num(1.5 + 1.6 * (i % 4) as f64)),
                            ("y", json!(2 + 2 * (i / 4))),
                        ],
                    );
                }
            } else if p.kind == "ifb" {
                (role, emoji) = (format!("Talent {}", b - 24), "\u{1f3a4}");
                loc = with(
                    loc,
                    vec![
                        ("room", json!(format!("Studio {}", f + 1))),
                        ("row", json!(2)),
                        ("seat", json!(b - 24)),
                        ("x", num(2.0 + 2.5 * (b - 24) as f64)),
                        ("y", json!(4)),
                    ],
                );
            } else if p.kind == "remote" {
                (role, emoji) = (format!("Remote {}", b - 32), "\u{1f6f0}\u{fe0f}");
                person = format!("{} {}", ["Arena", "Stadium", "Field", "Bureau"][(b % 4) as usize], b - 32);
                loc = obj(vec![
                    ("site", json!("Remote")),
                    ("lat", num(lat + 0.05 * ((b % 5) - 2) as f64)),
                    ("lon", num(lon + 0.07 * ((b % 3) - 1) as f64)),
                ]);
            } else {
                (role, emoji) = (format!("Utility {}", b - 48), "\u{1f50c}");
                person = format!("Utility {}", b - 48);
                loc = with(loc, vec![("room", json!("Equipment Room")), ("row", json!(1)), ("seat", json!(b - 48))]);
            }
            meta.insert(
                p.gid,
                obj(vec![
                    ("name", json!(person)),
                    ("role", json!(role)),
                    ("emoji", json!(emoji)),
                    ("location", Value::Object(loc)),
                ]),
            );
        }
    }
    (meta, fac_meta)
}
