// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MS-05-02 device model of one Tap module, and the generic methods that each object answers.
//!
//! A module's device: root block (oid 1, role "root"), NcDeviceManager (2), NcClassManager (3), then one
//! WbsApiEndpoint worker per /api path the module answers (4…). A WbsApiEndpoint (class [1, 2, 0, 1]: NcWorker, no
//! IEEE OUI (Organizationally Unique Identifier) so authority key 0) holds the path (3p1), its methods (3p2), what GET answers (3p3) and what the last Post
//! answered (3p4), both as JSON (JavaScript Object Notation) text (NcString: every property
//! typed); Post (3m1) sends a body (JSON text, or a JSON
//! object) to the path, when the Tap allows control from the network.
//!
//! Then one object per parameter of the module (the Tap's parameter registry, `wbs_plugin::params`; XTM (Ward-Beck XTM
//! console) docs/LOGIC.md §5): WbsBoolParameter [1, 2, 0, 2] (value NcBoolean), WbsNumberParameter [1, 2, 0, 3] (value NcFloat64, its
//! minimum, maximum, step and unit), WbsStringParameter [1, 2, 0, 4] (value NcString; an enum's options),
//! WbsActionParameter [1, 2, 0, 5] (method Fire). Each holds its path (3p1), label (3p2), value (3p3) and onAir (3p4);
//! the value is read from the registry and Set (1m2) on it, or Fire (3m1), writes through the module's own POST, only
//! while the Tap allows control from the network.
//!
//! Then, in the bcp008 module's device only, AMWA (Advanced Media Workflow Association) BCP-008 status monitors (NMOS-BCP-008.WBSps.ca, the GENERATOR): one
//! block per group (receivers, senders, modules, racks), in each one NcReceiverMonitor [1, 2, 2, 1], NcSenderMonitor
//! [1, 2, 2, 2] or NcStatusMonitor [1, 2, 2] per thing the Tap watches. Their values are the bcp008 module's (Host::monitor),
//! the objects follow its list as it changes (Device::sync_monitors), each key keeping its oid for the run.
//!
//! The class and datatype descriptors are in classes.rs (re-exported here); the functions of the methods that
//! invoke runs, one for each method identifier, are in methods.rs.
//!
//! Why it is a separate file: the model is the IS-12 device without a transport. IS-12 (its server.rs and session.rs) serves it;
//! SNMP (Simple Network Management Protocol) and Ember+ read the same objects (wbs_nmos_model::model).

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use wbs_plugin::params::{Kind as ParameterKind, Param};

use crate::classes::{ids, property, registry};
use crate::methods::{call_monitor_method, failure, fire_action, get_control_class, get_datatype, no_method, Changes};
pub use crate::classes::{class_descriptor, class_name, datatype_descriptor, level, parameter_class, parent};

/// The MS-05-02 version that the device model gives. Why: the device manager's ncVersion.
pub const NC_VERSION: &str = "v1.0.0";
/// The class id of WbsApiEndpoint (NcWorker, no IEEE OUI, so the authority key is 0). Why: each /api path object.
pub const ENDPOINT_CLASS: [i64; 4] = [1, 2, 0, 1];
/// The class id of WbsBoolParameter. Why: a boolean parameter's object.
pub const BOOLEAN_CLASS: [i64; 4] = [1, 2, 0, 2];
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
    fn monitor_set(&self, key: &str, _property: &str, _value: &Value) -> Result<Value, String> {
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
    let role = path.trim_start_matches("/api/").trim_matches('/').replace(['/', '.'], "-");
    if role.is_empty() { "api".into() } else { role }
}

impl Device {
    /// Makes a module's device: root block, device manager, class manager, and one endpoint object for each path.
    ///
    /// Why: IS-12 (its server.rs) builds one device for each plugin; SNMP and Ember+ build the same.
    pub fn new(module: &str, uuid: &str, serial: &str, version: &str, paths: &[(&str, bool, bool)]) -> Device {
        let make_object = |oid: u32, class: &[i64], role: &str, owner: Option<u32>, description: String, kind: Kind| Obj {
            oid, class_id: class.to_vec(), role: role.into(), owner, description, kind, user_label: None, enabled: true,
            extra: BTreeMap::new(), last_result: Value::Null,
        };
        let mut objects = BTreeMap::new();
        let mut members = vec![2, 3];
        let mut roles: Vec<String> = vec!["DeviceManager".into(), "ClassManager".into()];
        let mut oid = 4;
        for (path, answers_get, answers_post) in paths {
            let mut role = role_of(path);
            let mut suffix = 2;
            while roles.contains(&role) {
                role = format!("{}-{suffix}", role_of(path));
                suffix += 1;
            }
            roles.push(role.clone());
            objects.insert(oid, make_object(oid, &ENDPOINT_CLASS, &role, Some(1), format!("{module} {path}"), Kind::Endpoint { path: path.to_string(), get: *answers_get, post: *answers_post }));
            members.push(oid);
            oid += 1;
        }
        objects.insert(1, make_object(1, &[1, 1], "root", None, format!("{module}: a Ward-Beck Audio Tap module"), Kind::Block(members)));
        objects.insert(2, make_object(2, &[1, 3, 1], "DeviceManager", Some(1), "Device manager".into(), Kind::DeviceManager));
        objects.insert(3, make_object(3, &[1, 3, 2], "ClassManager", Some(1), "Class manager".into(), Kind::ClassManager));
        Device { module: module.into(), uuid: uuid.into(), serial: serial.into(), version: version.into(), objs: objects, monitor_oids: BTreeMap::new() }
    }

    /// Adds one object for each parameter, after the API (Application Programming Interface) blocks (each with its own role: the path, "/" as "-").
    ///
    /// Why: each parameter of the module is an IS-12 object.
    pub fn add_params(&mut self, params: &[Param]) {
        // The oid of a monitor that went stays its own.
        let mut oid = self.objs.keys().chain(self.monitor_oids.values()).max().copied().unwrap_or(3) + 1;
        let mut roles: Vec<String> = self.objs.values().map(|object| object.role.clone()).collect();
        let mut added = Vec::new();
        for parameter in params {
            let base = parameter.path.replace(['/', '.'], "-");
            let mut role = base.clone();
            let mut suffix = 2;
            while roles.contains(&role) {
                role = format!("{base}-{suffix}");
                suffix += 1;
            }
            roles.push(role.clone());
            self.objs.insert(oid, Obj {
                oid, class_id: parameter_class(parameter).to_vec(), role, owner: Some(1), description: parameter.label.clone(), kind: Kind::Param(Box::new(parameter.clone())),
                user_label: None, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
            });
            added.push(oid);
            oid += 1;
        }
        if let Some(Obj { kind: Kind::Block(members), .. }) = self.objs.get_mut(&1) {
            members.extend(added);
        }
    }

    /// Gives each parameter object (not the actions): (oid, its path). Why: the watcher reads their values.
    pub fn param_oids(&self) -> Vec<(u32, String)> {
        self.objs.values().filter_map(|object| match &object.kind { Kind::Param(parameter) if parameter.kind != ParameterKind::Action => Some((object.oid, parameter.path.clone())), _ => None }).collect()
    }

    /// Gives an object's NcBlockMemberDescriptor. Why: the block methods give it.
    pub(crate) fn member_descriptor(&self, object: &Obj) -> Value {
        json!({"description": object.description, "role": object.role, "oid": object.oid, "constantOid": true, "classId": object.class_id,
               "userLabel": object.user_label, "owner": object.owner.unwrap_or(0)})
    }

    /// Gives the members of block `oid`. Why: the block methods walk them.
    pub(crate) fn members(&self, oid: u32) -> Vec<&Obj> {
        match self.objs.get(&oid).map(|object| &object.kind) {
            Some(Kind::Block(member_oids)) => member_oids.iter().filter_map(|member_oid| self.objs.get(member_oid)).collect(),
            _ => Vec::new(),
        }
    }

    /// Gives the members of block `oid` (and of the blocks inside, when `recurse`) that `keep` accepts.
    ///
    /// Why: GetMemberDescriptors and the Find methods use it.
    pub(crate) fn find(&self, oid: u32, recurse: bool, keep: &dyn Fn(&Obj) -> bool) -> Vec<Value> {
        let mut out = Vec::new();
        for member in self.members(oid) {
            if keep(member) {
                out.push(self.member_descriptor(member));
            }
            if recurse && matches!(member.kind, Kind::Block(_)) {
                out.extend(self.find(member.oid, true, keep));
            }
        }
        out
    }

    /// Gives the value of property `id` of object `oid`: Ok(value) or Err((status, message)).
    ///
    /// Why: Get (1m1), the notifications and the walk read each property through it.
    pub fn get(&self, oid: u32, id: (u32, u32), host: &dyn Host) -> Result<Value, (u16, String)> {
        let object = self.objs.get(&oid).ok_or((st::BAD_OID, "no such oid".to_string()))?;
        let key = format!("{}p{}", id.0, id.1);
        if let Some(value) = object.extra.get(&key) {
            return Ok(value.clone());
        }
        if let Kind::Monitor(monitor_key) = &object.kind {
            match id {
                (1, 1) | (1, 2) | (1, 3) | (1, 4) | (1, 5) | (1, 6) | (1, 8) => {}
                (1, 7) => return Ok(host.monitor(monitor_key)["touchpoints"].clone()),
                // enabled has no meaning on a status monitor (BCP-008): it is always true.
                (2, 1) => return Ok(json!(true)),
                _ if property(&object.class_id, id).is_none() => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&object.class_id)))),
                _ => {
                    let monitor = host.monitor(monitor_key);
                    if monitor.is_null() {
                        return Err((st::DEVICE_ERROR, format!("monitor {monitor_key} is gone")));
                    }
                    return match monitor["props"].get(&key) {
                        Some(value) => Ok(value.clone()),
                        None => Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&object.class_id)))),
                    };
                }
            }
        }
        let value = match (id, &object.kind) {
            ((1, 1), _) => json!(object.class_id),
            ((1, 2), _) => json!(object.oid),
            ((1, 3), _) => json!(true),
            ((1, 4), _) => json!(object.owner),
            ((1, 5), _) => json!(object.role),
            ((1, 6), _) => json!(object.user_label),
            ((1, 7), _) | ((1, 8), _) => Value::Null,
            ((2, 1), Kind::Block(_)) | ((2, 1), Kind::Endpoint { .. }) | ((2, 1), Kind::Param(_)) => json!(object.enabled),
            ((3, 1), Kind::Param(parameter)) => json!(parameter.path),
            ((3, 2), Kind::Param(parameter)) => json!(parameter.label),
            ((3, 3), Kind::Param(parameter)) if parameter.kind != ParameterKind::Action => host.param_value(&parameter.path),
            ((3, 4), Kind::Param(parameter)) => json!(parameter.on_air),
            ((3, 5), Kind::Param(parameter)) => match &parameter.kind {
                ParameterKind::Number { min, .. } => json!(min),
                ParameterKind::Enum(options) => json!(options),
                ParameterKind::Text => json!([]),
                _ => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&object.class_id)))),
            },
            ((3, 6), Kind::Param(parameter)) | ((3, 7), Kind::Param(parameter)) | ((3, 8), Kind::Param(parameter)) if matches!(parameter.kind, ParameterKind::Number { .. }) => {
                let ParameterKind::Number { max, step, unit, .. } = &parameter.kind else { unreachable!() };
                match id.1 {
                    6 => json!(max),
                    7 => json!(step),
                    _ => json!(unit),
                }
            }
            ((2, 2), Kind::Block(_)) => json!(self.members(oid).iter().map(|member| self.member_descriptor(member)).collect::<Vec<_>>()),
            ((3, 1), Kind::DeviceManager) => json!(NC_VERSION),
            ((3, 2), Kind::DeviceManager) => json!({"name": "Ward-Beck Systems", "organizationId": null, "website": "https://ward-beck.com"}),
            ((3, 3), Kind::DeviceManager) => json!({"name": format!("Ward-Beck Audio Tap · {}", self.module), "key": self.module, "revisionLevel": self.version,
                "brandName": "Ward-Beck Systems", "uuid": self.uuid, "description": "A module of the Ward-Beck Audio Tap, its API blocks as IS-12 objects"}),
            ((3, 4), Kind::DeviceManager) => json!(self.serial),
            ((3, 5), Kind::DeviceManager) | ((3, 6), Kind::DeviceManager) | ((3, 7), Kind::DeviceManager) | ((3, 10), Kind::DeviceManager) => Value::Null,
            ((3, 8), Kind::DeviceManager) => json!({"generic": 1, "deviceSpecificDetails": null}),
            ((3, 9), Kind::DeviceManager) => json!(1),
            ((3, 1), Kind::ClassManager) => json!(registry().classes.iter().filter_map(|class| class_descriptor(&ids(&class["classId"]), false)).collect::<Vec<_>>()),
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
                        Some(Ok(value)) => json!(value.to_string()),
                        Some(Err(error)) => return Err((st::DEVICE_ERROR, error)),
                        None => Value::Null,
                    }
                }
            }
            ((3, 4), Kind::Endpoint { .. }) => if object.last_result.is_null() { Value::Null } else { json!(object.last_result.to_string()) },
            _ => return Err((st::PROPERTY_NI, format!("no property {key} on {}", class_name(&object.class_id)))),
        };
        Ok(value)
    }

    /// Sets property `id` of `oid`: Ok(changed) or Err((status, message)).
    ///
    /// Why: Set (1m2) on a writable property (userLabel, enabled, a monitor setting).
    pub fn set(&mut self, oid: u32, id: (u32, u32), value: &Value) -> Result<bool, (u16, String)> {
        let object = self.objs.get(&oid).ok_or((st::BAD_OID, "no such oid".to_string()))?;
        let descriptor = property(&object.class_id, id).ok_or((st::PROPERTY_NI, format!("no property {}p{}", id.0, id.1)))?;
        if descriptor["isReadOnly"] == true {
            return Err((st::READONLY, format!("{} is read only", descriptor["name"].as_str().unwrap_or("?"))));
        }
        let nullable = descriptor["isNullable"] == true;
        let ok = match descriptor["typeName"].as_str() {
            Some("NcString") => value.is_string() || (nullable && value.is_null()),
            Some("NcBoolean") => value.is_boolean() || (nullable && value.is_null()),
            _ => true,
        };
        if !ok {
            return Err((st::PARAMETER, format!("{} wants {}", descriptor["name"].as_str().unwrap_or("?"), descriptor["typeName"])));
        }
        let object = self.objs.get_mut(&oid).unwrap();
        let changed = match id {
            (1, 6) => {
                let new_value = value.as_str().map(String::from);
                let changed = object.user_label != new_value;
                object.user_label = new_value;
                changed
            }
            (2, 1) => {
                let new_value = value.as_bool().unwrap_or(true);
                let changed = object.enabled != new_value;
                object.enabled = new_value;
                changed
            }
            _ => {
                let key = format!("{}p{}", id.0, id.1);
                object.extra.insert(key, value.clone()) != Some(value.clone())
            }
        };
        Ok(changed)
    }

    /// Runs one command, and gives the result ({"status", "value"?, "errorMessage"?}) and the property changes that it
    /// made ((oid, (level, index), value)) for the notifications.
    ///
    /// Why: session.rs calls it for each command of a frame. It only matches the method identifier (and, where one
    /// identifier means different things, the object's kind) and calls that method's function (methods.rs).
    pub fn invoke(&mut self, oid: u32, method: (u32, u32), arguments: &Value, host: &dyn Host) -> (Value, Changes) {
        let Some(object) = self.objs.get(&oid).cloned() else { return failure((st::BAD_OID, format!("oid {oid} not found"))) };
        let answer = match (method, &object.kind) {
            ((1, 1), _) => self.get_property(oid, arguments, host),
            ((1, 2), _) => self.set_property(&object, arguments, host),
            ((1, 3), _) => self.get_sequence_item(&object, arguments, host),
            // SetSequenceItem, AddSequenceItem and RemoveSequenceItem: each sequence of this model is read only.
            ((1, 4) | (1, 5) | (1, 6), _) => self.change_sequence(&object, arguments, host),
            ((1, 7), _) => self.get_sequence_length(&object, arguments, host),
            ((2, 1), Kind::Block(_)) => self.get_member_descriptors(oid, arguments),
            ((2, 2), Kind::Block(_)) => self.find_members_by_path(oid, arguments),
            ((2, 3), Kind::Block(_)) => self.find_members_by_role(oid, arguments),
            ((2, 4), Kind::Block(_)) => self.find_members_by_class_id(oid, arguments),
            ((3, 1), Kind::ClassManager) => get_control_class(arguments),
            ((3, 2), Kind::ClassManager) => get_datatype(arguments),
            ((3, 1), Kind::Param(parameter)) if parameter.kind == ParameterKind::Action => fire_action(&object, parameter, host),
            ((3, 1), Kind::Endpoint { path, post, .. }) => self.post_to_endpoint(&object, path, *post, arguments, host),
            ((3, 1), _) => Err((st::METHOD_NI, "no such method".into())),
            ((4, _), Kind::Monitor(key)) => call_monitor_method(&object, key, method, host),
            _ => Err(no_method(&object, method)),
        };
        answer.unwrap_or_else(failure)
    }

    /// Makes the bcp008 module's monitors now (`list`: [{key, classId, group, role, label}]) the objects: one block for
    /// each group under the root, one monitor object for each key (its oid kept while the Tap runs). Gives the blocks
    /// whose members changed.
    ///
    /// Why: the monitors follow the bcp008 module's list as it changes.
    pub fn sync_monitors(&mut self, list: &[Value]) -> Vec<u32> {
        let mut next = self.objs.keys().chain(self.monitor_oids.values()).max().copied().unwrap_or(3) + 1;
        let before: BTreeMap<u32, Vec<u32>> = self.objs.values().filter_map(|object| match &object.kind { Kind::Block(members) => Some((object.oid, members.clone())), _ => None }).collect();
        let mut wanted: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut keep: Vec<u32> = Vec::new();
        for monitor_entry in list {
            let (Some(key), Some(group)) = (monitor_entry["key"].as_str(), monitor_entry["group"].as_str()) else { continue };
            let class_id = ids(&monitor_entry["classId"]);
            if !class_id.starts_with(&STATUS_MONITOR) {
                continue;
            }
            // The group's block: role = the group.
            let block = match self.objs.values().find(|object| object.owner == Some(1) && object.role == group && matches!(object.kind, Kind::Block(_))) {
                Some(block_object) => block_object.oid,
                None => {
                    let block_oid = *self.monitor_oids.entry(format!("block:{group}")).or_insert_with(|| { next += 1; next - 1 });
                    self.objs.insert(block_oid, Obj {
                        oid: block_oid, class_id: vec![1, 1], role: group.to_string(), owner: Some(1), description: format!("BCP-008 status monitors: {group}"),
                        kind: Kind::Block(Vec::new()), user_label: None, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
                    });
                    if let Some(Obj { kind: Kind::Block(root_members), .. }) = self.objs.get_mut(&1) {
                        root_members.push(block_oid);
                    }
                    block_oid
                }
            };
            let oid = *self.monitor_oids.entry(key.to_string()).or_insert_with(|| { next += 1; next - 1 });
            let role = monitor_entry["role"].as_str().unwrap_or(key).replace('.', "-");
            let label = monitor_entry["label"].as_str().unwrap_or(key).to_string();
            let user_label = self.objs.get(&oid).and_then(|object| object.user_label.clone());
            self.objs.insert(oid, Obj {
                oid, class_id, role, owner: Some(block), description: label, kind: Kind::Monitor(key.to_string()),
                user_label, enabled: true, extra: BTreeMap::new(), last_result: Value::Null,
            });
            wanted.entry(group.to_string()).or_default().push(oid);
            keep.push(oid);
        }
        // Monitors that went: out of the tree (their oid is kept for their return).
        let gone: Vec<u32> = self.objs.values().filter(|object| matches!(object.kind, Kind::Monitor(_)) && !keep.contains(&object.oid)).map(|object| object.oid).collect();
        for gone_oid in gone {
            self.objs.remove(&gone_oid);
        }
        let blocks: Vec<(u32, String)> = self.objs.values().filter(|object| object.owner == Some(1) && object.oid != 1 && matches!(object.kind, Kind::Block(_))).map(|object| (object.oid, object.role.clone())).collect();
        for (block_oid, group) in blocks {
            if let Some(Obj { kind: Kind::Block(members), .. }) = self.objs.get_mut(&block_oid) {
                *members = wanted.remove(&group).unwrap_or_default();
            }
        }
        self.objs.values().filter_map(|object| match &object.kind { Kind::Block(members) if before.get(&object.oid) != Some(members) => Some(object.oid), _ => None }).collect()
    }

    /// Gives each monitor object: (oid, its key). Why: the watcher and session.rs map properties to oids.
    pub fn monitor_keys(&self) -> Vec<(u32, String)> {
        self.objs.values().filter_map(|object| match &object.kind { Kind::Monitor(key) => Some((object.oid, key.clone())), _ => None }).collect()
    }

    /// Gives each oid that shows a live value: the endpoints with a GET. Why: the watcher reads them.
    pub fn live_oids(&self) -> Vec<(u32, String)> {
        self.objs
            .values()
            .filter_map(|object| match &object.kind {
                Kind::Endpoint { path, get: true, .. } => Some((object.oid, path.clone())),
                _ => None,
            })
            .collect()
    }

    /// Gives a summary for the Tap's own page. Why: GET /api/is12 lists each device with it.
    pub fn summary(&self) -> Map<String, Value> {
        let mut summary = Map::new();
        summary.insert("module".into(), json!(self.module));
        summary.insert("uuid".into(), json!(self.uuid));
        summary.insert(
            "blocks".into(),
            json!(self.objs.values().filter_map(|object| match &object.kind {
                Kind::Endpoint { path, get, post } => Some(json!({"oid": object.oid, "role": object.role, "path": path, "get": get, "post": post, "label": object.user_label})),
                _ => None,
            }).collect::<Vec<_>>()),
        );
        summary.insert("params".into(), json!(self.objs.values().filter(|object| matches!(object.kind, Kind::Param(_))).count()));
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EchoHost;
    impl Host for EchoHost {
        fn get(&self, path: &str) -> Option<Result<Value, String>> {
            Some(Ok(json!({"path": path, "level": 3})))
        }
        fn post(&self, _path: &str, body: &Value) -> Option<Result<Value, String>> {
            Some(Ok(json!({"got": body})))
        }
        fn control(&self) -> bool {
            true
        }
    }

    fn coms_device() -> Device {
        Device::new("coms", "u", "s", "1", &[("/api/coms", true, true), ("/api/coms/names", true, false)])
    }

    #[test]
    fn standard_models_are_bundled() {
        assert_eq!(class_name(&[1, 1]), "NcBlock");
        assert_eq!(class_name(&[1, 3, 2]), "NcClassManager");
        assert!(datatype_descriptor("NcBlockMemberDescriptor", false).is_some());
        assert!(datatype_descriptor("NcString", false).is_some());
        let descriptor = datatype_descriptor("NcBlockMemberDescriptor", true).unwrap();
        assert!(descriptor["fields"].as_array().unwrap().iter().any(|field| field["name"] == "description"));
        let class = class_descriptor(&ENDPOINT_CLASS, true).unwrap();
        assert!(class["properties"].as_array().unwrap().iter().any(|property| property["name"] == "oid"));
        assert_eq!(level(&ENDPOINT_CLASS), 3);
        assert_eq!(parent(&ENDPOINT_CLASS), Some(vec![1, 2]));
        // Each property has a type, and each type that a class names is a datatype.
        for class in &registry().classes {
            for property in class["properties"].as_array().unwrap() {
                let type_name = property["typeName"].as_str().unwrap_or_else(|| panic!("{} untyped", property["name"]));
                assert!(datatype_descriptor(type_name, false).is_some(), "{type_name}");
            }
        }
    }

    struct ParameterHost(std::sync::Mutex<Value>, bool);
    impl Host for ParameterHost {
        fn get(&self, _path: &str) -> Option<Result<Value, String>> {
            None
        }
        fn post(&self, _path: &str, _body: &Value) -> Option<Result<Value, String>> {
            None
        }
        fn control(&self) -> bool {
            self.1
        }
        fn param_value(&self, _path: &str) -> Value {
            self.0.lock().unwrap().clone()
        }
        fn param_set(&self, _path: &str, value: &Value) -> Result<Value, String> {
            *self.0.lock().unwrap() = value.clone();
            Ok(json!({}))
        }
    }

    #[test]
    fn a_parameter_is_an_object_read_and_set_under_control() {
        let mut device = coms_device();
        device.add_params(&[
            Param::number("coms", "coms/talkback/level", "M451 · LEVEL", -20.0, 10.0, "dB", 0.5).read("/api/coms", "/level_db").write("/api/coms", r#"{"level_db": $v}"#),
            Param::action("coms", "coms/talkback/all/on", "M451 · ALL ON").write("/api/coms", r#"{"all": true}"#),
        ]);
        assert_eq!(device.objs[&6].role, "coms-talkback-level");
        assert_eq!(device.objs[&6].class_id, NUMBER_CLASS.to_vec());
        let host = ParameterHost(std::sync::Mutex::new(json!(-3.0)), false);
        let (reply, _) = device.invoke(6, (1, 1), &json!({"id": {"level": 3, "index": 3}}), &host);
        assert_eq!(reply["value"], -3.0);
        let (reply, _) = device.invoke(6, (1, 1), &json!({"id": {"level": 3, "index": 8}}), &host);
        assert_eq!(reply["value"], "dB");
        let (reply, _) = device.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 2.0}), &host);
        assert_eq!(reply["status"], 401);
        let host = ParameterHost(std::sync::Mutex::new(json!(-3.0)), true);
        let (reply, changes) = device.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 2.0}), &host);
        assert_eq!(reply["status"], 200);
        assert_eq!(changes[0], (6, (3, 3), json!(2.0)));
        let (reply, _) = device.invoke(6, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": "x"}), &host);
        assert_eq!(reply["status"], 417);
        let (reply, _) = device.invoke(7, (3, 1), &json!({}), &host);
        assert_eq!(reply["status"], 200);
        let (reply, _) = device.invoke(1, (2, 1), &json!({}), &host);
        assert_eq!(reply["value"].as_array().unwrap().len(), 6);
        assert_eq!(class_name(&STRING_CLASS), "WbsStringParameter");
        assert_eq!(device.param_oids(), vec![(6, "coms/talkback/level".to_string())]);
    }

    struct MonitorHost(std::sync::Mutex<Vec<String>>);
    impl Host for MonitorHost {
        fn get(&self, _path: &str) -> Option<Result<Value, String>> {
            None
        }
        fn post(&self, _path: &str, _body: &Value) -> Option<Result<Value, String>> {
            None
        }
        fn control(&self) -> bool {
            false
        }
        fn monitor(&self, key: &str) -> Value {
            json!({"props": {"3p1": 2, "3p2": format!("{key} lost"), "3p3": 3, "4p4": 2}, "touchpoints": [{"contextNamespace": "x-nmos", "resource": {"resourceType": "receiver", "id": "u"}}]})
        }
        fn monitor_set(&self, key: &str, property: &str, value: &Value) -> Result<Value, String> {
            self.0.lock().unwrap().push(format!("{key} {property} {value}"));
            Ok(json!({}))
        }
        fn monitor_call(&self, key: &str, method: &str) -> Result<Value, String> {
            Ok(json!([{"name": format!("{key} {method}"), "value": 1}]))
        }
    }

    #[test]
    fn bcp008_monitors_are_objects_in_blocks() {
        let mut device = Device::new("bcp008", "u", "s", "1", &[("/api/bcp008", true, true)]);
        let list = vec![
            json!({"key": "rx:a", "group": "receivers", "role": "rx-a", "label": "A", "classId": [1, 2, 2, 1]}),
            json!({"key": "mod:coms", "group": "modules", "role": "coms", "label": "COMS", "classId": [1, 2, 2]}),
        ];
        let changed = device.sync_monitors(&list);
        assert_eq!(changed.len(), 3); // Root + two blocks.
        let receiver_oid = device.monitor_keys().into_iter().find(|(_, key)| key == "rx:a").unwrap().0;
        let host = MonitorHost(Default::default());
        let (reply, _) = device.invoke(1, (2, 4), &json!({"classId": [1, 2, 2], "includeDerived": true, "recurse": true}), &host);
        assert_eq!(reply["value"].as_array().unwrap().len(), 2);
        let (reply, _) = device.invoke(receiver_oid, (1, 1), &json!({"id": {"level": 3, "index": 1}}), &host);
        assert_eq!(reply["value"], 2);
        let (reply, _) = device.invoke(receiver_oid, (1, 1), &json!({"id": {"level": 1, "index": 7}}), &host);
        assert_eq!(reply["value"][0]["resource"]["resourceType"], "receiver");
        let (reply, _) = device.invoke(receiver_oid, (1, 2), &json!({"id": {"level": 3, "index": 3}, "value": 5}), &host);
        assert_eq!(reply["status"], 200);
        let (reply, _) = device.invoke(receiver_oid, (1, 2), &json!({"id": {"level": 3, "index": 1}, "value": 1}), &host);
        assert_eq!(reply["status"], 405);
        let (reply, _) = device.invoke(receiver_oid, (1, 2), &json!({"id": {"level": 2, "index": 1}, "value": false}), &host);
        assert_eq!(reply["status"], 406);
        let (reply, _) = device.invoke(receiver_oid, (4, 1), &json!({}), &host);
        assert_eq!(reply["value"][0]["name"], "rx:a GetLostPacketCounters");
        assert_eq!(host.0.lock().unwrap()[0], "rx:a 3p3 5");
        let status_monitor_oid = device.monitor_keys().into_iter().find(|(_, key)| key == "mod:coms").unwrap().0;
        let (reply, _) = device.invoke(status_monitor_oid, (1, 1), &json!({"id": {"level": 4, "index": 4}}), &host);
        assert_eq!(reply["status"], 502);
        let (reply, _) = device.invoke(3, (3, 1), &json!({"classId": [1, 2, 2, 1], "includeInherited": true}), &host);
        assert!(reply["value"]["properties"].as_array().unwrap().iter().any(|path| path["name"] == "overallStatus"));
        // One goes: out of its block; back with the same oid.
        let changed = device.sync_monitors(&list[1..]);
        assert_eq!(changed.len(), 1);
        assert!(device.monitor_keys().iter().all(|(_, key)| key != "rx:a"));
        device.sync_monitors(&list);
        assert!(device.monitor_keys().contains(&(receiver_oid, "rx:a".to_string())));
    }

    #[test]
    fn tree_get_set_and_post() {
        let mut device = coms_device();
        let (reply, _) = device.invoke(1, (2, 1), &json!({"recurse": true}), &EchoHost);
        let roles: Vec<&str> = reply["value"].as_array().unwrap().iter().map(|descriptor| descriptor["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["DeviceManager", "ClassManager", "coms", "coms-names"]);
        let (reply, _) = device.invoke(4, (1, 1), &json!({"id": {"level": 3, "index": 3}}), &EchoHost);
        let answer: Value = serde_json::from_str(reply["value"].as_str().unwrap()).unwrap();
        assert_eq!(answer["path"], "/api/coms");
        let (reply, changes) = device.invoke(4, (1, 2), &json!({"id": {"level": 1, "index": 6}, "value": "LINES"}), &EchoHost);
        assert_eq!(reply["status"], 200);
        assert_eq!(changes.len(), 1);
        let (reply, _) = device.invoke(4, (1, 2), &json!({"id": {"level": 1, "index": 5}, "value": "x"}), &EchoHost);
        assert_eq!(reply["status"], 405);
        let (reply, changes) = device.invoke(4, (3, 1), &json!({"body": "{\"a\": 1}"}), &EchoHost);
        let answer: Value = serde_json::from_str(reply["value"].as_str().unwrap()).unwrap();
        assert_eq!(answer["got"]["a"], 1);
        assert_eq!(changes[0].1, (3, 4));
        let (reply, _) = device.invoke(5, (3, 1), &json!({}), &EchoHost);
        assert_eq!(reply["status"], 406);
        let (reply, _) = device.invoke(1, (2, 2), &json!({"path": ["coms-names"]}), &EchoHost);
        assert_eq!(reply["value"][0]["oid"], 5);
        let (reply, _) = device.invoke(1, (1, 7), &json!({"id": {"level": 2, "index": 2}}), &EchoHost);
        assert_eq!(reply["value"], 4);
        let (reply, _) = device.invoke(3, (3, 1), &json!({"classId": [1, 2, 0, 1], "includeInherited": true}), &EchoHost);
        assert_eq!(reply["value"]["name"], "WbsApiEndpoint");
        let (reply, _) = device.invoke(99, (1, 1), &json!({}), &EchoHost);
        assert_eq!(reply["status"], 404);
    }
}
