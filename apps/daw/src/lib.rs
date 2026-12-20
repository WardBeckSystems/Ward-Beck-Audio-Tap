// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! DAW (Digital Audio Workstation) check-ins: the Ward-Beck VST3 (Virtual Studio Technology 3), CLAP (CLever Audio
//! Plug-in) and AAX (Avid Audio eXtension) plug-ins that run in a DAW on this computer.
//!
//! Why: user, 2026-12-19: Ward-Beck plug-ins running in a DAW on this computer "check in" with the local Audio Tap, so
//! the XTM (Ward-Beck XTM console)'s M5212 DOWNLOADS module can list them in place of the plug-in installers.
//!
//! ```text
//! POST /api/daw {"id", "model", "name", "host", "format", "version"}   one plug-in instance checks in (every 30 seconds)
//! GET  /api/daw                                                        {"plugins": [...]}: the instances seen in the
//!                                                                      last 90 seconds, newest first, one for each id
//! ```
//!
//! The list lives in memory only: a check-in is a heartbeat, and a restart of the Tap loses nothing that the next
//! check-in (30 seconds at most) does not bring back.
//!
//! Files:
//! - lib.rs: the list of instances (this file).
//! - plugin.rs: the host plugin and /api/daw.

pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long an instance stays listed after its last check-in. Why: the plug-ins check in every 30 seconds, so three
/// missed check-ins (a DAW closed, a plug-in removed) take it off the list.
pub const KEEP_FOR: Duration = Duration::from_secs(90);
/// The most instances kept at once. Why: a check-in comes from any program on this machine; the list must have a limit.
pub const MOST_INSTANCES: usize = 512;
/// The longest text kept in one field. Why: the same limit, for each field of a check-in.
pub const LONGEST_FIELD: usize = 128;

/// One plug-in instance as it last checked in.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    /// One for each plug-in instance (the plug-in makes it when it starts).
    pub id: String,
    /// The module's model number (M466 …).
    pub model: String,
    /// The module's name (COMPRESSOR …), may be empty.
    pub name: String,
    /// The DAW that runs it (REAPER …), may be empty.
    pub host: String,
    /// VST3, CLAP or AAX, may be empty.
    pub format: String,
    /// The plug-in's version, may be empty.
    pub version: String,
}

impl Instance {
    /// Reads a check-in body. Gives an error when `id` or `model` is missing. Why: the route answers 400 with it.
    pub fn from_body(body: &Map<String, Value>) -> Result<Instance, String> {
        let field = |key: &str| -> String {
            let text = body.get(key).and_then(Value::as_str).unwrap_or("").trim();
            text.chars().take(LONGEST_FIELD).collect()
        };
        let instance = Instance {
            id: field("id"),
            model: field("model"),
            name: field("name"),
            host: field("host"),
            format: field("format"),
            version: field("version"),
        };
        if instance.id.is_empty() || instance.model.is_empty() {
            return Err("send {\"id\": one for each instance, \"model\": \"M466\", …}".into());
        }
        Ok(instance)
    }

    /// Gives the instance as JSON (JavaScript Object Notation) (the empty optional fields left out). Why: the XTM reads `model` and, when there,
    /// `name`, `host`, `format` and `version` (XTM.WBSps.ca/src/app/settings-modules.ts, `installed`). No age: the XTM
    /// redraws when the answer changes, and an age would change it at every poll.
    pub fn json(&self) -> Value {
        let mut object = Map::new();
        object.insert("id".into(), json!(self.id));
        object.insert("model".into(), json!(self.model));
        for (key, text) in [("name", &self.name), ("host", &self.host), ("format", &self.format), ("version", &self.version)] {
            if !text.is_empty() {
                object.insert(key.into(), json!(text));
            }
        }
        Value::Object(object)
    }
}

/// The instances by id, each with the time of its last check-in.
/// Why: one entry for each id (a check-in replaces the one before), and the time decides the order and the expiry.
#[derive(Default)]
pub struct Register {
    instances: HashMap<String, (Instance, Instant)>,
}

impl Register {
    /// Records a check-in at `now`: a new instance, or the same id again with its time refreshed. The expired ones go
    /// first; a full list drops its oldest. Why: the list stays small without a timer thread.
    pub fn check_in(&mut self, instance: Instance, now: Instant) {
        self.forget_expired(now);
        if !self.instances.contains_key(&instance.id) && self.instances.len() >= MOST_INSTANCES {
            let oldest = self.instances.iter().min_by_key(|(_, (_, seen))| *seen).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.instances.remove(&oldest);
            }
        }
        self.instances.insert(instance.id.clone(), (instance, now));
    }

    /// Gives the instances seen in the last KEEP_FOR at `now`, newest first, each with its age.
    /// Why: GET /api/daw; an instance that stopped checking in is not running any more.
    pub fn live(&self, now: Instant) -> Vec<(Instance, Duration)> {
        let mut live: Vec<(Instance, Duration)> = self
            .instances
            .values()
            .map(|(instance, seen)| (instance.clone(), now.saturating_duration_since(*seen)))
            .filter(|(_, age)| *age <= KEEP_FOR)
            .collect();
        live.sort_by(|first, second| first.1.cmp(&second.1).then_with(|| first.0.id.cmp(&second.0.id)));
        live
    }

    /// Drops the instances not seen for longer than KEEP_FOR. Why: check_in calls it so the map does not grow.
    fn forget_expired(&mut self, now: Instant) {
        self.instances.retain(|_, (_, seen)| now.saturating_duration_since(*seen) <= KEEP_FOR);
    }
}

/// Gives the register of the Tap. Why: one list for the whole Tap; the routes write and read it.
fn register() -> std::sync::MutexGuard<'static, Register> {
    static REGISTER: OnceLock<Mutex<Register>> = OnceLock::new();
    REGISTER.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records one check-in now. Why: POST /api/daw.
pub fn check_in(instance: Instance) {
    register().check_in(instance, Instant::now());
}

/// Gives GET /api/daw: `{"plugins": [...]}`, newest first. Why: the XTM's M5212 DOWNLOADS module polls it.
pub fn snapshot() -> Value {
    let plugins: Vec<Value> = register().live(Instant::now()).iter().map(|(instance, _)| instance.json()).collect();
    json!({"plugins": plugins, "keep_seconds": KEEP_FOR.as_secs()})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes an instance of `model` with this id. Why: each test needs a few.
    fn instance(id: &str, model: &str) -> Instance {
        Instance {
            id: id.into(),
            model: model.into(),
            name: String::new(),
            host: "REAPER".into(),
            format: "VST3".into(),
            version: "26.12.21".into(),
        }
    }

    #[test]
    fn an_instance_expires_after_ninety_seconds() {
        let start = Instant::now();
        let mut register = Register::default();
        register.check_in(instance("first", "M466"), start);
        assert_eq!(register.live(start + Duration::from_secs(90)).len(), 1);
        assert!(register.live(start + Duration::from_secs(91)).is_empty());
    }

    #[test]
    fn check_in_refreshes_the_time() {
        let start = Instant::now();
        let mut register = Register::default();
        register.check_in(instance("first", "M466"), start);
        register.check_in(instance("first", "M466"), start + Duration::from_secs(60));
        let live = register.live(start + Duration::from_secs(120));
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].1, Duration::from_secs(60));
    }

    #[test]
    fn one_entry_for_each_id_newest_first() {
        let start = Instant::now();
        let mut register = Register::default();
        register.check_in(instance("first", "M466"), start);
        register.check_in(instance("second", "M464"), start + Duration::from_secs(5));
        // the same id again (now as CLAP): it replaces its entry and becomes the newest
        let mut again = instance("first", "M466");
        again.format = "CLAP".into();
        register.check_in(again, start + Duration::from_secs(10));
        let live = register.live(start + Duration::from_secs(10));
        let ids: Vec<&str> = live.iter().map(|(entry, _)| entry.id.as_str()).collect();
        assert_eq!(ids, ["first", "second"]);
        assert_eq!(live[0].0.format, "CLAP");
    }

    #[test]
    fn expired_instances_are_forgotten_on_the_next_check_in() {
        let start = Instant::now();
        let mut register = Register::default();
        register.check_in(instance("first", "M466"), start);
        register.check_in(instance("second", "M464"), start + Duration::from_secs(100));
        assert_eq!(register.instances.len(), 1);
    }

    #[test]
    fn full_register_drops_its_oldest() {
        let start = Instant::now();
        let mut register = Register::default();
        for number in 0..MOST_INSTANCES {
            register.check_in(instance(&format!("instance-{number}"), "M466"), start + Duration::from_millis(number as u64));
        }
        register.check_in(instance("newest", "M466"), start + Duration::from_secs(1));
        assert_eq!(register.instances.len(), MOST_INSTANCES);
        assert!(!register.instances.contains_key("instance-0"));
        assert!(register.instances.contains_key("newest"));
    }

    #[test]
    fn body_needs_id_and_model() {
        let body = |text: &str| serde_json::from_str::<Map<String, Value>>(text).unwrap();
        assert!(Instance::from_body(&body(r#"{"model":"M466"}"#)).is_err());
        assert!(Instance::from_body(&body(r#"{"id":"a1"}"#)).is_err());
        let read = Instance::from_body(&body(r#"{"id":"a1","model":"M466","host":"REAPER","format":"VST3"}"#)).unwrap();
        assert_eq!(read.host, "REAPER");
        // the empty optional fields are left out of the list (the XTM treats them as optional)
        let listed = read.json();
        assert_eq!(listed["model"], "M466");
        assert!(listed.get("name").is_none());
    }
}
