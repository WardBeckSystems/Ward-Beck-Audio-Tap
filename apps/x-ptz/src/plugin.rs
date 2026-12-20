// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the PTZ engine for the Tap host: the routes, the devices and the IS-12 parameters.
//!
//! Why a separate file: the connection to the host is one job, apart from the engine. The host calls `plug`.

use crate::{api, engine::Engine};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use wbs_plugin::reply::{json_error, loads_obj};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The IS-12 parameter slots declared at plug time: cameras 1 … 8 (the CAMERA SELECT module's eight keys, #189).
/// A camera numbered past them gets its own parameters when it comes (`declare_cameras`, #188).
pub const PARAM_SLOTS: u32 = 8;

/// The highest camera number whose parameters are declared. Why: `declare_cameras` declares only the new ones.
static DECLARED: AtomicU32 = AtomicU32::new(PARAM_SLOTS);

/// The Tap's engine, made at first use with its settings beside the Tap log (ptz.json).
pub fn engine() -> &'static Arc<Engine> {
    static E: OnceLock<Arc<Engine>> = OnceLock::new();
    E.get_or_init(|| Engine::new(Some(wbs_log::log_path().with_file_name("ptz.json"))))
}

/// The PTZ plugin.
struct PtzPlugin;

impl Plugin for PtzPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "ptz"
    }
    fn start(&self) {
        let e = engine();
        declare_cameras(e);
        // FreeD read-back is an install choice: WBS_PTZ_FREED=0.0.0.0:40000 (or POST /api/ptz {"freed": …})
        if let Ok(b) = std::env::var("WBS_PTZ_FREED") {
            if let Err(err) = e.start_freed(&b) {
                e.event(err);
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
                if wbs_plugin::reply::qs_first(query, "watch").as_deref() == Some("1") {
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
        let d = match loads_obj(body) {
            Ok(d) => d,
            Err(e) => return Some(Ok(json_error(400, &e))),
        };
        let r = if path == "/api/ptz" && d.contains_key("add_sender") {
            // the IS-04 list's key (nmos.rs): the reply is the bucket with what was added or linked
            Some(crate::nmos::add_sender(engine(), &d, &is04).map(|extra| {
                let mut v = api::status(engine());
                if let (serde_json::Value::Object(o), serde_json::Value::Object(x)) = (&mut v, extra) {
                    o.extend(x);
                }
                v
            }))
        } else {
            api::post(engine(), path, &d)
        };
        // an add, a scan or an NMOS sender can bring a camera past the declared slots
        if path == "/api/ptz" {
            declare_cameras(engine());
        }
        r.map(|r| Ok(match r {
            Ok(v) => json_reply(&v),
            Err(e) => json_error(400, &e),
        }))
    }
}

/// Gives the IS-04 rack's answer to a query of GET /api/is04 (Null when no rack answers). Why: the NMOS sender list
/// (nmos.rs) comes from the rack through the plugin API, never its crate.
fn is04(query: &str) -> serde_json::Value {
    match wbs_plugin::route_get("/api/is04", query) {
        Some(Ok(wbs_plugin::Reply::Json(_, b))) => serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null),
        _ => serde_json::Value::Null,
    }
}

/// Each camera as a device. PTZ reads and writes no flow (the camera's picture comes through the GATEWAYS bucket), so
/// `reads` and `writes` are empty; the camera's flow, when known, is in `extra`.
pub fn devices(e: &Engine) -> Vec<wbs_plugin::Device> {
    e.cameras()
        .iter()
        .map(|c| {
            let (cf, l) = (c.conf(), c.live());
            wbs_plugin::Device {
                id: format!("cam-{}", cf.number),
                label: cf.name.clone(),
                kind: "ptz-camera".into(),
                on: l.online,
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/ptz/{}/move", cf.number), format!("/api/ptz/{}/preset", cf.number), format!("/api/ptz/{}/look_at", cf.number)],
                extra: serde_json::json!({"protocol": cf.proto.name(), "address": cf.address, "flow_id": cf.flow_id, "error": l.error}),
            }
        })
        .collect()
}

/// Registers the plugin and its parameters with the host.
pub fn plug() {
    wbs_plugin::register(&PtzPlugin);
    wbs_plugin::params::declare(params());
}

/// Declares the IS-12 parameters of every camera numbered past the ones declared so far (none below `PARAM_SLOTS`).
///
/// Why: #188 ("cameras past 8 have no IS-12 parameters"). The registry's list only grows (wbs_plugin::params), and a
/// late declaration reaches IS-12, IS-07 and the API card like an early one (`declared_from`). A removed camera keeps
/// its parameters; they read nothing until a camera takes the number again.
pub fn declare_cameras(e: &Engine) {
    let top = e.cameras().iter().map(|c| c.conf().number).max().unwrap_or(0);
    let from = DECLARED.fetch_max(top, Ordering::AcqRel);
    if top > from {
        wbs_plugin::params::declare(((from + 1)..=top).flat_map(camera_params).collect());
    }
}

/// The IS-12 parameters: the bucket's (camera, FLY, PATH) and, for cameras 1 … 8, `pan tilt zoom focus iris ped dolly
/// rate preset autoiris autofocus` (#188); cameras past 8 get theirs from `declare_cameras`. Why: IS-07, IS-12, the
/// API card and LOGIC drive the bucket through these.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use crate::engine::FLY_MAXIMUM_SECONDS;
    use wbs_plugin::params::Param;
    let mut v = vec![
        Param::number("ptz", "ptz/camera", "PTZ · CAMERA", 1.0, 64.0, "", 1.0).read("/api/ptz", "/selected").write("/api/ptz", r#"{"select": $v}"#),
        Param::number("ptz", "ptz/fly", "PTZ PRESETS · FLY", 0.0, FLY_MAXIMUM_SECONDS, "s", 0.1).read("/api/ptz", "/fly_s").write("/api/ptz", r#"{"fly_s": $v}"#),
        Param::boolean("ptz", "ptz/path", "PTZ PRESETS · PATH").read("/api/ptz", "/path_on").write("/api/ptz", r#"{"path": $v}"#),
    ];
    for n in 1..=PARAM_SLOTS {
        v.extend(camera_params(n));
    }
    v
}

/// The eleven IS-12 parameters of camera `n`. Why: the slots of `params` and the late ones of `declare_cameras`.
pub fn camera_params(n: u32) -> Vec<wbs_plugin::params::Param> {
    use crate::engine::{PAN_RANGE, RATE_MAXIMUM, RATE_MINIMUM, TILT_RANGE};
    use crate::visca::{F_OPEN, F_SHUT};
    use wbs_plugin::params::Param;
    let mut v = Vec::new();
    let at = |k: &str| format!("/cameras/{n}/{k}");
    let mv = format!("/api/ptz/{n}/move");
    let label = |k: &str| format!("PTZ CAM {n} · {k}");
    v.push(Param::number("ptz", format!("ptz/{n}/pan"), label("PAN"), -PAN_RANGE, PAN_RANGE, "°", 0.1).read("/api/ptz", at("pan")).write(&mv, r#"{"pan": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/tilt"), label("TILT"), -TILT_RANGE, TILT_RANGE, "°", 0.1).read("/api/ptz", at("tilt")).write(&mv, r#"{"tilt": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/zoom"), label("ZOOM"), 0.0, 100.0, "%", 0.1).read("/api/ptz", at("zoom")).write(&mv, r#"{"zoom": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/focus"), label("FOCUS"), 0.0, 100.0, "%", 0.1).read("/api/ptz", at("focus")).write(&mv, r#"{"focus": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/iris"), label("IRIS"), F_OPEN, F_SHUT, "f", 0.1).read("/api/ptz", at("iris")).write(&mv, r#"{"iris": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/ped"), label("PED"), -1.0, 1.0, "", 0.01).read("/api/ptz", at("ped")).write(&mv, r#"{"ped": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/dolly"), label("DOLLY"), -1.0, 1.0, "", 0.01).read("/api/ptz", at("dolly")).write(&mv, r#"{"dolly": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/rate"), label("RATE"), RATE_MINIMUM, RATE_MAXIMUM, "×", 0.1).read("/api/ptz", at("rate")).write(&mv, r#"{"rate": $v}"#));
    v.push(Param::number("ptz", format!("ptz/{n}/preset"), label("PRESET"), 1.0, crate::engine::PRESETS as f64, "", 1.0).read("/api/ptz", at("going_to")).write(&format!("/api/ptz/{n}/preset"), r#"{"recall": $v}"#));
    v.push(Param::boolean("ptz", format!("ptz/{n}/autoiris"), label("AUTO IRIS")).read("/api/ptz", at("autoiris")).write(&mv, r#"{"autoiris": $v}"#));
    v.push(Param::boolean("ptz", format!("ptz/{n}/autofocus"), label("AF")).read("/api/ptz", at("autofocus")).write(&mv, r#"{"autofocus": $v}"#));
    v
}
