// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! One production's (facility's) MicroCOM II configuration: bus names, terminal keys, groups, call and
//! camera arrays, ISOs, IFBs, relays and the EPC (pegboard) table, in the JSON shape the browser engine
//! and the MicroCOM III screen use (`FacilityJson`).

use crate::js::{py_int, py_int_key};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const EMPTY: i64 = 0xff;

/// terminal type -> (keys A, key offset K, blocks B, name) (spec 05 §6.10 and spec 02)
pub fn terminal(t: &str) -> Option<(usize, usize, usize, &'static str)> {
    Some(match t {
        "0" => (40, 6, 1, ""),
        "1" => (10, 6, 1, "M7880"),
        "2" => (20, 6, 2, "M7880/81"),
        "3" => (6, 2, 1, "M7880B"),
        "4" => (16, 12, 2, "M7880D"),
        "5" => (36, 6, 4, "M7880/F"),
        "6" => (36, 12, 4, "M7880D/F"),
        "7" => (10, 6, 1, "M7882/83"),
        "8" => (12, 8, 1, "M7884/85"),
        "9" => (6, 2, 1, "M7840"),
        _ => return None,
    })
}

fn nums(a: i64, b: i64) -> impl Iterator<Item = String> {
    (a..=b).map(|i| i.to_string())
}

/// slot -> physical key label per terminal type (spec 04 §2.2); None for an unknown type
pub fn key_labels(t: &str) -> Option<Vec<String>> {
    let ad = || ["A", "B", "C", "D"].into_iter().map(String::from);
    let blank = |n: usize| std::iter::repeat_n(String::new(), n);
    let second = || (1..=16).map(|i| format!("2:{i}"));
    Some(match t {
        "1" | "7" => nums(1, 6).chain(ad()).collect(),
        "2" => nums(1, 6).chain(ad()).chain(nums(7, 16)).collect(),
        "3" => ["1", "2"].into_iter().map(String::from).chain(ad()).collect(),
        "9" => ["#0", "#9", "#1", "#2", "#3", "#4"].into_iter().map(String::from).collect(),
        "4" => nums(1, 12).chain(ad()).collect(),
        "8" => nums(1, 8).chain(ad()).collect(),
        "5" => nums(1, 6).chain(ad()).chain(blank(10)).chain(second()).collect(),
        "6" => nums(1, 12).chain(ad()).chain(blank(4)).chain(second()).collect(),
        "0" => nums(1, 40).collect(),
        _ => return None,
    })
}

/// phantom families: attr byte -> (prefix, digits)
pub fn phantom_name(attr: i64, code: i64) -> Option<String> {
    let (p, d) = match attr {
        0xc1 => ("GRP", 1),
        0xc4 => ("CA", 2),
        0xc3 => ("CMA", 1),
        0xc5 => ("CNF", 1),
        0xc6 => ("EV", 2),
        0xcb => ("IS", 2),
        _ => return None,
    };
    Some(format!("{p}{code:0d$}"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Epc {
    pub inp: i64,
    pub out: i64,
    pub typ: i64,
    pub ext: i64,
    pub comment: String,
}

impl Epc {
    pub fn json(&self) -> Value {
        json!({"in": self.inp, "out": self.out, "type": self.typ, "ext": self.ext, "comment": self.comment})
    }
}

#[derive(Clone, Debug)]
pub struct FacilityConfig {
    pub size: i64,
    pub mnemonic: BTreeMap<i64, String>,
    pub attr: BTreeMap<i64, i64>,
    pub term: BTreeMap<i64, String>,
    pub desc: BTreeMap<i64, String>,
    pub overlay: BTreeMap<i64, String>,
    pub keypad: Vec<String>,
    pub phantom: Vec<String>,
    pub relay_out: Vec<i64>,
    pub relay_mask: Vec<String>,
    pub ifb_bus: Vec<i64>,
    pub ifb_pgm: Vec<i64>,
    pub ifb_mode: i64,
    pub pgm_limit: i64,
    pub cam: Vec<i64>,
    pub cam_flags: Vec<i64>,
    pub iso: Vec<i64>,
    pub call: Vec<Vec<i64>>,
    pub epc: Vec<Epc>,
    pub keys: BTreeMap<i64, Vec<[i64; 2]>>,
    pub groups: BTreeMap<i64, Vec<i64>>,
}

impl Default for FacilityConfig {
    fn default() -> Self {
        Self {
            size: 0,
            mnemonic: BTreeMap::new(),
            attr: BTreeMap::new(),
            term: BTreeMap::new(),
            desc: BTreeMap::new(),
            overlay: BTreeMap::new(),
            keypad: vec!["....".into(); 18],
            phantom: vec![String::new(); 60],
            relay_out: vec![0; 12],
            relay_mask: vec!["ff".repeat(30); 12],
            ifb_bus: vec![0; 48],
            ifb_pgm: vec![0; 48],
            ifb_mode: 0,
            pgm_limit: 0,
            cam: vec![0; 96],
            cam_flags: vec![0; 8],
            iso: vec![0; 24],
            call: vec![vec![0; 24]; 12],
            epc: Vec::new(),
            keys: BTreeMap::new(),
            groups: BTreeMap::new(),
        }
    }
}

/// The fields of a configuration, in FacilityJson order.
pub const FIELDS: [&str; 21] = [
    "size",
    "mnemonic",
    "attr",
    "term",
    "desc",
    "overlay",
    "keypad",
    "phantom",
    "relay_out",
    "relay_mask",
    "ifb_bus",
    "ifb_pgm",
    "ifb_mode",
    "pgm_limit",
    "cam",
    "cam_flags",
    "iso",
    "call",
    "epc",
    "keys",
    "groups",
];
pub const MAPS: [&str; 7] = ["mnemonic", "attr", "term", "desc", "overlay", "keys", "groups"];
pub const LISTS: [&str; 11] =
    ["keypad", "phantom", "relay_out", "relay_mask", "ifb_bus", "ifb_pgm", "cam", "cam_flags", "iso", "call", "epc"];
pub const SCALARS: [&str; 3] = ["size", "ifb_mode", "pgm_limit"];

fn map_json<T, F: Fn(&T) -> Value>(m: &BTreeMap<i64, T>, f: F) -> Value {
    Value::Object(m.iter().map(|(k, v)| (k.to_string(), f(v))).collect())
}

fn int_of(v: &Value, what: &str) -> Result<i64, String> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
            .ok_or_else(|| format!("{what} must be whole numbers")),
        _ => Err(format!("{what} must be whole numbers")),
    }
}

fn str_of(v: &Value, what: &str) -> Result<String, String> {
    v.as_str().map(String::from).ok_or_else(|| format!("{what} must be strings"))
}

fn list_of<'a>(v: &'a Value, what: &str) -> Result<&'a Vec<Value>, String> {
    v.as_array().ok_or_else(|| format!("{what} must be a list"))
}

fn ints(v: &Value, what: &str) -> Result<Vec<i64>, String> {
    list_of(v, what)?.iter().map(|x| int_of(x, what)).collect()
}

fn pair(v: &Value) -> Result<[i64; 2], String> {
    match v.as_array().map(|a| a.as_slice()) {
        Some([c, a]) => Ok([int_of(c, "keys")?, int_of(a, "keys")?]),
        _ => Err("keys must be lists of [code, attr] pairs".into()),
    }
}

fn epc_of(v: &Value) -> Result<Epc, String> {
    let o = v.as_object().ok_or("epc entries must be {in, out, type, ext, comment}")?;
    let i = |k: &str| o.get(k).map(|x| int_of(x, "epc")).unwrap_or(Ok(0));
    Ok(Epc {
        inp: i("in")?,
        out: i("out")?,
        typ: i("type")?,
        ext: i("ext")?,
        comment: o.get("comment").and_then(|c| c.as_str()).unwrap_or("").to_string(),
    })
}

impl FacilityConfig {
    pub fn to_json(&self) -> Value {
        let s = |m: &BTreeMap<i64, String>| map_json(m, |v| json!(v));
        let mut o = Map::new();
        o.insert("size".into(), json!(self.size));
        o.insert("mnemonic".into(), s(&self.mnemonic));
        o.insert("attr".into(), map_json(&self.attr, |v| json!(v)));
        o.insert("term".into(), s(&self.term));
        o.insert("desc".into(), s(&self.desc));
        o.insert("overlay".into(), s(&self.overlay));
        o.insert("keypad".into(), json!(self.keypad));
        o.insert("phantom".into(), json!(self.phantom));
        o.insert("relay_out".into(), json!(self.relay_out));
        o.insert("relay_mask".into(), json!(self.relay_mask));
        o.insert("ifb_bus".into(), json!(self.ifb_bus));
        o.insert("ifb_pgm".into(), json!(self.ifb_pgm));
        o.insert("ifb_mode".into(), json!(self.ifb_mode));
        o.insert("pgm_limit".into(), json!(self.pgm_limit));
        o.insert("cam".into(), json!(self.cam));
        o.insert("cam_flags".into(), json!(self.cam_flags));
        o.insert("iso".into(), json!(self.iso));
        o.insert("call".into(), json!(self.call));
        o.insert("epc".into(), Value::Array(self.epc.iter().map(Epc::json).collect()));
        o.insert("keys".into(), map_json(&self.keys, |v| json!(v)));
        o.insert("groups".into(), map_json(&self.groups, |v| json!(v)));
        Value::Object(o)
    }

    /// A configuration from its saved JSON (fields left out keep their defaults; bad ones are skipped).
    pub fn from_json(d: &Map<String, Value>) -> FacilityConfig {
        let mut c = FacilityConfig::default();
        for f in FIELDS {
            if let Some(v) = d.get(f) {
                let _ = c.set_field(f, v, false);
            }
        }
        c
    }

    /// One field set from JSON. Maps take {bus: value} and merge (null deletes) when `merge`, else
    /// replace; lists and scalars are replaced whole.
    pub fn set_field(&mut self, field: &str, val: &Value, merge: bool) -> Result<(), String> {
        if MAPS.contains(&field) {
            let obj = val.as_object().ok_or_else(|| format!("{field} must be an object of {{bus: value}}"))?;
            macro_rules! upd {
                ($m:expr, $parse:expr) => {{
                    if !merge {
                        $m.clear();
                    }
                    for (k, v) in obj {
                        let ik = py_int_key(k)?;
                        if v.is_null() {
                            $m.remove(&ik);
                        } else {
                            $m.insert(ik, $parse(v)?);
                        }
                    }
                }};
            }
            match field {
                "mnemonic" => upd!(self.mnemonic, |v| str_of(v, field)),
                "term" => upd!(self.term, |v| str_of(v, field)),
                "desc" => upd!(self.desc, |v| str_of(v, field)),
                "overlay" => upd!(self.overlay, |v| str_of(v, field)),
                "attr" => upd!(self.attr, |v| int_of(v, field)),
                "groups" => upd!(self.groups, |v| ints(v, field)),
                _ => upd!(self.keys, |v: &Value| list_of(v, field)?.iter().map(pair).collect::<Result<Vec<_>, _>>()),
            }
            return Ok(());
        }
        if LISTS.contains(&field) {
            let old_len = match field {
                "keypad" => self.keypad.len(),
                "phantom" => self.phantom.len(),
                "relay_out" => self.relay_out.len(),
                "relay_mask" => self.relay_mask.len(),
                "ifb_bus" => self.ifb_bus.len(),
                "ifb_pgm" => self.ifb_pgm.len(),
                "cam" => self.cam.len(),
                "cam_flags" => self.cam_flags.len(),
                "iso" => self.iso.len(),
                "call" => self.call.len(),
                _ => self.epc.len(),
            };
            let list = val.as_array();
            if merge && (list.is_none() || (field != "epc" && list.map(Vec::len) != Some(old_len))) {
                return Err(format!("{field} must be a list of {old_len}"));
            }
            let list = list.ok_or_else(|| format!("{field} must be a list"))?;
            let strs = || list.iter().map(|x| str_of(x, field)).collect::<Result<Vec<_>, _>>();
            match field {
                "keypad" => self.keypad = strs()?,
                "phantom" => self.phantom = strs()?,
                "relay_mask" => self.relay_mask = strs()?,
                "relay_out" => self.relay_out = ints(val, field)?,
                "ifb_bus" => self.ifb_bus = ints(val, field)?,
                "ifb_pgm" => self.ifb_pgm = ints(val, field)?,
                "cam" => self.cam = ints(val, field)?,
                "cam_flags" => self.cam_flags = ints(val, field)?,
                "iso" => self.iso = ints(val, field)?,
                "call" => self.call = list.iter().map(|x| ints(x, field)).collect::<Result<_, _>>()?,
                _ => self.epc = list.iter().map(epc_of).collect::<Result<_, _>>()?,
            }
            return Ok(());
        }
        if SCALARS.contains(&field) {
            let n = py_int(val)?;
            match field {
                "size" => self.size = n,
                "ifb_mode" => self.ifb_mode = n,
                _ => self.pgm_limit = n,
            }
            return Ok(());
        }
        Err(format!("unknown configuration field '{field}'"))
    }

    pub fn mask_bit(&self, relay: usize, bus: i64) -> bool {
        if !(1..=240).contains(&bus) {
            return false;
        }
        let Some(hex) = self.relay_mask.get(relay) else { return false };
        let i = ((bus - 1) >> 3) as usize;
        let byte = hex
            .as_bytes()
            .get(i * 2..i * 2 + 2)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .unwrap_or(0);
        (byte >> ((bus - 1) & 7)) & 1 == 1
    }

    /// IFB number from an 'IFnn' mnemonic (spec 03), else 0.
    pub fn ifb_number_of(&self, bus: i64) -> i64 {
        let mn: Vec<char> = self.mnemonic.get(&bus).map(|s| s.chars().collect()).unwrap_or_default();
        let head: String = mn.iter().take(2).collect::<String>().to_uppercase();
        let d: String = mn.iter().skip(2).take(2).collect::<String>();
        let d = d.trim();
        if head == "IF" && !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) {
            let n: i64 = d.parse().unwrap_or(0);
            if (1..=48).contains(&n) {
                return n;
            }
        }
        0
    }
}

/// `list.slice(a, b)` that never panics.
pub fn slice<T>(v: &[T], a: usize, b: usize) -> &[T] {
    let a = a.min(v.len());
    &v[a..b.min(v.len()).max(a)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_masks() {
        assert_eq!(key_labels("5").unwrap().len(), 36);
        assert_eq!(key_labels("6").unwrap()[16], "");
        assert_eq!(phantom_name(0xc4, 3).as_deref(), Some("CA03"));
        let mut c = FacilityConfig::default();
        assert!(c.mask_bit(0, 1) && c.mask_bit(0, 240) && !c.mask_bit(0, 241));
        c.relay_mask[1] = format!("02{}", "00".repeat(29));
        assert!(c.mask_bit(1, 2) && !c.mask_bit(1, 1));
        c.mnemonic.insert(25, "if07".into());
        assert_eq!(c.ifb_number_of(25), 7);
        let back = FacilityConfig::from_json(c.to_json().as_object().unwrap());
        assert_eq!(back.to_json(), c.to_json());
    }
}
