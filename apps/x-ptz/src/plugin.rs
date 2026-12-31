// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the PTZ (Pan-Tilt-Zoom) engine for the Tap host: the routes, the devices and the IS-12 parameters.
//!
//! Why a separate file: the connection to the host is one job, apart from the engine. The host calls `plug`.

use crate::{api, engine::Engine};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use wbs_plugin::reply::{json_error, loads_object};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The IS-12 parameter slots declared at plug time: cameras 1 … 8 (the CAMERA SELECT module's eight keys, #189).
/// A camera numbered past them gets its own parameters when it comes (`declare_cameras`, #188).
pub const PARAMETER_SLOTS: u32 = 8;

/// The highest camera number whose parameters are declared. Why: `declare_cameras` declares only the new ones.
static DECLARED: AtomicU32 = AtomicU32::new(PARAMETER_SLOTS);

/// The Tap's engine, made at first use with its settings beside the Tap log (ptz.json).
pub fn engine() -> &'static Arc<Engine> {
    static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Engine::new(Some(wbs_log::log_path().with_file_name("ptz.json"))))
}

/// The PTZ plugin.
struct PtzPlugin;

impl Plugin for PtzPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "ptz"
    }
    fn start(&self) {
        let engine = engine();
        declare_cameras(engine);
        crate::dmx::start(engine.clone());
        // FreeD read-back is an install choice: WBS_PTZ_FREED=0.0.0.0:40000 (or POST /api/ptz {"freed": …})
        if let Ok(address) = std::env::var("WBS_PTZ_FREED") {
            if let Err(error) = engine.start_freed(&address) {
                engine.event(error);
            }
        }
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        devices(engine())
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/ptz" => {
                // ?watch=1: a face shows, so the heads are read back (lazy off screen); a controller's poll is not
                if wbs_plugin::reply::query_value(query, "watch").as_deref() == Some("1") {
                    engine().watch();
                }
                Some(Ok(json_reply(&api::status(engine()))))
            }
            "/api/ptz/cameras" => Some(Ok(json_reply(&api::cameras(engine())))),
            "/api/ptz/nmos" => Some(Ok(json_reply(&crate::nmos::list(engine(), &is04)))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path != "/api/ptz" && !path.starts_with("/api/ptz/") {
            return None;
        }
        let body = match loads_object(body) {
            Ok(body) => body,
            Err(error) => return Some(Ok(json_error(400, &error))),
        };
        let reply = if path == "/api/ptz" && body.contains_key("add_sender") {
            // the IS-04 list's key (nmos.rs): the reply is the bucket with what was added or linked
            Some(crate::nmos::add_sender(engine(), &body, &is04).map(|extra| {
                let mut status = api::status(engine());
                if let (serde_json::Value::Object(object), serde_json::Value::Object(added)) = (&mut status, extra) {
                    object.extend(added);
                }
                status
            }))
        } else {
            api::post(engine(), path, &body)
        };
        // an add, a scan or an NMOS (Networked Media Open Specifications) sender can bring a camera past the declared slots
        if path == "/api/ptz" {
            declare_cameras(engine());
            if let Some(Ok(status)) = &reply {
                share_models(engine(), &body, status);
            }
        }
        reply.map(|reply| Ok(match reply {
            Ok(status) => json_reply(&status),
            Err(error) => json_error(400, &error),
        }))
    }
}

/// Settles the model of each camera this POST added, moved or named with the CCU (Camera Control Unit), see model_share.rs.
fn share_models(engine: &Engine, body: &serde_json::Map<String, serde_json::Value>, status: &serde_json::Value) {
    let added = status["added"].as_u64().into_iter().chain(status["added"].as_array().into_iter().flatten().filter_map(|number| number.as_u64()));
    let added_is_named = body.get("add").is_some_and(|add| add["model"].is_string());
    for number in added {
        crate::model_share::settle(engine, number as u32, added_is_named);
    }
    if let Some(number) = body.get("camera").and_then(|value| value.as_u64()) {
        if body.contains_key("model") || body.contains_key("address") {
            crate::model_share::settle(engine, number as u32, body.contains_key("model"));
        }
    }
}

/// Gives the IS-04 rack's answer to a query of GET /api/is04 (Null when no rack answers). Why: the NMOS sender list
/// (nmos.rs) comes from the rack through the plugin API (Application Programming Interface), never its crate.
fn is04(query: &str) -> serde_json::Value {
    match wbs_plugin::route_get("/api/is04", query) {
        Some(Ok(wbs_plugin::Reply::Json(_, bytes))) => serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        _ => serde_json::Value::Null,
    }
}

/// Each camera as a device. PTZ reads and writes no flow (the camera's picture comes through the GATEWAYS bucket), so
/// `reads` and `writes` are empty; the camera's flow, when known, is in `extra`.
pub fn devices(engine: &Engine) -> Vec<wbs_plugin::Device> {
    engine.cameras()
        .iter()
        .map(|camera| {
            let (configuration, live) = (camera.configuration(), camera.live());
            wbs_plugin::Device {
                id: format!("cam-{}", configuration.number),
                label: configuration.name.clone(),
                kind: "ptz-camera".into(),
                on: live.online,
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/ptz/{}/move", configuration.number), format!("/api/ptz/{}/preset", configuration.number), format!("/api/ptz/{}/look_at", configuration.number)],
                extra: serde_json::json!({"protocol": configuration.protocol.name(), "address": configuration.address, "flow_id": configuration.flow_id, "error": live.error}),
            }
        })
        .collect()
}

/// Registers the plugin and its parameters with the host.
pub fn plug() {
    wbs_plugin::register(&PtzPlugin);
    wbs_plugin::params::declare(parameters());
}

/// Declares the IS-12 parameters of every camera numbered past the ones declared so far (none below `PARAM_SLOTS`).
///
/// Why: #188 ("cameras past 8 have no IS-12 parameters"). The registry's list only grows (`wbs_plugin::params`), and a
/// late declaration reaches IS-12, IS-07 and the API card like an early one (`declared_from`). A removed camera keeps
/// its parameters; they read nothing until a camera takes the number again.
pub fn declare_cameras(engine: &Engine) {
    let top = engine.cameras().iter().map(|camera| camera.configuration().number).max().unwrap_or(0);
    let from = DECLARED.fetch_max(top, Ordering::AcqRel);
    if top > from {
        wbs_plugin::params::declare(((from + 1)..=top).flat_map(camera_parameters).collect());
    }
}

/// The IS-12 parameters: the bucket's (camera, FLY, PATH) and, for cameras 1 … 8, `pan tilt zoom focus iris ped dolly`
/// `rate preset autoiris autofocus` (#188); cameras past 8 get theirs from `declare_cameras`. Why: IS-07, IS-12, the
/// API card and LOGIC drive the bucket through these.
pub fn parameters() -> Vec<wbs_plugin::params::Parameter> {
    use crate::engine::FLY_MAXIMUM_SECONDS;
    use wbs_plugin::params::Parameter;
    let mut parameters = vec![
        Parameter::number("ptz", "ptz/camera", "PTZ · CAMERA", 1.0, 64.0, "", 1.0).read("/api/ptz", "/selected").write("/api/ptz", r#"{"select": $v}"#),
        Parameter::number("ptz", "ptz/fly", "PTZ PRESETS · FLY", 0.0, FLY_MAXIMUM_SECONDS, "s", 0.1).read("/api/ptz", "/fly_s").write("/api/ptz", r#"{"fly_s": $v}"#),
        Parameter::boolean("ptz", "ptz/path", "PTZ PRESETS · PATH").read("/api/ptz", "/path_on").write("/api/ptz", r#"{"path": $v}"#),
        Parameter::boolean("ptz", "ptz/dmx", "PTZ PED / DOLLY · DMX").read("/api/ptz", "/dmx_on").write("/api/ptz", r#"{"dmx": {"enabled": $v}}"#),
    ];
    for number in 1..=PARAMETER_SLOTS {
        parameters.extend(camera_parameters(number));
    }
    parameters
}

/// The eleven IS-12 parameters of camera `number`. Why: the slots of `parameters` and the late ones of `declare_cameras`.
pub fn camera_parameters(number: u32) -> Vec<wbs_plugin::params::Parameter> {
    use crate::engine::{PAN_RANGE, RATE_MAXIMUM, RATE_MINIMUM, TILT_RANGE};
    use crate::visca::{APERTURE_OPEN, APERTURE_SHUT};
    use wbs_plugin::params::Parameter;
    let mut parameters = Vec::new();
    let pointer = |key: &str| format!("/cameras/{number}/{key}");
    let move_route = format!("/api/ptz/{number}/move");
    let label = |key: &str| format!("PTZ CAM {number} · {key}");
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/pan"), label("PAN"), -PAN_RANGE, PAN_RANGE, "°", 0.1).read("/api/ptz", pointer("pan")).write(&move_route, r#"{"pan": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/tilt"), label("TILT"), -TILT_RANGE, TILT_RANGE, "°", 0.1).read("/api/ptz", pointer("tilt")).write(&move_route, r#"{"tilt": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/zoom"), label("ZOOM"), 0.0, 100.0, "%", 0.1).read("/api/ptz", pointer("zoom")).write(&move_route, r#"{"zoom": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/focus"), label("FOCUS"), 0.0, 100.0, "%", 0.1).read("/api/ptz", pointer("focus")).write(&move_route, r#"{"focus": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/iris"), label("IRIS"), APERTURE_OPEN, APERTURE_SHUT, "f", 0.1).read("/api/ptz", pointer("iris")).write(&move_route, r#"{"iris": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/ped"), label("PED"), -1.0, 1.0, "", 0.01).read("/api/ptz", pointer("ped")).write(&move_route, r#"{"ped": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/dolly"), label("DOLLY"), -1.0, 1.0, "", 0.01).read("/api/ptz", pointer("dolly")).write(&move_route, r#"{"dolly": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/rate"), label("RATE"), RATE_MINIMUM, RATE_MAXIMUM, "×", 0.1).read("/api/ptz", pointer("rate")).write(&move_route, r#"{"rate": $v}"#));
    parameters.push(Parameter::number("ptz", format!("ptz/{number}/preset"), label("PRESET"), 1.0, crate::engine::PRESETS as f64, "", 1.0).read("/api/ptz", pointer("going_to")).write(&format!("/api/ptz/{number}/preset"), r#"{"recall": $v}"#));
    parameters.push(Parameter::boolean("ptz", format!("ptz/{number}/autoiris"), label("AUTO IRIS")).read("/api/ptz", pointer("autoiris")).write(&move_route, r#"{"autoiris": $v}"#));
    parameters.push(Parameter::boolean("ptz", format!("ptz/{number}/autofocus"), label("AF")).read("/api/ptz", pointer("autofocus")).write(&move_route, r#"{"autofocus": $v}"#));
    parameters
}
