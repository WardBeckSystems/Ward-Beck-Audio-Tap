// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MS-05-02 device model of one Tap module, and the generic methods that each object answers.
//!
//! A module's device: root block (oid 1, role "root"), NcDeviceManager (2), NcClassManager (3), then one
//! WbsApiEndpoint worker per /api path the module answers (4…). A WbsApiEndpoint (class [1, 2, 0, 1]: NcWorker, no
//! IEEE OUI so authority key 0) holds the path (3p1), its methods (3p2), what GET answers (3p3) and what the last Post
//! answered (3p4), both as JSON text (NcString: every property typed); Post (3m1) sends a body (JSON text, or a JSON
//! object) to the path, when the Tap allows control from the network.
//!
//! Then one object per parameter of the module (the Tap's parameter registry, wbs_plugin::params; XTM docs/LOGIC.md
//! §5): WbsBoolParameter [1, 2, 0, 2] (value NcBoolean), WbsNumberParameter [1, 2, 0, 3] (value NcFloat64, its
//! minimum, maximum, step and unit), WbsStringParameter [1, 2, 0, 4] (value NcString; an enum's options),
//! WbsActionParameter [1, 2, 0, 5] (method Fire). Each holds its path (3p1), label (3p2), value (3p3) and onAir (3p4);
//! the value is read from the registry and Set (1m2) on it, or Fire (3m1), writes through the module's own POST, only
//! while the Tap allows control from the network.
//!
//! Then, in the bcp008 module's device only, AMWA BCP-008 status monitors (NMOS-BCP-008.WBSps.ca, the GENERATOR): one
//! block per group (receivers, senders, modules, racks), in each one NcReceiverMonitor [1, 2, 2, 1], NcSenderMonitor
//! [1, 2, 2, 2] or NcStatusMonitor [1, 2, 2] per thing the Tap watches. Their values are the bcp008 module's (Host::monitor),
//! the objects follow its list as it changes (Device::sync_monitors), each key keeping its oid for the run.
//!
//! The class and datatype descriptors are in classes.rs (re-exported here).
//!
//! Why it is a separate file: the model is the IS-12 device without a transport. IS-12 (its server.rs and session.rs) serves it;
//! SNMP and Ember+ read the same objects (wbs_nmos_model::model).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use wbs_plugin::params::{Kind as PKind, Param};

use crate::classes::{ids, property, registry};
pub use crate::classes::{class_descriptor, class_name, datatype_descriptor, level, param_class, parent};

/// The MS-05-02 version that the device model gives. Why: the device manager's ncVersion.
pub const NC_VERSION: &str = "v1.0.0";
/// The class id of WbsApiEndpoint (NcWorker, no IEEE OUI, so the authority key is 0). Why: each /api path object.
pub const ENDPOINT_CLASS: [i64; 4] = [1, 2, 0, 1];
/// The class id of WbsBoolParameter. Why: a boolean parameter's object.
pub const BOOL_CLASS: [i64; 4] = [1, 2, 0, 2];
/// The class id of WbsNumberParameter. Why: a number parameter's object.
pub const NUMBER_CLASS: [i64; 4] = [1, 2, 0, 3];
/// The class id of WbsStringParameter. Why: an enum or text parameter's object.
pub const STRING_CLASS: [i64; 4] = [1, 2, 0, 4];
/// The class id of WbsActionParameter. Why: an action key's object.
pub const ACTION_CLASS: [i64; 4] = [1, 2, 0, 5];
/// The event id of PropertyChanged. Why: each notification has it.
pub const PROPERTY_CHANGED: (u32, u32) = (1, 1);
/// The class id of NcStatusMonitor (BCP-008). Why: a module or rack monitor object.
pub const STATUS_MONITOR: [i64; 3] = [1, 2, 2];
/// The class id of NcReceiverMonitor (BCP-008). Why: a receiver monitor object.
pub const RECEIVER_MONITOR: [i64; 4] = [1, 2, 2, 1];
/// The class id of NcSenderMonitor (BCP-008). Why: a sender monitor object.
pub const SENDER_MONITOR: [i64; 4] = [1, 2, 2, 2];
/// The module whose device holds the status monitors. Why: only that device has the BCP-008 blocks.
pub const MONITORS_MODULE: &str = "bcp008";

/// The NcMethodStatus values. Why: each command result has one.
pub mod st {
    // Each name is the NcMethodStatus name of the standard (MS-05-02).
    pub const OK: u16 = 200;
    pub const BAD_COMMAND: u16 = 400;
    pub const UNAUTHORIZED: u16 = 401;
    pub const BAD_OID: u16 = 404;
    pub const READONLY: u16 = 405;
    pub const INVALID: u16 = 406;
    pub const INDEX: u16 = 414;
    pub const PARAMETER: u16 = 417;
    pub const DEVICE_ERROR: u16 = 500;
    pub const METHOD_NI: u16 = 501;
    pub const PROPERTY_NI: u16 = 502;
}

// ---- the objects ----

/// The kind of an object, and what it holds. Why: Get, Set and invoke act by kind.
#[derive(Clone, Debug)]
pub enum Kind {
    Block(Vec<u32>),
    DeviceManager,
    ClassManager,
    Endpoint { path: String, get: bool, post: bool },
    /// One parameter of the Tap's registry.
    Param(Box<Param>),
    /// A BCP-008 status monitor of the bcp008 module (its key there).
    Monitor(String),
}

/// One object of a device: its oid, class, role, owner, kind and the values that controllers set.
///
/// Why: the device keeps its objects by oid. SNMP and Ember+ read the same objects.
#[derive(Clone, Debug)]
pub struct Obj {
    pub oid: u32,
    pub class_id: Vec<i64>,
    pub role: String,
    pub owner: Option<u32>,
    pub description: String,
    pub kind: Kind,
    pub user_label: Option<String>,
    pub enabled: bool,
    /// The writable values that controllers set ("3p5" …).
    pub extra: BTreeMap<String, Value>,
    pub last_result: Value,
}

/// What the device model asks of the Tap.
///
/// Why: the model does not know the Tap. IS-12's TapHost (its host.rs) gives the real Tap; the tests give small hosts.
pub trait Host {
    /// GETs `path`: Some(answer) when a plugin owns it.
    fn get(&self, path: &str) -> Option<Result<Value, String>>;
    /// POSTs `body` to `path`.
    fn post(&self, path: &str, body: &Value) -> Option<Result<Value, String>>;
    /// Tells if control from the network is allowed (Post on an endpoint).
    fn control(&self) -> bool;
    /// Gives a parameter's value now (the registry's).
    fn param_value(&self, _path: &str) -> Value {
        Value::Null
    }
    /// Sets a parameter (through its module's POST), and gives the module's answer.
    fn param_set(&self, path: &str, _value: &Value) -> Result<Value, String> {
        Err(format!("no parameter {path}"))
    }
    /// Gives a BCP-008 monitor now: {"props": {"3p1": …}, "touchpoints": […]} (Null: gone).
    fn monitor(&self, _key: &str) -> Value {
        Value::Null
    }
    /// Sets a monitor's writable property ("3p3" statusReportingDelay, "4p14" autoResetCountersAndMessages).
    fn monitor_set(&self, key: &str, _prop: &str, _value: &Value) -> Result<Value, String> {
        Err(format!("no monitor {key}"))
    }
    /// Calls a monitor's method by name (GetLostPacketCounters, ResetCountersAndMessages …), and gives its value.
    fn monitor_call(&self, key: &str, _method: &str) -> Result<Value, String> {
        Err(format!("no monitor {key}"))
    }
}

/// One module's device: its objects by oid.
///
/// Why: each Tap module is one IS-12 device. IS-12 (its server.rs) keeps one for each module.
#[derive(Clone, Debug)]
pub struct Device {
    pub module: String,
    pub uuid: String,
    pub serial: String,
    pub version: String,
    pub objs: BTreeMap<u32, Obj>,
    /// BCP-008 monitors: key → oid, kept while the Tap runs (a monitor that goes and comes back has its oid again).
    pub monitor_oids: BTreeMap<String, u32>,
}

/// Gives a path's role: "/api/patchbay/route" → "patchbay-route" (no "." in a role: it splits role paths).
///
/// Why: each endpoint object has a unique role.
pub fn role_of(path: &str) -> String {
    let r = path.trim_start_matches("/api/").trim_matches('/').replace(['/', '.'], "-");
    if r.is_empty() { "api".into() } else { r }
}

impl Device {
    /// Makes a module's device: root block, device manager, class manager, and one endpoint object for each path.
    ///
    /// Why: IS-12 (its server.rs) builds one device for each plugin; SNMP and Ember+ build the same.
    pub fn new(module: &str, uuid: &str, serial: &str, version: &str, paths: &[(&str, bool, bool)]) -> Device {
        let obj = |oid: u32, class: &[i64], role: &str, owner: Option<u32>, description: String, kind: Kind| Obj {
            oid, class_id: class.to_vec(), role: role.into(), owner, description, kind, user_label: None, enabled: true,
            extra: BTreeMap::new(), last_result: Value::Null,
        };
        let mut objs = BTreeMap::new();
        let mut members = vec![2, 3];
        let mut roles: Vec<String> = vec!["DeviceManager".into(), "ClassManager".into()];
        let mut oid = 4;
        for (p, g, po) in paths {
            let mut role = role_of(p);
            let mut n = 2;
            while roles.contains(&role) {
                role = format!("{}-{n}", role_of(p));
                n += 1;
            }
            roles.push(role.clone());
            objs.insert(oid, obj(oid, &ENDPOINT_CLASS, &role, Some(1), format!("{module} {p}"), Kind::Endpoint { path: p.to_string(), get: *g, post: *po }));
            members.push(oid);
            oid += 1;
        }
        objs.insert(1, obj(1, &[1, 1], "root", None, format!("{module}: a Ward-Beck Audio Tap module"), Kind::Block(members)));
        objs.insert(2, obj(2, &[1, 3, 1], "DeviceManager", Some(1), "Device manager".into(), Kind::DeviceManager));
        objs.insert(3, obj(3, &[1, 3, 2], "ClassManager", Some(1), "Class manager".into(), Kind::ClassManager));
        Device { module: module.into(), uuid: uuid.into(), serial: serial.into(), version: version.into(), objs, monitor_oids: BTreeMap::new() }
    }

    /// Adds one object for each parameter, after the API blocks (each with its own role: the path, "/" as "-").
    ///
    /// Why: each parameter of the module is an IS-12 object.
    pub fn add_params(&mut self, params: &[Param]) {
        // The oid of a monitor that went stays its own.
        let mut oid = self.objs.keys().chain(self.monitor_oids.values()).max().copied().unwrap_or(3) + 1;
        let mut roles: Vec<String> = self.objs.values().map(|o| o.role.clone()).collect();
        let mut added = Vec::new();
        for p in params {
            let base = p.path.replace(['/', '.'], "-");
            let mut role = base.clone();
            let mut n = 2;
            while roles.contains(&role) {
                role = format!("{base}-{n}");
                n += 1;
            }
            roles.push(role.clone());
            self.objs.insert(oid, Obj {
                oid, class_id: param_class(p).to_vec(), role, owner: Some(1), description: p.label.clone(), kind: Kind::Param(Box::new(p.clone())),
                user_label: None, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
            });
            added.push(oid);
            oid += 1;
        }
        if let Some(Obj { kind: Kind::Block(m), .. }) = self.objs.get_mut(&1) {
            m.extend(added);
        }
    }

    /// Gives each parameter object (not the actions): (oid, its path). Why: the watcher reads their values.
    pub fn param_oids(&self) -> Vec<(u32, String)> {
        self.objs.values().filter_map(|o| match &o.kind { Kind::Param(p) if p.kind != PKind::Action => Some((o.oid, p.path.clone())), _ => None }).collect()
    }

    /// Gives an object's NcBlockMemberDescriptor. Why: the block methods give it.
    fn member_descriptor(&self, o: &Obj) -> Value {
        json!({"description": o.description, "role": o.role, "oid": o.oid, "constantOid": true, "classId": o.class_id,
               "userLabel": o.user_label, "owner": o.owner.unwrap_or(0)})
    }

    /// Gives the members of block `oid`. Why: the block methods walk them.
    fn members(&self, oid: u32) -> Vec<&Obj> {
        match self.objs.get(&oid).map(|o| &o.kind) {
            Some(Kind::Block(m)) => m.iter().filter_map(|i| self.objs.get(i)).collect(),
            _ => Vec::new(),
        }
    }

    /// Gives the members of block `oid` (and of the blocks inside, when `recurse`) that `keep` accepts.
    ///
    /// Why: GetMemberDescriptors and the Find methods use it.
    fn find(&self, oid: u32, recurse: bool, keep: &dyn Fn(&Obj) -> bool) -> Vec<Value> {
        let mut out = Vec::new();
        for m in self.members(oid) {
            if keep(m) {
                out.push(self.member_descriptor(m));
            }
            if recurse && matches!(m.kind, Kind::Block(_)) {
                out.extend(self.find(m.oid, true, keep));
            }
        }
        out
    }

    /// Gives the value of property `id` of object `oid`: Ok(value) or Err((status, message)).
    ///
    /// Why: Get (1m1), the notifications and the walk read each property through it.
    pub fn get(&self, oid: u32, id: (u32, u32), host: &dyn Host) -> Result<Value, (u16, String)> {
        let o = self.objs.get(&oid).ok_or((st::BAD_OID, "no such oid".to_string()))?;
        let key = format!("{}p{}", id.0, id.1);
        if let Some(v) = o.extra.get(&key) {
            return Ok(v.clone());
        }
        if let Kind::Monitor(k) = &o.kind {
            match id {
                (1, 1) | (1, 2) | (1, 3) | (1, 4) | (1, 5) | (1, 6) | (1, 8) => {}
                (1, 7) => return Ok(host.monitor(k)["touchpoints"].clone()),
                // enabled has no meaning on a status monitor (BCP-008): it is always true.
                (2, 1) => return Ok(json!(true)),
                _ if property(&o.class_id, id).is_none() => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&o.class_id)))),
                _ => {
                    let m = host.monitor(k);
                    if m.is_null() {
                        return Err((st::DEVICE_ERROR, format!("monitor {k} is gone")));
                    }
                    return match m["props"].get(&key) {
                        Some(v) => Ok(v.clone()),
                        None => Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&o.class_id)))),
                    };
                }
            }
        }
        let v = match (id, &o.kind) {
            ((1, 1), _) => json!(o.class_id),
            ((1, 2), _) => json!(o.oid),
            ((1, 3), _) => json!(true),
            ((1, 4), _) => json!(o.owner),
            ((1, 5), _) => json!(o.role),
            ((1, 6), _) => json!(o.user_label),
            ((1, 7), _) | ((1, 8), _) => Value::Null,
            ((2, 1), Kind::Block(_)) | ((2, 1), Kind::Endpoint { .. }) | ((2, 1), Kind::Param(_)) => json!(o.enabled),
            ((3, 1), Kind::Param(p)) => json!(p.path),
            ((3, 2), Kind::Param(p)) => json!(p.label),
            ((3, 3), Kind::Param(p)) if p.kind != PKind::Action => host.param_value(&p.path),
            ((3, 4), Kind::Param(p)) => json!(p.on_air),
            ((3, 5), Kind::Param(p)) => match &p.kind {
                PKind::Number { min, .. } => json!(min),
                PKind::Enum(o) => json!(o),
                PKind::Text => json!([]),
                _ => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&o.class_id)))),
            },
            ((3, 6), Kind::Param(p)) | ((3, 7), Kind::Param(p)) | ((3, 8), Kind::Param(p)) if matches!(p.kind, PKind::Number { .. }) => {
                let PKind::Number { max, step, unit, .. } = &p.kind else { unreachable!() };
                match id.1 {
                    6 => json!(max),
                    7 => json!(step),
                    _ => json!(unit),
                }
            }
            ((2, 2), Kind::Block(_)) => json!(self.members(oid).iter().map(|m| self.member_descriptor(m)).collect::<Vec<_>>()),
            ((3, 1), Kind::DeviceManager) => json!(NC_VERSION),
            ((3, 2), Kind::DeviceManager) => json!({"name": "Ward-Beck Systems", "organizationId": null, "website": "https://ward-beck.com"}),
            ((3, 3), Kind::DeviceManager) => json!({"name": format!("Ward-Beck Audio Tap · {}", self.module), "key": self.module, "revisionLevel": self.version,
                "brandName": "Ward-Beck Systems", "uuid": self.uuid, "description": "A module of the Ward-Beck Audio Tap, its API blocks as IS-12 objects"}),
            ((3, 4), Kind::DeviceManager) => json!(self.serial),
            ((3, 5), Kind::DeviceManager) | ((3, 6), Kind::DeviceManager) | ((3, 7), Kind::DeviceManager) | ((3, 10), Kind::DeviceManager) => Value::Null,
            ((3, 8), Kind::DeviceManager) => json!({"generic": 1, "deviceSpecificDetails": null}),
            ((3, 9), Kind::DeviceManager) => json!(1),
            ((3, 1), Kind::ClassManager) => json!(registry().classes.iter().filter_map(|c| class_descriptor(&ids(&c["classId"]), false)).collect::<Vec<_>>()),
            ((3, 2), Kind::ClassManager) => json!(registry().datatypes),
            ((3, 1), Kind::Endpoint { path, .. }) => json!(path),
            ((3, 2), Kind::Endpoint { get, post, .. }) => {
                json!([get.then_some("GET"), post.then_some("POST")].into_iter().flatten().collect::<Vec<_>>())
            }
            ((3, 3), Kind::Endpoint { path, get, .. }) => {
                if !*get {
                    Value::Null
                } else {
                    match host.get(path) {
                        Some(Ok(v)) => json!(v.to_string()),
                        Some(Err(e)) => return Err((st::DEVICE_ERROR, e)),
                        None => Value::Null,
                    }
                }
            }
            ((3, 4), Kind::Endpoint { .. }) => if o.last_result.is_null() { Value::Null } else { json!(o.last_result.to_string()) },
            _ => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&o.class_id)))),
        };
        Ok(v)
    }

    /// Sets property `id` of `oid`: Ok(changed) or Err((status, message)).
    ///
    /// Why: Set (1m2) on a writable property (userLabel, enabled, a monitor setting).
    pub fn set(&mut self, oid: u32, id: (u32, u32), value: &Value) -> Result<bool, (u16, String)> {
        let o = self.objs.get(&oid).ok_or((st::BAD_OID, "no such oid".to_string()))?;
        let p = property(&o.class_id, id).ok_or((st::PROPERTY_NI, format!("no property {}p{}", id.0, id.1)))?;
        if p["isReadOnly"] == true {
            return Err((st::READONLY, format!("{} is read only", p["name"].as_str().unwrap_or("?"))));
        }
        let nullable = p["isNullable"] == true;
        let ok = match p["typeName"].as_str() {
            Some("NcString") => value.is_string() || (nullable && value.is_null()),
            Some("NcBoolean") => value.is_boolean() || (nullable && value.is_null()),
            _ => true,
        };
        if !ok {
            return Err((st::PARAMETER, format!("{} wants {}", p["name"].as_str().unwrap_or("?"), p["typeName"])));
        }
        let o = self.objs.get_mut(&oid).unwrap();
        let changed = match id {
            (1, 6) => {
                let v = value.as_str().map(String::from);
                let c = o.user_label != v;
                o.user_label = v;
                c
            }
            (2, 1) => {
                let v = value.as_bool().unwrap_or(true);
                let c = o.enabled != v;
                o.enabled = v;
                c
            }
            _ => {
                let key = format!("{}p{}", id.0, id.1);
                o.extra.insert(key, value.clone()) != Some(value.clone())
            }
        };
        Ok(changed)
    }

    /// Runs one command, and gives the result ({"status", "value"?, "errorMessage"?}) and the property changes that it
    /// made ((oid, (level, index), value)) for the notifications.
    ///
    /// Why: session.rs calls it for each command of a frame.
    pub fn invoke(&mut self, oid: u32, method: (u32, u32), args: &Value, host: &dyn Host) -> (Value, Vec<(u32, (u32, u32), Value)>) {
        let err = |s: u16, m: String| (json!({"status": s, "errorMessage": m}), Vec::new());
        let ok = |v: Value| (json!({"status": st::OK, "value": v}), Vec::new());
        let Some(o) = self.objs.get(&oid).cloned() else { return err(st::BAD_OID, format!("oid {oid} not found")) };
        let a = |k: &str| args.get(k);
        let pid = |v: Option<&Value>| -> Option<(u32, u32)> {
            let v = v?;
            Some((v.get("level")?.as_u64()? as u32, v.get("index")?.as_u64()? as u32))
        };
        let need_id = || pid(a("id")).ok_or((st::INVALID, "invalid id argument".to_string()));
        let index = || a("index").and_then(|v| v.as_u64()).map(|v| v as usize).ok_or((st::INVALID, "invalid index argument".to_string()));
        let seq_value = |this: &Self, id: (u32, u32)| -> Result<Value, (u16, String)> {
            let p = property(&o.class_id, id).ok_or((st::PROPERTY_NI, format!("no property {}p{}", id.0, id.1)))?;
            if p["isSequence"] != true {
                return Err((st::INVALID, format!("{} is not a sequence", p["name"].as_str().unwrap_or("?"))));
            }
            this.get(oid, id, host)
        };
        let r: Result<Value, (u16, String)> = match method {
            (1, 1) => need_id().and_then(|id| self.get(oid, id, host)),
            (1, 2) => {
                let id = match need_id() {
                    Ok(id) => id,
                    Err(e) => return err(e.0, e.1),
                };
                let v = a("value").cloned().unwrap_or(Value::Null);
                // A status monitor's own settings: the bcp008 module keeps them (no CONTROL needed: they change no audio).
                if let Kind::Monitor(k) = &o.kind {
                    let r = match id {
                        (2, 1) => Err((st::INVALID, "enabled has no meaning on a status monitor (BCP-008)".to_string())),
                        (3, 3) if v.as_u64().is_none_or(|x| x > u32::MAX as u64) => Err((st::PARAMETER, "statusReportingDelay wants NcUint32 (seconds)".to_string())),
                        (4, 14) if !v.is_boolean() => Err((st::PARAMETER, "autoResetCountersAndMessages wants NcBoolean".to_string())),
                        (3, 3) | (4, 14) if property(&o.class_id, id).is_some() => {
                            host.monitor_set(k, &format!("{}p{}", id.0, id.1), &v).map_err(|e| (st::DEVICE_ERROR, e))
                        }
                        _ => Err((0, String::new())),
                    };
                    match r {
                        Ok(_) => return (json!({"status": st::OK}), vec![(oid, id, v)]),
                        Err((0, _)) => {}
                        Err((s, m)) => return err(s, m),
                    }
                }
                // A parameter's value: written through its module.
                if let (Kind::Param(p), (3, 3)) = (&o.kind, id) {
                    if p.kind == PKind::Action {
                        return err(st::PROPERTY_NI, "an action has no value (Fire it)".into());
                    }
                    if p.set.is_none() {
                        return err(st::READONLY, format!("{} is read only", p.path));
                    }
                    let fits = match p.kind {
                        PKind::Bool => v.is_boolean(),
                        PKind::Number { .. } => v.is_number(),
                        _ => v.is_string(),
                    };
                    if !fits {
                        return err(st::PARAMETER, format!("{} wants {}", p.path, p.kind.name()));
                    }
                    if !host.control() {
                        return err(st::UNAUTHORIZED, "control from the network is off on this Tap (NMOS IS-12 tab: CONTROL)".into());
                    }
                    if !o.enabled {
                        return err(st::INVALID, "disabled".into());
                    }
                    return match host.param_set(&p.path, &v) {
                        Ok(_) => {
                            let now = host.param_value(&p.path);
                            (json!({"status": st::OK}), vec![(oid, id, if now.is_null() { v } else { now })])
                        }
                        Err(e) => err(st::DEVICE_ERROR, e),
                    };
                }
                return match self.set(oid, id, &v) {
                    Ok(changed) => (json!({"status": st::OK}), if changed { vec![(oid, id, v)] } else { Vec::new() }),
                    Err(e) => err(e.0, e.1),
                };
            }
            (1, 3) => need_id().and_then(|id| {
                let v = seq_value(self, id)?;
                let i = index()?;
                match v.as_array() {
                    Some(a) => a.get(i).cloned().ok_or((st::INDEX, format!("no item {i}"))),
                    None => Err((st::INDEX, "the sequence is null".into())),
                }
            }),
            (1, 4) | (1, 5) | (1, 6) => need_id().and_then(|id| {
                seq_value(self, id)?;
                Err((st::READONLY, "read-only sequence".into()))
            }),
            (1, 7) => need_id().and_then(|id| {
                let v = seq_value(self, id)?;
                Ok(v.as_array().map(|a| json!(a.len())).unwrap_or(Value::Null))
            }),
            (2, 1) if matches!(o.kind, Kind::Block(_)) => {
                let recurse = a("recurse").and_then(|v| v.as_bool()).unwrap_or(false);
                Ok(json!(self.find(oid, recurse, &|_| true)))
            }
            (2, 2) if matches!(o.kind, Kind::Block(_)) => match a("path").and_then(|v| v.as_array()) {
                Some(path) if !path.is_empty() => {
                    let mut at = oid;
                    let mut found = None;
                    for (i, r) in path.iter().enumerate() {
                        let Some(m) = self.members(at).into_iter().find(|m| Some(m.role.as_str()) == r.as_str()) else { found = None; break };
                        if i + 1 == path.len() {
                            found = Some(self.member_descriptor(m));
                        }
                        at = m.oid;
                    }
                    Ok(json!(found.into_iter().collect::<Vec<_>>()))
                }
                _ => Err((st::INVALID, "invalid path argument".into())),
            },
            (2, 3) if matches!(o.kind, Kind::Block(_)) => match a("role").and_then(|v| v.as_str()) {
                Some(role) if !role.is_empty() => {
                    let cs = a("caseSensitive").and_then(|v| v.as_bool()).unwrap_or(false);
                    let whole = a("matchWholeString").and_then(|v| v.as_bool()).unwrap_or(false);
                    let recurse = a("recurse").and_then(|v| v.as_bool()).unwrap_or(false);
                    let want = if cs { role.to_string() } else { role.to_lowercase() };
                    Ok(json!(self.find(oid, recurse, &|m| {
                        let r = if cs { m.role.clone() } else { m.role.to_lowercase() };
                        if whole { r == want } else { r.contains(&want) }
                    })))
                }
                _ => Err((st::INVALID, "invalid role argument".into())),
            },
            (2, 4) if matches!(o.kind, Kind::Block(_)) => match a("classId").map(ids) {
                Some(cid) if !cid.is_empty() => {
                    let derived = a("includeDerived").and_then(|v| v.as_bool()).unwrap_or(false);
                    let recurse = a("recurse").and_then(|v| v.as_bool()).unwrap_or(false);
                    Ok(json!(self.find(oid, recurse, &|m| if derived { m.class_id.starts_with(&cid) } else { m.class_id == cid })))
                }
                _ => Err((st::INVALID, "invalid classId argument".into())),
            },
            (3, 1) if matches!(o.kind, Kind::ClassManager) => {
                let inherited = a("includeInherited").and_then(|v| v.as_bool()).unwrap_or(false);
                match a("classId").map(ids) {
                    Some(c) if !c.is_empty() => class_descriptor(&c, inherited).ok_or((st::INVALID, format!("no class {c:?}"))),
                    _ => Err((st::INVALID, "invalid classId argument".into())),
                }
            }
            (3, 2) if matches!(o.kind, Kind::ClassManager) => {
                let inherited = a("includeInherited").and_then(|v| v.as_bool()).unwrap_or(false);
                match a("name").and_then(|v| v.as_str()) {
                    Some(n) => datatype_descriptor(n, inherited).ok_or((st::INVALID, format!("no datatype {n}"))),
                    None => Err((st::INVALID, "invalid name argument".into())),
                }
            }
            (4, _) if matches!(o.kind, Kind::Monitor(_)) => {
                let Kind::Monitor(k) = &o.kind else { unreachable!() };
                let name = class_descriptor(&o.class_id, false)
                    .and_then(|c| c["methods"].as_array()?.iter().find(|m| m["id"]["level"] == method.0 && m["id"]["index"] == method.1)?["name"].as_str().map(String::from));
                match name {
                    Some(n) => host.monitor_call(k, &n).map_err(|e| (st::DEVICE_ERROR, e)),
                    None => Err((st::METHOD_NI, format!("no method {}m{} on {}", method.0, method.1, class_name(&o.class_id)))),
                }
            }
            (3, 1) if matches!(&o.kind, Kind::Param(p) if p.kind == PKind::Action) => {
                let Kind::Param(p) = &o.kind else { unreachable!() };
                if p.set.is_none() {
                    return err(st::INVALID, format!("{} does nothing", p.path));
                }
                if !host.control() {
                    return err(st::UNAUTHORIZED, "control from the network is off on this Tap (NMOS IS-12 tab: CONTROL)".into());
                }
                if !o.enabled {
                    return err(st::INVALID, "disabled".into());
                }
                host.param_set(&p.path, &Value::Null).map(|_| Value::Null).map_err(|e| (st::DEVICE_ERROR, e))
            }
            (3, 1) => {
                let Kind::Endpoint { path, post, .. } = &o.kind else { return err(st::METHOD_NI, "no such method".into()) };
                if !*post {
                    return err(st::INVALID, format!("{path} takes no POST"));
                }
                if !host.control() {
                    return err(st::UNAUTHORIZED, "control from the network is off on this Tap (NMOS IS-12 tab: CONTROL)".into());
                }
                if !o.enabled {
                    return err(st::INVALID, "disabled".into());
                }
                // JSON text (the parameter's type), or a JSON value as it is.
                let body = match a("body") {
                    Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| json!(s)),
                    Some(v) if !v.is_null() => v.clone(),
                    _ => json!({}),
                };
                let r = match host.post(path, &body) {
                    Some(Ok(v)) => v,
                    Some(Err(e)) => return err(st::DEVICE_ERROR, e),
                    None => return err(st::DEVICE_ERROR, format!("{path} has no POST")),
                };
                let me = self.objs.get_mut(&oid).unwrap();
                me.last_result = r.clone();
                let text = json!(r.to_string());
                return (json!({"status": st::OK, "value": text}), vec![(oid, (3, 4), text)]);
            }
            _ => Err((st::METHOD_NI, format!("no method {}m{} on {}", method.0, method.1, class_name(&o.class_id)))),
        };
        match r {
            Ok(v) => ok(v),
            Err((s, m)) => err(s, m),
        }
    }

    /// Makes the bcp008 module's monitors now (`list`: [{key, classId, group, role, label}]) the objects: one block for
    /// each group under the root, one monitor object for each key (its oid kept while the Tap runs). Gives the blocks
    /// whose members changed.
    ///
    /// Why: the monitors follow the bcp008 module's list as it changes.
    pub fn sync_monitors(&mut self, list: &[Value]) -> Vec<u32> {
        let mut next = self.objs.keys().chain(self.monitor_oids.values()).max().copied().unwrap_or(3) + 1;
        let before: BTreeMap<u32, Vec<u32>> = self.objs.values().filter_map(|o| match &o.kind { Kind::Block(m) => Some((o.oid, m.clone())), _ => None }).collect();
        let mut wanted: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut keep: Vec<u32> = Vec::new();
        for m in list {
            let (Some(key), Some(group)) = (m["key"].as_str(), m["group"].as_str()) else { continue };
            let cid = ids(&m["classId"]);
            if !cid.starts_with(&STATUS_MONITOR) {
                continue;
            }
            // The group's block: role = the group.
            let block = match self.objs.values().find(|o| o.owner == Some(1) && o.role == group && matches!(o.kind, Kind::Block(_))) {
                Some(b) => b.oid,
                None => {
                    let b = *self.monitor_oids.entry(format!("block:{group}")).or_insert_with(|| { next += 1; next - 1 });
                    self.objs.insert(b, Obj {
                        oid: b, class_id: vec![1, 1], role: group.to_string(), owner: Some(1), description: format!("BCP-008 status monitors: {group}"),
                        kind: Kind::Block(Vec::new()), user_label: None, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
                    });
                    if let Some(Obj { kind: Kind::Block(r), .. }) = self.objs.get_mut(&1) {
                        r.push(b);
                    }
                    b
                }
            };
            let oid = *self.monitor_oids.entry(key.to_string()).or_insert_with(|| { next += 1; next - 1 });
            let role = m["role"].as_str().unwrap_or(key).replace('.', "-");
            let label = m["label"].as_str().unwrap_or(key).to_string();
            let user_label = self.objs.get(&oid).and_then(|o| o.user_label.clone());
            self.objs.insert(oid, Obj {
                oid, class_id: cid, role, owner: Some(block), description: label, kind: Kind::Monitor(key.to_string()),
                user_label, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
            });
            wanted.entry(group.to_string()).or_default().push(oid);
            keep.push(oid);
        }
        // Monitors that went: out of the tree (their oid is kept for their return).
        let gone: Vec<u32> = self.objs.values().filter(|o| matches!(o.kind, Kind::Monitor(_)) && !keep.contains(&o.oid)).map(|o| o.oid).collect();
        for g in gone {
            self.objs.remove(&g);
        }
        let blocks: Vec<(u32, String)> = self.objs.values().filter(|o| o.owner == Some(1) && o.oid != 1 && matches!(o.kind, Kind::Block(_))).map(|o| (o.oid, o.role.clone())).collect();
        for (b, group) in blocks {
            if let Some(Obj { kind: Kind::Block(m), .. }) = self.objs.get_mut(&b) {
                *m = wanted.remove(&group).unwrap_or_default();
            }
        }
        self.objs.values().filter_map(|o| match &o.kind { Kind::Block(m) if before.get(&o.oid) != Some(m) => Some(o.oid), _ => None }).collect()
    }

    /// Gives each monitor object: (oid, its key). Why: the watcher and session.rs map props to oids.
    pub fn monitor_keys(&self) -> Vec<(u32, String)> {
        self.objs.values().filter_map(|o| match &o.kind { Kind::Monitor(k) => Some((o.oid, k.clone())), _ => None }).collect()
    }

    /// Gives each oid that shows a live value: the endpoints with a GET. Why: the watcher reads them.
    pub fn live_oids(&self) -> Vec<(u32, String)> {
        self.objs
            .values()
            .filter_map(|o| match &o.kind {
                Kind::Endpoint { path, get: true, .. } => Some((o.oid, path.clone())),
                _ => None,
            })
            .collect()
    }

    /// Gives a summary for the Tap's own page. Why: GET /api/is12 lists each device with it.
    pub fn summary(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("module".into(), json!(self.module));
        m.insert("uuid".into(), json!(self.uuid));
        m.insert(
            "blocks".into(),
            json!(self.objs.values().filter_map(|o| match &o.kind {
                Kind::Endpoint { path, get, post } => Some(json!({"oid": o.oid, "role": o.role, "path": path, "get": get, "post": post, "label": o.user_label})),
                _ => None,
            }).collect::<Vec<_>>()),
        );
        m.insert("params".into(), json!(self.objs.values().filter(|o| matches!(o.kind, Kind::Param(_))).count()));
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct H;
    impl Host for H {
        fn get(&self, p: &str) -> Option<Result<Value, String>> {
            Some(Ok(json!({"path": p, "level": 3})))
        }
        fn post(&self, _p: &str, b: &Value) -> Option<Result<Value, String>> {
            Some(Ok(json!({"got": b})))
        }
        fn control(&self) -> bool {
            true
        }
    }

    fn dev() -> Device {
        Device::new("coms", "u", "s", "1", &[("/api/coms", true, true), ("/api/coms/names", true, false)])
    }

    #[test]
    fn standard_models_are_bundled() {
        assert_eq!(class_name(&[1, 1]), "NcBlock");
        assert_eq!(class_name(&[1, 3, 2]), "NcClassManager");
        assert!(datatype_descriptor("NcBlockMemberDescriptor", false).is_some());
        assert!(datatype_descriptor("NcString", false).is_some());
        let m = datatype_descriptor("NcBlockMemberDescriptor", true).unwrap();
        assert!(m["fields"].as_array().unwrap().iter().any(|f| f["name"] == "description"));
        let c = class_descriptor(&ENDPOINT_CLASS, true).unwrap();
        assert!(c["properties"].as_array().unwrap().iter().any(|p| p["name"] == "oid"));
        assert_eq!(level(&ENDPOINT_CLASS), 3);
        assert_eq!(parent(&ENDPOINT_CLASS), Some(vec![1, 2]));
        // Each property has a type, and each type that a class names is a datatype.
        for c in &registry().classes {
            for p in c["properties"].as_array().unwrap() {
                let t = p["typeName"].as_str().unwrap_or_else(|| panic!("{} untyped", p["name"]));
                assert!(datatype_descriptor(t, false).is_some(), "{t}");
            }
        }
    }

    struct P(std::sync::Mutex<Value>, bool);
    impl Host for P {
        fn get(&self, _p: &str) -> Option<Result<Value, String>> {
            None
        }
        fn post(&self, _p: &str, _b: &Value) -> Option<Result<Value, String>> {
            None
        }
        fn control(&self) -> bool {
            self.1
        }
        fn param_value(&self, _p: &str) -> Value {
            self.0.lock().unwrap().clone()
        }
        fn param_set(&self, _p: &str, v: &Value) -> Result<Value, String> {
            *self.0.lock().unwrap() = v.clone();
            Ok(json!({}))
        }
    }

    #[test]
    fn a_parameter_is_an_object_read_and_set_under_control() {
        let mut d = dev();
        d.add_params(&[
            Param::number("coms", "coms/talkback/level", "M451 · LEVEL", -20.0, 10.0, "dB", 0.5).read("/api/coms", "/level_db").write("/api/coms", r#"{"level_db": $v}"#),
            Param::action("coms", "coms/talkback/all/on", "M451 · ALL ON").write("/api/coms", r#"{"all": true}"#),
        ]);
        assert_eq!(d.objs[&6].role, "coms-talkback-level");
        assert_eq!(d.objs[&6].class_id, NUMBER_CLASS.to_vec());
        let h = P(std::sync::Mutex::new(json!(-3.0)), false);
        let (r, _) = d.invoke(6, (1, 1), &json!({"id": {"level": 3, "index": 3}}), &h);
        assert_eq!(r["value"], -3.0);
        let (r, _) = d.invoke(6, (1, 1), &json!({"id": {"level": 3, "index": 8}}), &h);
        assert_eq!(r["value"], "dB");
        let (r, _) = d.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 2.0}), &h);
        assert_eq!(r["status"], 401);
        let h = P(std::sync::Mutex::new(json!(-3.0)), true);
        let (r, ch) = d.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 2.0}), &h);
        assert_eq!(r["status"], 200);
        assert_eq!(ch[0], (6, (3, 3), json!(2.0)));
        let (r, _) = d.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": "x"}), &h);
        assert_eq!(r["status"], 417);
        let (r, _) = d.invoke(7, (3, 1), &json!({}), &h);
        assert_eq!(r["status"], 200);
        let (r, _) = d.invoke(1, (2, 1), &json!({}), &h);
        assert_eq!(r["value"].as_array().unwrap().len(), 6);
        assert_eq!(class_name(&STRING_CLASS), "WbsStringParameter");
        assert_eq!(d.param_oids(), vec![(6, "coms/talkback/level".to_string())]);
    }

    struct M(std::sync::Mutex<Vec<String>>);
    impl Host for M {
        fn get(&self, _p: &str) -> Option<Result<Value, String>> {
            None
        }
        fn post(&self, _p: &str, _b: &Value) -> Option<Result<Value, String>> {
            None
        }
        fn control(&self) -> bool {
            false
        }
        fn monitor(&self, k: &str) -> Value {
            json!({"props": {"3p1": 2, "3p2": format!("{k} lost"), "3p3": 3, "4p4": 2}, "touchpoints": [{"contextNamespace": "x-nmos", "resource": {"resourceType": "receiver", "id": "u"}}]})
        }
        fn monitor_set(&self, k: &str, p: &str, v: &Value) -> Result<Value, String> {
            self.0.lock().unwrap().push(format!("{k} {p} {v}"));
            Ok(json!({}))
        }
        fn monitor_call(&self, k: &str, m: &str) -> Result<Value, String> {
            Ok(json!([{"name": format!("{k} {m}"), "value": 1}]))
        }
    }

    #[test]
    fn bcp008_monitors_are_objects_in_blocks() {
        let mut d = Device::new("bcp008", "u", "s", "1", &[("/api/bcp008", true, true)]);
        let list = vec![
            json!({"key": "rx:a", "group": "receivers", "role": "rx-a", "label": "A", "classId": [1, 2, 2, 1]}),
            json!({"key": "mod:coms", "group": "modules", "role": "coms", "label": "COMS", "classId": [1, 2, 2]}),
        ];
        let changed = d.sync_monitors(&list);
        assert_eq!(changed.len(), 3); // Root + two blocks.
        let rx = d.monitor_keys().into_iter().find(|(_, k)| k == "rx:a").unwrap().0;
        let h = M(Default::default());
        let (r, _) = d.invoke(1, (2, 4), &json!({"classId": [1, 2, 2], "includeDerived": true, "recurse": true}), &h);
        assert_eq!(r["value"].as_array().unwrap().len(), 2);
        let (r, _) = d.invoke(rx, (1, 1), &json!({"id": {"level": 3, "index": 1}}), &h);
        assert_eq!(r["value"], 2);
        let (r, _) = d.invoke(rx, (1, 1), &json!({"id": {"level": 1, "index": 7}}), &h);
        assert_eq!(r["value"][0]["resource"]["resourceType"], "receiver");
        let (r, _) = d.invoke(rx, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 5}), &h);
        assert_eq!(r["status"], 200);
        let (r, _) = d.invoke(rx, (1, 2), &json!({"id": {"level": 3, "index": 1}, "value": 1}), &h);
        assert_eq!(r["status"], 405);
        let (r, _) = d.invoke(rx, (1, 2), &json!({"id": {"level": 2, "index": 1}, "value": false}), &h);
        assert_eq!(r["status"], 406);
        let (r, _) = d.invoke(rx, (4, 1), &json!({}), &h);
        assert_eq!(r["value"][0]["name"], "rx:a GetLostPacketCounters");
        assert_eq!(h.0.lock().unwrap()[0], "rx:a 3p3 5");
        let st = d.monitor_keys().into_iter().find(|(_, k)| k == "mod:coms").unwrap().0;
        let (r, _) = d.invoke(st, (1, 1), &json!({"id": {"level": 4, "index": 4}}), &h);
        assert_eq!(r["status"], 502);
        let (r, _) = d.invoke(3, (3, 1), &json!({"classId": [1, 2, 2, 1], "includeInherited": true}), &h);
        assert!(r["value"]["properties"].as_array().unwrap().iter().any(|p| p["name"] == "overallStatus"));
        // One goes: out of its block; back with the same oid.
        let changed = d.sync_monitors(&list[1..]);
        assert_eq!(changed.len(), 1);
        assert!(d.monitor_keys().iter().all(|(_, k)| k != "rx:a"));
        d.sync_monitors(&list);
        assert!(d.monitor_keys().contains(&(rx, "rx:a".to_string())));
    }

    #[test]
    fn tree_get_set_and_post() {
        let mut d = dev();
        let (r, _) = d.invoke(1, (2, 1), &json!({"recurse": true}), &H);
        let roles: Vec<&str> = r["value"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["DeviceManager", "ClassManager", "coms", "coms-names"]);
        let (r, _) = d.invoke(4, (1, 1), &json!({"id": {"level": 3, "index": 3}}), &H);
        let v: Value = serde_json::from_str(r["value"].as_str().unwrap()).unwrap();
        assert_eq!(v["path"], "/api/coms");
        let (r, ch) = d.invoke(4, (1, 2), &json!({"id": {"level": 1, "index": 6}, "value": "LINES"}), &H);
        assert_eq!(r["status"], 200);
        assert_eq!(ch.len(), 1);
        let (r, _) = d.invoke(4, (1, 2), &json!({"id": {"level": 1, "index": 5}, "value": "x"}), &H);
        assert_eq!(r["status"], 405);
        let (r, ch) = d.invoke(4, (3, 1), &json!({"body": "{\"a\": 1}"}), &H);
        let v: Value = serde_json::from_str(r["value"].as_str().unwrap()).unwrap();
        assert_eq!(v["got"]["a"], 1);
        assert_eq!(ch[0].1, (3, 4));
        let (r, _) = d.invoke(5, (3, 1), &json!({}), &H);
        assert_eq!(r["status"], 406);
        let (r, _) = d.invoke(1, (2, 2), &json!({"path": ["coms-names"]}), &H);
        assert_eq!(r["value"][0]["oid"], 5);
        let (r, _) = d.invoke(1, (1, 7), &json!({"id": {"level": 2, "index": 2}}), &H);
        assert_eq!(r["value"], 4);
        let (r, _) = d.invoke(3, (3, 1), &json!({"classId": [1, 2, 0, 1], "includeInherited": true}), &H);
        assert_eq!(r["value"]["name"], "WbsApiEndpoint");
        let (r, _) = d.invoke(99, (1, 1), &json!({}), &H);
        assert_eq!(r["status"], 404);
    }
}
