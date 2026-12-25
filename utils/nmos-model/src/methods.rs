// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The functions of the MS-05-02 methods that `Device::invoke` (model.rs) runs: one for each method identifier.
//!
//! Why it is a separate file: invoke only matches and calls; each method's arguments, checks and answer are here.
//! Each function gives an Answer: the reply and the property changes, or the NcMethodStatus and message of a failure.

use serde_json::{json, Value};
use wbs_plugin::params::{Kind as ParameterKind, Param};

use crate::classes::{class_descriptor, class_name, datatype_descriptor, ids, property};
use crate::model::{st, Device, Host, Kind, Obj};

/// The property changes that a command made: (oid, (level, index), value). Why: the notifications send them.
pub(crate) type Changes = Vec<(u32, (u32, u32), Value)>;

/// A command that did not work: its NcMethodStatus and its message.
type Failure = (u16, String);

/// What a method gives: the reply and the changes, or the failure.
type Answer = Result<(Value, Changes), Failure>;

/// Gives the reply of a failure. Why: each failed command has this form.
pub(crate) fn failure((status, message): Failure) -> (Value, Changes) {
    (json!({"status": status, "errorMessage": message}), Vec::new())
}

/// Gives the answer of a method that reads: a value, and no changes.
fn success(value: Value) -> Answer {
    Ok((json!({"status": st::OK, "value": value}), Vec::new()))
}

/// Gives the failure of a method that the object does not have.
pub(crate) fn no_method(object: &Obj, method: (u32, u32)) -> Failure {
    (st::METHOD_NI, format!("no method {}m{} on {}", method.0, method.1, class_name(&object.class_id)))
}

/// Gives the "id" argument (an NcPropertyId).
fn property_argument(arguments: &Value) -> Result<(u32, u32), Failure> {
    let read = || -> Option<(u32, u32)> {
        let value = arguments.get("id")?;
        Some((value.get("level")?.as_u64()? as u32, value.get("index")?.as_u64()? as u32))
    };
    read().ok_or((st::INVALID, "invalid id argument".to_string()))
}

/// Gives a boolean argument: false when it is not there.
fn flag_argument(arguments: &Value, key: &str) -> bool {
    arguments.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Tells if a command may change something through the Tap. Why: control from the network must be allowed, and the object enabled.
fn require_control(object: &Obj, host: &dyn Host) -> Result<(), Failure> {
    if !host.control() {
        return Err((st::UNAUTHORIZED, "control from the network is off on this Tap (NMOS IS-12 tab: CONTROL)".into()));
    }
    if !object.enabled {
        return Err((st::INVALID, "disabled".into()));
    }
    Ok(())
}

/// Sets a status monitor's own setting: the bcp008 module keeps it (no CONTROL needed: they change no audio).
/// None: not a setting of the monitor, so Set goes on as for any object.
fn set_monitor_setting(object: &Obj, key: &str, id: (u32, u32), value: &Value, host: &dyn Host) -> Option<Answer> {
    let failed = |status: u16, message: &str| Some(Err((status, message.to_string())));
    match id {
        (2, 1) => failed(st::INVALID, "enabled has no meaning on a status monitor (BCP-008)"),
        (3, 3) if value.as_u64().is_none_or(|delay| delay > u32::MAX as u64) => failed(st::PARAMETER, "statusReportingDelay wants NcUint32 (seconds)"),
        (4, 14) if !value.is_boolean() => failed(st::PARAMETER, "autoResetCountersAndMessages wants NcBoolean"),
        (3, 3) | (4, 14) if property(&object.class_id, id).is_some() => Some(
            host.monitor_set(key, &format!("{}p{}", id.0, id.1), value)
                .map(|_| (json!({"status": st::OK}), vec![(object.oid, id, value.clone())]))
                .map_err(|error| (st::DEVICE_ERROR, error)),
        ),
        _ => None,
    }
}

/// Sets a parameter's value: written through its module.
fn set_parameter_value(object: &Obj, parameter: &Param, id: (u32, u32), value: Value, host: &dyn Host) -> Answer {
    if parameter.kind == ParameterKind::Action {
        return Err((st::PROPERTY_NI, "an action has no value (Fire it)".into()));
    }
    if parameter.set.is_none() {
        return Err((st::READONLY, format!("{} is read only", parameter.path)));
    }
    let fits = match parameter.kind {
        ParameterKind::Bool => value.is_boolean(),
        ParameterKind::Number { .. } => value.is_number(),
        _ => value.is_string(),
    };
    if !fits {
        return Err((st::PARAMETER, format!("{} wants {}", parameter.path, parameter.kind.name())));
    }
    require_control(object, host)?;
    host.param_set(&parameter.path, &value).map_err(|error| (st::DEVICE_ERROR, error))?;
    let now = host.param_value(&parameter.path);
    Ok((json!({"status": st::OK}), vec![(object.oid, id, if now.is_null() { value } else { now })]))
}

/// NcClassManager GetControlClass (3m1).
pub(crate) fn get_control_class(arguments: &Value) -> Answer {
    let inherited = flag_argument(arguments, "includeInherited");
    match arguments.get("classId").map(ids) {
        Some(class) if !class.is_empty() => success(class_descriptor(&class, inherited).ok_or((st::INVALID, format!("no class {class:?}")))?),
        _ => Err((st::INVALID, "invalid classId argument".into())),
    }
}

/// NcClassManager GetDatatype (3m2).
pub(crate) fn get_datatype(arguments: &Value) -> Answer {
    let inherited = flag_argument(arguments, "includeInherited");
    match arguments.get("name").and_then(Value::as_str) {
        Some(name) => success(datatype_descriptor(name, inherited).ok_or((st::INVALID, format!("no datatype {name}")))?),
        None => Err((st::INVALID, "invalid name argument".into())),
    }
}

/// WbsActionParameter Fire (3m1).
pub(crate) fn fire_action(object: &Obj, parameter: &Param, host: &dyn Host) -> Answer {
    if parameter.set.is_none() {
        return Err((st::INVALID, format!("{} does nothing", parameter.path)));
    }
    require_control(object, host)?;
    host.param_set(&parameter.path, &Value::Null).map_err(|error| (st::DEVICE_ERROR, error))?;
    success(Value::Null)
}

/// A status monitor's own methods (level 4: GetLostPacketCounters, ResetCountersAndMessages …).
pub(crate) fn call_monitor_method(object: &Obj, key: &str, method: (u32, u32), host: &dyn Host) -> Answer {
    let name = class_descriptor(&object.class_id, false)
        .and_then(|class| class["methods"].as_array()?.iter().find(|method_descriptor| method_descriptor["id"]["level"] == method.0 && method_descriptor["id"]["index"] == method.1)?["name"].as_str().map(String::from))
        .ok_or_else(|| no_method(object, method))?;
    success(host.monitor_call(key, &name).map_err(|error| (st::DEVICE_ERROR, error))?)
}

impl Device {
    /// NcObject Get (1m1).
    pub(crate) fn get_property(&self, oid: u32, arguments: &Value, host: &dyn Host) -> Answer {
        success(self.get(oid, property_argument(arguments)?, host)?)
    }

    /// NcObject Set (1m2): a monitor's setting, a parameter's value, else a writable property of the object.
    pub(crate) fn set_property(&mut self, object: &Obj, arguments: &Value, host: &dyn Host) -> Answer {
        let id = property_argument(arguments)?;
        let value = arguments.get("value").cloned().unwrap_or(Value::Null);
        if let Kind::Monitor(key) = &object.kind {
            if let Some(answer) = set_monitor_setting(object, key, id, &value, host) {
                return answer;
            }
        }
        if let (Kind::Param(parameter), (3, 3)) = (&object.kind, id) {
            return set_parameter_value(object, parameter, id, value, host);
        }
        let changed = self.set(object.oid, id, &value)?;
        Ok((json!({"status": st::OK}), if changed { vec![(object.oid, id, value)] } else { Vec::new() }))
    }

    /// Gives the value of a sequence property: a failure when the property is not there or is not a sequence.
    fn sequence_value(&self, object: &Obj, id: (u32, u32), host: &dyn Host) -> Result<Value, Failure> {
        let descriptor = property(&object.class_id, id).ok_or((st::PROPERTY_NI, format!("no property {}p{}", id.0, id.1)))?;
        if descriptor["isSequence"] != true {
            return Err((st::INVALID, format!("{} is not a sequence", descriptor["name"].as_str().unwrap_or("?"))));
        }
        self.get(object.oid, id, host)
    }

    /// NcObject GetSequenceItem (1m3).
    pub(crate) fn get_sequence_item(&self, object: &Obj, arguments: &Value, host: &dyn Host) -> Answer {
        let value = self.sequence_value(object, property_argument(arguments)?, host)?;
        let item_index = arguments.get("index").and_then(Value::as_u64).ok_or((st::INVALID, "invalid index argument".to_string()))? as usize;
        match value.as_array() {
            Some(items) => success(items.get(item_index).cloned().ok_or((st::INDEX, format!("no item {item_index}")))?),
            None => Err((st::INDEX, "the sequence is null".into())),
        }
    }

    /// NcObject SetSequenceItem (1m4), AddSequenceItem (1m5) and RemoveSequenceItem (1m6): refused, each sequence is read only.
    pub(crate) fn change_sequence(&self, object: &Obj, arguments: &Value, host: &dyn Host) -> Answer {
        self.sequence_value(object, property_argument(arguments)?, host)?;
        Err((st::READONLY, "read-only sequence".into()))
    }

    /// NcObject GetSequenceLength (1m7).
    pub(crate) fn get_sequence_length(&self, object: &Obj, arguments: &Value, host: &dyn Host) -> Answer {
        let value = self.sequence_value(object, property_argument(arguments)?, host)?;
        success(value.as_array().map(|items| json!(items.len())).unwrap_or(Value::Null))
    }

    /// NcBlock GetMemberDescriptors (2m1).
    pub(crate) fn get_member_descriptors(&self, oid: u32, arguments: &Value) -> Answer {
        success(json!(self.find(oid, flag_argument(arguments, "recurse"), &|_| true)))
    }

    /// NcBlock FindMembersByPath (2m2): the member at the end of the path of roles, if it is there.
    pub(crate) fn find_members_by_path(&self, oid: u32, arguments: &Value) -> Answer {
        let path = arguments.get("path").and_then(Value::as_array).filter(|path| !path.is_empty()).ok_or((st::INVALID, "invalid path argument".to_string()))?;
        let mut at = oid;
        let mut found = None;
        for (step_index, step_role) in path.iter().enumerate() {
            let Some(member) = self.members(at).into_iter().find(|member| Some(member.role.as_str()) == step_role.as_str()) else { break };
            if step_index + 1 == path.len() {
                found = Some(self.member_descriptor(member));
            }
            at = member.oid;
        }
        success(json!(found.into_iter().collect::<Vec<_>>()))
    }

    /// NcBlock FindMembersByRole (2m3).
    pub(crate) fn find_members_by_role(&self, oid: u32, arguments: &Value) -> Answer {
        let role = arguments.get("role").and_then(Value::as_str).filter(|role| !role.is_empty()).ok_or((st::INVALID, "invalid role argument".to_string()))?;
        let case_sensitive = flag_argument(arguments, "caseSensitive");
        let whole = flag_argument(arguments, "matchWholeString");
        let want = if case_sensitive { role.to_string() } else { role.to_lowercase() };
        success(json!(self.find(oid, flag_argument(arguments, "recurse"), &|member| {
            let member_role = if case_sensitive { member.role.clone() } else { member.role.to_lowercase() };
            if whole { member_role == want } else { member_role.contains(&want) }
        })))
    }

    /// NcBlock FindMembersByClassId (2m4).
    pub(crate) fn find_members_by_class_id(&self, oid: u32, arguments: &Value) -> Answer {
        let class_id = arguments.get("classId").map(ids).filter(|class_id| !class_id.is_empty()).ok_or((st::INVALID, "invalid classId argument".to_string()))?;
        let derived = flag_argument(arguments, "includeDerived");
        success(json!(self.find(oid, flag_argument(arguments, "recurse"), &|member| if derived { member.class_id.starts_with(&class_id) } else { member.class_id == class_id })))
    }

    /// WbsApiEndpoint Post (3m1): sends the body to the endpoint's path, and keeps what it answered (3p4).
    pub(crate) fn post_to_endpoint(&mut self, object: &Obj, path: &str, takes_post: bool, arguments: &Value, host: &dyn Host) -> Answer {
        if !takes_post {
            return Err((st::INVALID, format!("{path} takes no POST")));
        }
        require_control(object, host)?;
        // JSON (JavaScript Object Notation) text (the parameter's type), or a JSON value as it is.
        let body = match arguments.get("body") {
            Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
            Some(value) if !value.is_null() => value.clone(),
            _ => json!({}),
        };
        let result = match host.post(path, &body) {
            Some(Ok(value)) => value,
            Some(Err(error)) => return Err((st::DEVICE_ERROR, error)),
            None => return Err((st::DEVICE_ERROR, format!("{path} has no POST"))),
        };
        let text = json!(result.to_string());
        if let Some(endpoint_object) = self.objs.get_mut(&object.oid) {
            endpoint_object.last_result = result;
        }
        Ok((json!({"status": st::OK, "value": text}), vec![(object.oid, (3, 4), text)]))
    }
}
