// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The matrix engine: production configurations, live key state, routes, relays, the event log,
//! persistence and the broadcasts every connection hears (`outbox`).

use crate::config::{key_labels, phantom_name, terminal, FacilityConfig};
use crate::js::{norm, py_int_key, py_str};
use crate::profile::{pad2, pad3, Profile};
use crate::routing::{compute, Active, ExtKey, Relays, Routes};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// panel model -> keys
pub fn panel_capacity(model: &str) -> Option<i64> {
    match model {
        "M7832" | "M2026" | "M2026P" => Some(32),
        "M7864" => Some(64),
        _ => None,
    }
}

const META_FIELDS: [&str; 4] = ["name", "role", "emoji", "location"];
const LOCATION_FIELDS: [&str; 10] = ["site", "building", "floor", "room", "row", "seat", "x", "y", "lat", "lon"];
const FAC_FIELDS: [&str; 5] = ["name", "site", "building", "lat", "lon"];
const SAVE_DELAY_S: f64 = 1.0;

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Talent {
    pub mic: bool,
    pub cough: bool,
}

impl Default for Talent {
    fn default() -> Self {
        Talent { mic: true, cough: false }
    }
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub id: u64,
    pub t: f64,
    pub kind: String,
    pub text: String,
    pub facility: Option<i64>,
}

impl LogEntry {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "t": self.t, "kind": self.kind, "text": self.text, "facility": self.facility})
    }
}

pub struct Engine {
    pub profile: Profile,
    pub facilities: Vec<FacilityConfig>,
    pub active: Active,
    /// (facility, n) external triggers on
    pub xt: HashSet<(i64, i64)>,
    pub ext_keys: BTreeMap<i64, Vec<ExtKey>>,
    pub panel_models: BTreeMap<i64, String>,
    pub talent: BTreeMap<i64, Talent>,
    pub meta: BTreeMap<i64, Map<String, Value>>,
    pub fac_meta: BTreeMap<i64, Map<String, Value>>,
    pub routes: Routes,
    pub relays: Relays,
    pub events: Vec<LogEntry>,
    pub seq: u64,
    /// What was published since the host last collected it: every connection hears it.
    pub outbox: Vec<Value>,
    dirty_config: bool,
    pub save_due: f64,
}

fn obj_of(v: Option<&Value>) -> Map<String, Value> {
    v.and_then(|v| v.as_object()).cloned().unwrap_or_default()
}

fn int_map<T>(v: Option<&Value>, f: impl Fn(&Value) -> Option<T>) -> BTreeMap<i64, T> {
    obj_of(v).iter().filter_map(|(k, v)| Some((py_int_key(k).ok()?, f(v)?))).collect()
}

/// An extended-key list from JSON (`{label, targets, talk?, listen?}` each).
pub fn ext_keys_of(v: &Value, ports: i64) -> Result<Vec<ExtKey>, String> {
    let list = v.as_array().ok_or("keys must be a list of {label, targets, talk, listen}")?;
    list.iter()
        .map(|k| {
            let o = k.as_object().ok_or("keys must be a list of {label, targets, talk, listen}")?;
            let label = match o.get("label") {
                Some(Value::String(s)) => s.clone(),
                Some(v) if !v.is_null() => crate::js::js_string(v),
                _ => return Err("an extended key needs a label".to_string()),
            };
            let targets = o
                .get("targets")
                .and_then(|t| t.as_array())
                .ok_or("an extended key needs targets: [port, ...]")?
                .iter()
                .map(|t| match t.as_i64() {
                    Some(g) if (1..=ports).contains(&g) => Ok(g),
                    _ => Err(format!("target {t} out of range 1..{ports}")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let flag = |n: &str| o.get(n).filter(|v| !v.is_null()).map(crate::js::truthy);
            Ok(ExtKey { label, targets, talk: flag("talk"), listen: flag("listen") })
        })
        .collect()
}

impl Engine {
    /// An engine, from saved state if there is one (else every production unconfigured).
    pub fn new(profile: Profile, state: Option<&Value>) -> Engine {
        let n = profile.facilities;
        let mut e = Engine {
            profile,
            facilities: vec![FacilityConfig::default(); n],
            active: Active::new(),
            xt: HashSet::new(),
            ext_keys: BTreeMap::new(),
            panel_models: BTreeMap::new(),
            talent: BTreeMap::new(),
            meta: BTreeMap::new(),
            fac_meta: BTreeMap::new(),
            routes: Routes::new(),
            relays: Relays::new(),
            events: Vec::new(),
            seq: 0,
            outbox: Vec::new(),
            dirty_config: false,
            save_due: 0.0,
        };
        if let Some(s) = state {
            e.load(s);
        }
        e.recompute(false);
        e
    }

    // ---- persistence -------------------------------------------------------------------
    pub fn load(&mut self, d: &Value) {
        if let Some(fs) = d.get("facilities").and_then(|v| v.as_array()) {
            for (i, fc) in fs.iter().take(self.facilities.len()).enumerate() {
                if let Some(o) = fc.as_object() {
                    self.facilities[i] = FacilityConfig::from_json(o);
                }
            }
        }
        let ports = self.profile.ports;
        self.ext_keys = int_map(d.get("extKeys"), |v| ext_keys_of(v, ports).ok());
        self.panel_models = int_map(d.get("panelModels"), |v| v.as_str().map(String::from));
        self.meta = int_map(d.get("meta"), |v| v.as_object().cloned());
        self.fac_meta = int_map(d.get("facMeta"), |v| v.as_object().cloned());
    }

    /// What is saved (microcom.json).
    pub fn state(&self) -> Value {
        let facs: Vec<Value> = (0..self.facilities.len())
            .map(|i| if self.configured(i) { self.facilities[i].to_json() } else { Value::Null })
            .collect();
        json!({"facilities": facs, "extKeys": self.ext_keys_json(), "panelModels": self.panel_models_json(),
            "talent": self.talent_json(), "meta": self.meta_json(), "facMeta": self.fac_meta_json()})
    }

    pub fn configured(&self, f: usize) -> bool {
        let c = &self.facilities[f];
        c.size != 0 || !c.keys.is_empty() || !c.epc.is_empty()
    }

    // ---- events / pub-sub ----------------------------------------------------------------
    pub fn log(&mut self, kind: &str, text: &str, facility: Option<i64>) {
        self.seq += 1;
        let e = LogEntry { id: self.seq, t: now(), kind: kind.into(), text: text.into(), facility };
        let msg = json!({"t": "event", "e": e.json()});
        self.events.push(e);
        if self.events.len() > 1000 {
            self.events.remove(0);
        }
        self.publish(msg);
    }

    pub fn publish(&mut self, msg: Value) {
        self.outbox.push(msg);
    }

    pub fn changed_config(&mut self) {
        self.dirty_config = true;
    }

    /// The coalesced configuration broadcast (the first half of a tick): recompute and a fresh snapshot.
    pub fn flush(&mut self) -> bool {
        if !self.dirty_config {
            return false;
        }
        self.dirty_config = false;
        self.recompute(true);
        let s = self.snapshot();
        self.publish(json!({"t": "snapshot", "state": s}));
        true
    }

    /// One ticker step (every 0.15 s): coalesces state broadcasts. True when a save is due now.
    pub fn tick(&mut self) -> bool {
        if self.flush() {
            self.save_due = now() + SAVE_DELAY_S;
        }
        if self.save_due != 0.0 && now() > self.save_due {
            self.save_due = 0.0;
            return true;
        }
        false
    }

    fn save_soon(&mut self) {
        self.save_due = now() + SAVE_DELAY_S;
    }

    // ---- live control ------------------------------------------------------------------------
    pub fn key(&mut self, gid: i64, slot: i64, action: &str) -> Result<(), String> {
        let p = self.profile.port(gid)?.clone();
        let k = (gid, slot);
        let before = self.active.contains_key(&k);
        match action {
            "press" if !before => self.active.set(k, "press"),
            "release" if self.active.get(&k) == Some(&"press") => {
                self.active.remove(&k);
            }
            "toggle" if before => {
                self.active.remove(&k);
            }
            "toggle" => self.active.set(k, "latch"),
            _ => {}
        }
        let after = self.active.contains_key(&k);
        if after != before {
            let lbl = self.key_label(gid, slot);
            self.log(
                "key",
                &format!("{} {} {}", p.label, lbl, if after { "ON" } else { "off" }),
                Some(p.facility as i64),
            );
            self.recompute(true);
        }
        Ok(())
    }

    pub fn set_xt(&mut self, f: i64, n: i64, on: bool) {
        let k = (f, n);
        if self.xt.contains(&k) != on {
            if on {
                self.xt.insert(k);
            } else {
                self.xt.remove(&k);
            }
            self.log("xt", &format!("external trigger XT{} {}", pad2(n), if on { "ON" } else { "off" }), Some(f));
            self.recompute(true);
        }
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.xt.clear();
        self.log("key", "all keys and triggers cleared", None);
        self.recompute(true);
    }

    pub fn set_ext_keys(&mut self, gid: i64, keys: Vec<ExtKey>) -> Result<(), String> {
        let label = self.profile.port(gid)?.label.clone();
        let n = keys.len();
        self.ext_keys.insert(gid, keys);
        let drop: Vec<(i64, i64)> = self.active.keys().filter(|(g, s)| *g == gid && *s >= 100).copied().collect();
        for k in drop {
            self.active.remove(&k);
        }
        self.log("config", &format!("{label}: {n} extended keys"), None);
        self.changed_config();
        self.save_soon();
        Ok(())
    }

    pub fn set_panel_model(&mut self, gid: i64, model: Option<String>) -> Result<(), String> {
        if let Some(m) = &model {
            if panel_capacity(m).is_none() {
                return Err(format!("unknown panel model '{m}'"));
            }
        }
        let p = self.profile.port(gid)?.clone();
        let what = model.clone().unwrap_or_else(|| "from MCOM terminal type".into());
        match model {
            Some(m) => self.panel_models.insert(gid, m),
            None => self.panel_models.remove(&gid),
        };
        self.log("config", &format!("{}: panel {what}", p.label), Some(p.facility as i64));
        self.changed_config();
        self.save_soon();
        Ok(())
    }

    pub fn talent_state(&self, gid: i64) -> Talent {
        self.talent.get(&gid).copied().unwrap_or_default()
    }

    pub fn set_talent(&mut self, gid: i64, mic: Option<bool>, cough: Option<bool>) -> Result<(), String> {
        let p = self.profile.port(gid)?.clone();
        if p.kind != "ifb" {
            return Err(format!("{} is not a talent (IFB/Mic) position", p.label));
        }
        let before = self.talent_state(gid);
        let mut st = before;
        if let Some(m) = mic {
            st.mic = m;
        }
        if let Some(c) = cough {
            st.cough = c;
        }
        if st == before {
            return Ok(());
        }
        self.talent.insert(gid, st);
        let f = Some(p.facility as i64);
        if st.mic != before.mic {
            self.log("talent", &format!("{} mic {}", p.label, if st.mic { "ON" } else { "OFF" }), f);
        }
        if st.cough != before.cough {
            self.log("talent", &format!("{} cough {}", p.label, if st.cough { "down" } else { "up" }), f);
        }
        self.recompute(true);
        Ok(())
    }

    // ---- people and places (MicroCOM 2026) ---------------------------------------------------
    pub fn set_meta(&mut self, gid: i64, meta: &Value) -> Result<(), String> {
        self.profile.port(gid)?;
        let mut cur = self.meta.get(&gid).cloned().unwrap_or_default();
        for (k, v) in obj_of(Some(meta)) {
            if !META_FIELDS.contains(&k.as_str()) {
                return Err(format!("unknown field '{k}'"));
            }
            if k == "location" {
                let mut loc = obj_of(cur.get("location"));
                match &v {
                    Value::Object(o) => {
                        for (lk, lv) in o {
                            if !LOCATION_FIELDS.contains(&lk.as_str()) {
                                return Err(format!("unknown location field '{lk}'"));
                            }
                            loc.insert(lk.clone(), norm(lv.clone()));
                        }
                    }
                    Value::String(s) if !s.is_empty() => return Err("unknown location field '0'".into()),
                    Value::Array(a) if !a.is_empty() => return Err("unknown location field '0'".into()),
                    _ => {}
                }
                cur.insert("location".into(), Value::Object(loc));
            } else if v.is_null() || v.as_str() == Some("") {
                cur.shift_remove(&k);
            } else {
                cur.insert(k, Value::String(py_str(&v).chars().take(64).collect()));
            }
        }
        self.meta.insert(gid, cur.clone());
        self.publish(json!({"t": "meta", "gid": gid, "meta": cur}));
        self.save_soon();
        Ok(())
    }

    pub fn set_fac_meta(&mut self, f: i64, meta: &Value) -> Result<(), String> {
        if !(f >= 0 && f < self.profile.facilities as i64) {
            return Err("no such production".into());
        }
        let mut cur = self.fac_meta.get(&f).cloned().unwrap_or_default();
        for (k, v) in obj_of(Some(meta)) {
            if !FAC_FIELDS.contains(&k.as_str()) {
                return Err(format!("unknown field '{k}'"));
            }
            cur.insert(k, norm(v));
        }
        self.fac_meta.insert(f, cur.clone());
        self.publish(json!({"t": "facmeta", "facility": f, "meta": cur}));
        self.save_soon();
        Ok(())
    }

    // ---- configuration API (MicroCOM III) ------------------------------------------------------
    pub fn get_config(&self, f: i64) -> Result<Value, String> {
        usize::try_from(f)
            .ok()
            .and_then(|i| self.facilities.get(i))
            .map(|c| c.to_json())
            .ok_or_else(|| "list index out of range".into())
    }

    /// Merge changes into a production's configuration. Maps take {bus: value} (null deletes), lists
    /// and scalars are replaced whole. A bad field stops there (the fields before it stay changed).
    pub fn set_config(&mut self, f: i64, changes: &Value) -> Result<(), String> {
        let idx = usize::try_from(f).ok().filter(|&i| i < self.facilities.len()).ok_or("list index out of range")?;
        let ch = obj_of(Some(changes));
        for (field, val) in &ch {
            self.facilities[idx].set_field(field, val, true)?;
        }
        let names: Vec<&str> = ch.keys().map(String::as_str).collect();
        self.log("config", &format!("{} configuration changed: {}", self.profile.fname(f), names.join(", ")), Some(f));
        self.changed_config();
        Ok(())
    }

    pub fn recompute(&mut self, log: bool) {
        let muted: HashSet<i64> = self.talent.iter().filter(|(_, t)| !t.mic || t.cough).map(|(g, _)| *g).collect();
        let (routes, relays) = compute(&self.profile, &self.facilities, &self.active, &self.xt, &self.ext_keys, &muted);
        if log {
            let changes: Vec<(i64, i64, bool)> = relays
                .iter()
                .filter(|(k, c)| self.relays.get(k).copied().unwrap_or(false) != **c)
                .map(|(k, c)| (k.0, k.1, *c))
                .collect();
            for (f, r, closed) in changes {
                self.log("relay", &format!("relay {r} {}", if closed { "CLOSED" } else { "open" }), Some(f));
            }
        }
        self.routes = routes;
        self.relays = relays;
        let msg = json!({"t": "routes", "routes": self.routes_json(), "relays": self.relay_json(),
            "active": self.active_json(), "xt": self.xt_json(), "talent": self.talent_json()});
        self.publish(msg);
    }

    // ---- views ----------------------------------------------------------------------------------
    pub fn key_label(&self, gid: i64, slot: i64) -> String {
        if slot >= 100 {
            let ek = self.ext_keys.get(&gid).map(Vec::as_slice).unwrap_or(&[]);
            return match ek.get((slot - 100) as usize) {
                Some(k) => k.label.clone(),
                None => format!("X{}", slot - 99),
            };
        }
        format!("key {}", slot + 1)
    }

    pub fn describe_key(&self, f: usize, code: i64, attr: i64) -> Map<String, Value> {
        let cfg = &self.facilities[f];
        let mut o = Map::new();
        if code == 0 || code == 0xff {
            o.insert("kind".into(), json!("empty"));
            o.insert("name".into(), json!(""));
        } else if let Some(name) = phantom_name(attr, code) {
            o.insert("kind".into(), json!("phantom"));
            o.insert("name".into(), json!(name));
        } else {
            let mode: String = [('T', 0x40), ('L', 0x80), ('M', 0x20)]
                .iter()
                .filter(|(_, b)| attr & b != 0)
                .map(|(c, _)| *c)
                .collect();
            o.insert("kind".into(), json!("bus"));
            o.insert("name".into(), json!(cfg.mnemonic.get(&code).cloned().unwrap_or_else(|| pad3(code))));
            o.insert("bus".into(), json!(code));
            o.insert("target".into(), json!(self.profile.gid(f as i64, code)));
            o.insert("mode".into(), json!(mode));
        }
        o
    }

    pub fn station(&self, gid: i64) -> Result<Value, String> {
        let p = self.profile.port(gid)?;
        let cfg = &self.facilities[p.facility];
        let ttype = cfg.term.get(&p.local).cloned().unwrap_or_else(|| "0".into());
        let mut out: Vec<Value> = Vec::new();
        let on = |slot: i64| json!(self.active.get(&(gid, slot)).copied());
        if let Some(keys) = cfg.keys.get(&p.local).filter(|k| !k.is_empty()) {
            let nkeys = if ttype != "0" { terminal(&ttype).or(terminal("0")).map(|t| t.0).unwrap_or(40) } else { 40 };
            let labels = key_labels(&ttype).or_else(|| key_labels("0")).unwrap_or_default();
            for s in 0..40usize.min(nkeys.max(labels.len())) {
                let lbl = labels.get(s).cloned().unwrap_or_default();
                if lbl.is_empty() {
                    continue;
                }
                let [code, attr] = *keys.get(s).ok_or_else(|| format!("{} has no key {}", p.label, s + 1))?;
                let mut o = self.describe_key(p.facility, code, attr);
                o.insert("slot".into(), json!(s));
                o.insert("label".into(), json!(lbl));
                o.insert("code".into(), json!(code));
                o.insert("attr".into(), json!(attr));
                o.insert("on".into(), on(s as i64));
                out.push(Value::Object(o));
            }
        }
        for (i, k) in self.ext_keys.get(&gid).map(Vec::as_slice).unwrap_or(&[]).iter().enumerate() {
            out.push(json!({"slot": 100 + i, "label": format!("X{}", i + 1), "kind": "ext", "name": k.label,
                "targets": k.targets, "on": on(100 + i as i64)}));
        }
        let model = self.panel_models.get(&gid).cloned();
        let mut talent = Value::Null;
        if p.kind == "ifb" {
            let n = cfg.ifb_number_of(p.local);
            let pg = if n > 0 { cfg.ifb_pgm.get((n - 1) as usize).copied().unwrap_or(0) } else { 0 };
            let pgm = if n > 0 && pg != 0 && pg != 0xff { self.profile.gid(p.facility as i64, pg) } else { None };
            let t = self.talent_state(gid);
            talent = json!({"mic": t.mic, "cough": t.cough, "ifb": n, "pgm": pgm});
        }
        let capacity = model.as_deref().and_then(panel_capacity).unwrap_or(0);
        let type_name = terminal(&ttype).map(|t| t.3).unwrap_or("");
        Ok(json!({"talent": talent, "gid": gid, "label": p.label, "kind": p.kind, "facility": p.facility,
            "panelModel": model, "capacity": capacity, "local": p.local, "type": ttype, "typeName": type_name,
            "mnemonic": cfg.mnemonic.get(&p.local).cloned().unwrap_or_default(),
            "overlay": cfg.overlay.get(&p.local).cloned().unwrap_or_default(),
            "keys": out, "groups": cfg.groups.get(&p.local).cloned().unwrap_or_default()}))
    }

    pub fn ports_json(&self) -> Value {
        Value::Array(
            self.profile
                .port_list
                .iter()
                .map(|p| {
                    let cfg = &self.facilities[p.facility];
                    let has = cfg.keys.get(&p.local).map(|k| !k.is_empty()).unwrap_or(false)
                        || self.ext_keys.contains_key(&p.gid);
                    json!([
                        p.gid,
                        p.kind,
                        p.label,
                        cfg.mnemonic.get(&p.local).cloned().unwrap_or_default(),
                        cfg.overlay.get(&p.local).cloned().unwrap_or_default(),
                        cfg.term.get(&p.local).cloned().unwrap_or_default(),
                        has as i64
                    ])
                })
                .collect(),
        )
    }

    pub fn facilities_json(&self) -> Value {
        Value::Array(
            self.facilities
                .iter()
                .enumerate()
                .map(|(f, c)| {
                    json!({"id": f, "configured": self.configured(f), "size": c.size, "ifbMode": c.ifb_mode,
                        "pgmLimit": c.pgm_limit, "keypad": c.keypad, "phantom": c.phantom, "relayOut": c.relay_out,
                        "epc": c.epc.iter().map(|e| e.json()).collect::<Vec<_>>(), "call": c.call, "cam": c.cam,
                        "camFlags": c.cam_flags, "iso": c.iso, "ifbBus": c.ifb_bus, "ifbPgm": c.ifb_pgm})
                })
                .collect(),
        )
    }

    pub fn routes_json(&self) -> Value {
        Value::Array(self.routes.values().map(|r| r.json()).collect())
    }

    pub fn relay_json(&self) -> Value {
        let mut v: Vec<(i64, i64, bool)> = self.relays.iter().map(|(k, c)| (k.0, k.1, *c)).collect();
        v.sort_by_key(|x| (x.0, x.1));
        json!(v.into_iter().map(|(f, r, c)| json!([f, r, c])).collect::<Vec<_>>())
    }

    pub fn active_json(&self) -> Value {
        Value::Array(self.active.iter().map(|((g, s), m)| json!([g, s, m])).collect())
    }

    pub fn xt_json(&self) -> Value {
        let mut v: Vec<(i64, i64)> = self.xt.iter().copied().collect();
        v.sort();
        json!(v.into_iter().map(|(f, n)| json!([f, n])).collect::<Vec<_>>())
    }

    pub fn talent_json(&self) -> Value {
        Value::Object(
            self.talent.iter().map(|(g, t)| (g.to_string(), json!({"mic": t.mic, "cough": t.cough}))).collect(),
        )
    }

    pub fn ext_keys_json(&self) -> Value {
        Value::Object(
            self.ext_keys
                .iter()
                .map(|(g, ks)| (g.to_string(), Value::Array(ks.iter().map(ExtKey::json).collect())))
                .collect(),
        )
    }

    pub fn panel_models_json(&self) -> Value {
        Value::Object(self.panel_models.iter().map(|(g, m)| (g.to_string(), json!(m))).collect())
    }

    pub fn meta_json(&self) -> Value {
        Value::Object(self.meta.iter().map(|(g, m)| (g.to_string(), Value::Object(m.clone()))).collect())
    }

    pub fn fac_meta_json(&self) -> Value {
        Value::Object(self.fac_meta.iter().map(|(g, m)| (g.to_string(), Value::Object(m.clone()))).collect())
    }

    pub fn snapshot(&self) -> Value {
        let ev = &self.events[self.events.len().saturating_sub(300)..];
        json!({"profile": self.profile.describe(), "ports": self.ports_json(), "facilities": self.facilities_json(),
            "links": [], "routes": self.routes_json(), "relays": self.relay_json(), "active": self.active_json(),
            "xt": self.xt_json(), "events": ev.iter().map(LogEntry::json).collect::<Vec<_>>(),
            "extKeys": self.ext_keys_json(), "panelModels": self.panel_models_json(), "talent": self.talent_json(),
            "meta": self.meta_json(), "facMeta": self.fac_meta_json()})
    }
}

/// (route count, live-key count) for the status route.
pub fn counts(e: &Engine) -> (usize, usize) {
    (e.routes.len(), e.active.len())
}
