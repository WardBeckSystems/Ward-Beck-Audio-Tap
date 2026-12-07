// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The front door of the engine: hello, snapshot, request handling (`handle`), the per-panel view
//! (`station_view`), persistence, and the operator connections the HTTP routes carry (open / send /
//! poll / close), each with its own queue of broadcasts.

use crate::demo;
use crate::engine::{counts, Engine};
use crate::js::{host_num, truthy};
use crate::profile::Profile;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Version of the message set, sent in 'hello' (the simulator's src/matrix/types.ts PROTOCOL).
pub const PROTOCOL: i64 = 1;
/// A connection neither polled nor sent to for this long is dropped.
pub const IDLE: Duration = Duration::from_secs(150);
/// The most a connection's queue holds; past it the queue is replaced by one fresh snapshot.
pub const QUEUE_CAP: usize = 500;

/// Requests of the browser engine this engine does not carry (audio, proximity, history, the serial
/// FacilityLink, MCOM file import, panel links).
pub const NOT_PORTED: [&str; 7] = ["audio", "history", "heard", "near", "panellink", "fault", "import"];
const STATION_OPS: [&str; 8] = ["key", "station", "panellink", "talent", "meta", "history", "heard", "near"];
const PRODUCER_MODELS: [&str; 1] = ["M2026P"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Role {
    pub admin: bool,
    pub gid: Option<i64>,
}

pub const ADMIN: Role = Role { admin: true, gid: None };

/// Ports a panel may observe: its own, or its whole production for a producer panel.
pub fn view_scope(engine: &Engine, gid: i64) -> HashSet<i64> {
    if engine.panel_models.get(&gid).map(|m| PRODUCER_MODELS.contains(&m.as_str())).unwrap_or(false) {
        if let Ok(p) = engine.profile.port(gid) {
            let n = engine.profile.slice;
            let f = p.facility as i64;
            return (0..n).map(|i| f * n + 1 + i).collect();
        }
    }
    HashSet::from([gid])
}

/// What a panel-link client may see of a message (None: nothing).
pub fn station_view(msg: &Value, gid: i64, scope: &HashSet<i64>) -> Option<Value> {
    let t = msg.get("t").and_then(|t| t.as_str()).unwrap_or("");
    let route_ok = |r: &&Value| {
        [0, 1].iter().any(|&i| r.get(i).and_then(|v| v.as_i64()).map(|g| scope.contains(&g)).unwrap_or(false))
    };
    let mine = |a: &&Value| a.get(0).and_then(|v| v.as_i64()) == Some(gid);
    let list = |v: Option<&Value>, keep: &dyn Fn(&&Value) -> bool| -> Value {
        Value::Array(v.and_then(|v| v.as_array()).map(|a| a.iter().filter(keep).cloned().collect()).unwrap_or_default())
    };
    let in_scope = |d: Option<&Value>| -> Value {
        Value::Object(
            d.and_then(|d| d.as_object())
                .map(|o| {
                    o.iter()
                        .filter(|(k, _)| k.parse::<i64>().map(|g| scope.contains(&g)).unwrap_or(false))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default(),
        )
    };
    match t {
        "snapshot" => {
            let st = msg.get("state")?;
            Some(json!({"t": "snapshot", "state": {
                "profile": st.get("profile"), "ports": st.get("ports"), "facilities": [], "links": [],
                "routes": list(st.get("routes"), &route_ok), "relays": [],
                "active": list(st.get("active"), &mine), "xt": [], "events": [],
                "extKeys": {}, "panelModels": {}, "meta": st.get("meta").cloned().unwrap_or(json!({})),
                "facMeta": st.get("facMeta").cloned().unwrap_or(json!({})), "talent": in_scope(st.get("talent"))}}))
        }
        "routes" => Some(json!({"t": "routes", "routes": list(msg.get("routes"), &route_ok), "relays": [],
            "active": list(msg.get("active"), &mine), "xt": [], "talent": in_scope(msg.get("talent"))})),
        "meta" | "facmeta" => Some(msg.clone()),
        _ => None, // events, links: operator only
    }
}

struct Conn {
    queue: VecDeque<Value>,
    seen: Instant,
}

pub struct Host {
    pub engine: Engine,
    store: Option<PathBuf>,
    conns: BTreeMap<u64, Conn>,
    next_id: u64,
}

fn err(message: impl Into<String>) -> Value {
    json!({"t": "error", "message": message.into()})
}

impl Host {
    /// The engine from `store` (saved state), or the demo programming on a first start (saved at once).
    pub fn new(store: Option<PathBuf>) -> Host {
        let state: Option<Value> = store
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|v: &Value| v.is_object());
        let mut engine = Engine::new(Profile::new(), state.as_ref());
        if state.is_none() {
            let (facs, ext, models) = demo::build(&engine.profile);
            engine.facilities = facs;
            engine.ext_keys = ext;
            engine.panel_models = models;
            let (meta, fac_meta) = demo::build_meta(&engine.profile, &engine.facilities);
            engine.meta = meta;
            engine.fac_meta = fac_meta;
            engine.log("config", "demo programming loaded for all facilities", None);
            engine.recompute(false);
        }
        let mut host = Host { engine, store, conns: BTreeMap::new(), next_id: 1 };
        if state.is_none() {
            host.save();
        }
        let p = &host.engine.profile;
        let text = format!(
            "matrix up: {} ports, {} facilities x {}; running in the Ward-Beck Audio Tap",
            p.ports, p.facilities, p.slice
        );
        host.engine.log("system", &text, None);
        host.engine.outbox.clear();
        host
    }

    /// Save the engine state (microcom.json), written whole then renamed into place.
    pub fn save(&self) {
        let Some(path) = &self.store else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string(&self.engine.state()).unwrap_or_default();
        if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
            wbs_log::warn("microcom", &format!("could not save {}: {e}", path.display()));
        }
    }

    /// One request (server.py handle()): the direct reply, if any. Errors come back as {t:'error'}.
    pub fn handle(&mut self, role: Role, msg: &Value) -> Result<Option<Value>, String> {
        let t = msg.get("t").and_then(|t| t.as_str()).unwrap_or("undefined").to_string();
        let empty = Map::new();
        let o = msg.as_object().unwrap_or(&empty);
        if !role.admin {
            let gid = host_num(o.get("gid").unwrap_or(&json!(0)))?;
            if !STATION_OPS.contains(&t.as_str()) || Some(gid) != role.gid {
                return Err("this link only operates its own panel".into());
            }
            if t == "meta"
                && o.get("meta")
                    .and_then(|m| m.as_object())
                    .map(|m| m.keys().any(|k| k != "name" && k != "emoji"))
                    .unwrap_or(false)
            {
                return Err("a panel may only set its own name and emoji".into());
            }
        }
        if NOT_PORTED.contains(&t.as_str()) {
            return Ok(Some(err("not in the Tap engine")));
        }
        let need = |k: &str| o.get(k).ok_or_else(|| format!("'{k}'"));
        let num = |k: &str| need(k).and_then(host_num);
        let e = &mut self.engine;
        match t.as_str() {
            "key" => {
                let action = match o.get("action") {
                    None | Some(Value::Null) => "toggle".to_string(),
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => String::new(),
                };
                e.key(num("gid")?, num("slot")?, &action)?;
            }
            "station" => return Ok(Some(json!({"t": "station", "station": e.station(num("gid")?)?}))),
            "meta" => e.set_meta(num("gid")?, need("meta")?)?,
            "facmeta" => e.set_fac_meta(num("facility")?, need("meta")?)?,
            "getcfg" => {
                let f = num("facility")?;
                return Ok(Some(json!({"t": "cfg", "facility": f, "cfg": e.get_config(f)?})));
            }
            "setcfg" => e.set_config(num("facility")?, need("changes")?)?,
            "talent" => {
                let flag = |k: &str| o.get(k).filter(|v| !v.is_null()).map(truthy);
                e.set_talent(num("gid")?, flag("mic"), flag("cough"))?;
            }
            "xt" => {
                let (f, n) = (num("facility")?, num("n")?);
                e.set_xt(f, n, truthy(need("on")?));
            }
            "clear" => e.clear(),
            "extkeys" => {
                let gid = num("gid")?;
                let keys = crate::engine::ext_keys_of(need("keys")?, e.profile.ports)?;
                e.set_ext_keys(gid, keys)?;
            }
            "panelmodel" => {
                let gid = num("gid")?;
                let model = o.get("model").filter(|m| truthy(m)).map(crate::js::js_string);
                e.set_panel_model(gid, model)?;
            }
            _ => return Ok(Some(err(format!("unknown request '{t}'")))),
        }
        Ok(None)
    }

    /// handle() with errors as the {t:'error', message} reply the client sees.
    pub fn request(&mut self, msg: &Value) -> Option<Value> {
        if !msg.is_object() {
            return Some(err("a message is a JSON object with a 't'"));
        }
        match self.handle(ADMIN, msg) {
            Ok(r) => r,
            Err(e) => Some(err(e)),
        }
    }

    /// Hand what the engine published to every connection's queue.
    pub fn distribute(&mut self) {
        let out = std::mem::take(&mut self.engine.outbox);
        if out.is_empty() {
            return;
        }
        let mut fresh: Option<Value> = None;
        for c in self.conns.values_mut() {
            c.queue.extend(out.iter().cloned());
            if c.queue.len() > QUEUE_CAP {
                // a forgotten client: everything it missed is in one fresh snapshot
                let s = fresh.get_or_insert_with(|| json!({"t": "snapshot", "state": self.engine.snapshot()}));
                c.queue.clear();
                c.queue.push_back(s.clone());
            }
        }
    }

    /// The 150 ms ticker: configuration broadcasts, the delayed save, idle connections dropped.
    pub fn tick(&mut self) {
        if self.engine.tick() {
            self.save();
        }
        self.distribute();
        self.conns.retain(|_, c| c.seen.elapsed() < IDLE);
    }

    // ---- operator connections over HTTP -------------------------------------------------------
    /// A new operator connection: its id, and hello + snapshot.
    pub fn open(&mut self) -> (u64, Vec<Value>) {
        self.distribute();
        let id = self.next_id;
        self.next_id += 1;
        self.conns.insert(id, Conn { queue: VecDeque::new(), seen: Instant::now() });
        let msgs = vec![
            json!({"t": "hello", "admin": true, "gid": null, "proto": PROTOCOL}),
            json!({"t": "snapshot", "state": self.engine.snapshot()}),
        ];
        (id, msgs)
    }

    fn drain(&mut self, id: u64, first: Option<Value>) -> Option<Vec<Value>> {
        let c = self.conns.get_mut(&id)?;
        c.seen = Instant::now();
        let mut msgs: Vec<Value> = first.into_iter().collect();
        msgs.extend(c.queue.drain(..));
        Some(msgs)
    }

    /// A client message on connection `id`: the direct reply first, then its queue (None: no such id).
    pub fn send(&mut self, id: u64, data: &Value) -> Option<Vec<Value>> {
        if !self.conns.contains_key(&id) {
            return None;
        }
        let parsed;
        let data = match data {
            Value::String(s) => {
                parsed = serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
                &parsed
            }
            d => d,
        };
        let reply = self.request(data);
        self.distribute();
        self.drain(id, reply)
    }

    /// What is queued for connection `id` (None: no such id).
    pub fn poll(&mut self, id: u64) -> Option<Vec<Value>> {
        self.distribute();
        self.drain(id, None)
    }

    pub fn close(&mut self, id: u64) -> bool {
        self.conns.remove(&id).is_some()
    }

    pub fn status(&self) -> Value {
        let (routes, active) = counts(&self.engine);
        json!({"ok": true, "ports": self.engine.profile.ports, "productions": self.engine.profile.facilities,
            "slice": self.engine.profile.slice, "clients": self.conns.len(), "routes": routes, "active": active,
            "proto": PROTOCOL})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Host {
        Host::new(None)
    }

    #[test]
    fn opens_with_hello_and_snapshot() {
        let mut h = host();
        let (id, msgs) = h.open();
        assert_eq!(msgs[0], json!({"t": "hello", "admin": true, "gid": null, "proto": 1}));
        assert_eq!(msgs[1]["t"], "snapshot");
        assert_eq!(msgs[1]["state"]["ports"].as_array().unwrap().len(), 2048);
        assert_eq!(msgs[1]["state"]["facilities"].as_array().unwrap().len(), 32);
        assert_eq!(h.poll(id).unwrap(), Vec::<Value>::new());
        assert_eq!(h.status()["clients"], 1);
    }

    #[test]
    fn reply_first_then_broadcasts() {
        let mut h = host();
        let (a, _) = h.open();
        let (b, _) = h.open();
        let msgs = h.send(a, &json!({"t": "station", "gid": 1})).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["t"], "station");
        let msgs = h.send(a, &json!({"t": "key", "gid": 1, "slot": 0, "action": "toggle"})).unwrap();
        let ts: Vec<&str> = msgs.iter().map(|m| m["t"].as_str().unwrap()).collect();
        assert_eq!(ts, ["event", "routes"]);
        let other = h.poll(b).unwrap();
        assert_eq!(other.len(), 2);
        // a direct reply goes first, before the queue
        let msgs = h.send(a, &json!({"t": "setcfg", "facility": 0, "changes": {"bogus": 1}})).unwrap();
        assert_eq!(msgs[0], json!({"t": "error", "message": "unknown configuration field 'bogus'"}));
        let msgs = h.send(a, &json!({"t": "history", "gid": 2})).unwrap();
        assert_eq!(msgs[0], json!({"t": "error", "message": "not in the Tap engine"}));
        let msgs = h.send(a, &json!({"t": "station"})).unwrap();
        assert_eq!(msgs[0], json!({"t": "error", "message": "'gid'"}));
        assert!(h.send(99, &json!({"t": "clear"})).is_none());
        assert!(h.poll(99).is_none());
        assert!(h.close(a));
        assert!(!h.close(a));
    }

    #[test]
    fn config_changes_broadcast_on_the_tick() {
        let mut h = host();
        let (id, _) = h.open();
        h.send(id, &json!({"t": "setcfg", "facility": 0, "changes": {"mnemonic": {"13": "NEW1"}}})).unwrap();
        h.tick();
        let msgs = h.poll(id).unwrap();
        let ts: Vec<&str> = msgs.iter().map(|m| m["t"].as_str().unwrap()).collect();
        assert_eq!(ts, ["routes", "snapshot"]);
        assert_eq!(msgs[1]["state"]["ports"][12][3], "NEW1");
    }

    #[test]
    fn a_full_queue_becomes_one_snapshot() {
        let mut h = host();
        let (id, _) = h.open();
        let (me, _) = h.open();
        for i in 0..(QUEUE_CAP / 2 + 10) {
            h.send(me, &json!({"t": "key", "gid": 1, "slot": i % 2, "action": "toggle"})).unwrap();
        }
        let msgs = h.poll(id).unwrap();
        assert!(msgs.len() <= QUEUE_CAP);
        assert_eq!(msgs.iter().filter(|m| m["t"] == "snapshot").count(), 1);
        assert_eq!(msgs[0]["t"], "snapshot");
    }

    #[test]
    fn idle_connections_are_dropped() {
        let mut h = host();
        let (old, _) = h.open();
        let (live, _) = h.open();
        let back = Instant::now().checked_sub(IDLE + Duration::from_secs(1)).expect("a monotonic clock past 151 s");
        h.conns.get_mut(&old).unwrap().seen = back;
        h.tick();
        assert!(h.poll(old).is_none());
        assert!(h.poll(live).is_some());
        assert_eq!(h.status()["clients"], 1);
    }

    #[test]
    fn saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("wbs-microcom-test-{}", std::process::id()));
        let path = dir.join("microcom.json");
        let _ = std::fs::remove_file(&path);
        let mut h = Host::new(Some(path.clone()));
        assert!(path.exists(), "the demo programming is saved at once");
        h.request(&json!({"t": "panelmodel", "gid": 3, "model": "M7864"}));
        h.request(&json!({"t": "meta", "gid": 7, "meta": {"name": "Pat Q"}}));
        h.save();
        let again = Host::new(Some(path.clone()));
        assert_eq!(again.engine.panel_models.get(&3).map(String::as_str), Some("M7864"));
        assert_eq!(again.engine.meta[&7]["name"], "Pat Q");
        for k in ["facilities", "extKeys", "panelModels", "talent", "meta", "facMeta"] {
            if let (Some(a), Some(b)) =
                (again.engine.state()[k].as_object().cloned(), h.engine.state()[k].as_object().cloned())
            {
                for (g, v) in &a {
                    assert_eq!(Some(v), b.get(g), "{k} {g} differs after a reload");
                }
            }
            assert!(again.engine.state()[k] == h.engine.state()[k], "{k} differs after a reload");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
