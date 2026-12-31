// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the GRAPHICS bucket for the Tap host: the routes, the three devices and the parameters (each control
//! of the X770, X771 and X772 one IS-12 property, IS-07 tally, LOGIC block and API (Application Programming Interface) card line).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::params::Parameter;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

/// The clock / timer graphic page. Why: the X771's browser source loads it from the Tap.
const CLOCK_HTML: &str = include_str!("../pages/clock.html");
/// The prompter page. Why: the X772's browser source loads it from the Tap.
const PROMPTER_HTML: &str = include_str!("../pages/prompter.html");

/// The GRAPHICS plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct GraphicsPlugin;

impl Plugin for GraphicsPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "gfx"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/gfx" => Some(Ok(json_reply(&crate::status()))),
            "/api/gfx/script" => Some(Ok(json_reply(&crate::script()))),
            // the graphic pages: a prefix, so the IS-12 catalogue does not list them as values
            path_value if path_value.starts_with("/api/gfx/page/") => match &path_value["/api/gfx/page/".len()..] {
                "clock" => Some(Ok(Reply::Html(CLOCK_HTML))),
                "prompter" => Some(Ok(Reply::Html(PROMPTER_HTML))),
                _ => Some(Ok(Reply::Empty(404))),
            },
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/gfx").then(|| loads_object(body).and_then(|fields| crate::post(&fields)).map(|answer| json_reply(&answer)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&GraphicsPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the three modules as a parameter. Why: IS-12, IS-07, the API card and LOGIC drive them.
pub fn params() -> Vec<Parameter> {
    use crate::model::{FACES, LAYERS, SPEED_MAXIMUM, STYLES, ZONES};
    const MODULE: &str = "gfx";
    const API_PATH: &str = "/api/gfx";
    let act = |path: &str, label: &str, body: &str| Parameter::action(MODULE, path, label).write(API_PATH, body);
    vec![
        // X770 CG
        Parameter::number(MODULE, "gfx/cg/layer", "X770 CG · LAYER", 1.0, LAYERS as f64, "", 1.0).read(API_PATH, "/cg/layer").write(API_PATH, r#"{"cg": {"layer": $v}}"#),
        Parameter::text(MODULE, "gfx/cg/template", "X770 CG · TEMPLATE").read(API_PATH, "/cg/template").write(API_PATH, r#"{"cg": {"template": $v}}"#),
        Parameter::text(MODULE, "gfx/cg/field", "X770 CG · FIELD").read(API_PATH, "/cg/field").write(API_PATH, r#"{"cg": {"field": $v}}"#),
        Parameter::text(MODULE, "gfx/cg/value", "X770 CG · FIELD TEXT").read(API_PATH, "/cg/value").write(API_PATH, r#"{"cg": {"value": $v}}"#),
        act("gfx/cg/take", "X770 CG · TAKE", r#"{"cg": {"take": true}}"#).on_air(),
        act("gfx/cg/next", "X770 CG · NEXT", r#"{"cg": {"next": true}}"#).on_air(),
        act("gfx/cg/clear", "X770 CG · CLEAR", r#"{"cg": {"clear": true}}"#).on_air(),
        Parameter::boolean(MODULE, "gfx/cg/on_air", "X770 CG · ON AIR").read(API_PATH, "/cg/on_air"),
        // X771 CLOCK / TIMER GRAPHICS
        Parameter::options(MODULE, "gfx/clock/face", "X771 CLOCK GFX · FACE", FACES).read(API_PATH, "/clock/face").write(API_PATH, r#"{"clock": {"face": $v}}"#),
        Parameter::options(MODULE, "gfx/clock/zone", "X771 CLOCK GFX · ZONE", ZONES).read(API_PATH, "/clock/zone").write(API_PATH, r#"{"clock": {"zone": $v}}"#),
        Parameter::options(MODULE, "gfx/clock/style", "X771 CLOCK GFX · STYLE", STYLES).read(API_PATH, "/clock/style").write(API_PATH, r#"{"clock": {"style": $v}}"#),
        act("gfx/clock/page", "X771 CLOCK GFX · PAGE", r#"{"clock": {"page": true}}"#).on_air(),
        Parameter::boolean(MODULE, "gfx/clock/shows_page", "X771 CLOCK GFX · PAGE LAMP").read(API_PATH, "/clock/shows_page"),
        // X772 PROMPTER
        Parameter::number(MODULE, "gfx/prompter/speed", "X772 PROMPTER · SPEED", 0.0, SPEED_MAXIMUM, "px/s", 5.0).read(API_PATH, "/prompter/speed").write(API_PATH, r#"{"prompter": {"speed": $v}}"#),
        Parameter::number(MODULE, "gfx/prompter/size", "X772 PROMPTER · SIZE", 24.0, 120.0, "px", 1.0).read(API_PATH, "/prompter/size").write(API_PATH, r#"{"prompter": {"size": $v}}"#),
        Parameter::boolean(MODULE, "gfx/prompter/playing", "X772 PROMPTER · PLAY").read(API_PATH, "/prompter/playing").write(API_PATH, r#"{"prompter": {"play": $v}}"#),
        Parameter::boolean(MODULE, "gfx/prompter/mirror", "X772 PROMPTER · MIRROR").read(API_PATH, "/prompter/mirror").write(API_PATH, r#"{"prompter": {"mirror": $v}}"#),
        Parameter::boolean(MODULE, "gfx/prompter/uppercase", "X772 PROMPTER · UPPERCASE").read(API_PATH, "/prompter/uppercase").write(API_PATH, r#"{"prompter": {"uppercase": $v}}"#),
        Parameter::text(MODULE, "gfx/prompter/script", "X772 PROMPTER · SCRIPT").read(API_PATH, "/prompter/script").write(API_PATH, r#"{"prompter": {"script": $v}}"#),
        act("gfx/prompter/home", "X772 PROMPTER · HOME", r#"{"prompter": {"home": true}}"#),
        act("gfx/prompter/page", "X772 PROMPTER · PAGE", r#"{"prompter": {"page": true}}"#).on_air(),
        Parameter::number(MODULE, "gfx/prompter/line", "X772 PROMPTER · LINE", 0.0, 1e6, "", 1.0).read(API_PATH, "/prompter/line"),
    ]
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that each parameter's read pointer finds a value in GET.
    #[test]
    fn every_parameter_reads_a_value() {
        let state = crate::status();
        for parameter in super::params() {
            if let Some((_, pointer)) = parameter.get.as_ref() {
                assert!(state.pointer(pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            }
        }
    }

    /// Checks each write template makes a body that the API takes (actions and settings), with no browser source.
    #[test]
    fn every_template_is_a_body() {
        use serde_json::json;
        for parameter in super::params() {
            let sample = match &parameter.kind {
                wbs_plugin::params::Kind::Enum(options) => json!(options[0]),
                wbs_plugin::params::Kind::Number { min, .. } => json!(min),
                wbs_plugin::params::Kind::Bool => json!(false),
                _ => json!("X"),
            };
            if parameter.set.is_some() {
                let (path, body) = parameter.body(&sample).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
                assert_eq!(path, "/api/gfx");
                assert!(body.is_object(), "{}", parameter.path);
            }
        }
    }

    /// Checks the routes: the state, the script, both pages, and nothing else.
    #[test]
    fn routes_answer() {
        let plugin = super::GraphicsPlugin;
        assert!(matches!(plugin.get("/api/gfx", ""), Some(Ok(_))));
        assert!(matches!(plugin.get("/api/gfx/script", ""), Some(Ok(_))));
        assert!(matches!(plugin.get("/api/gfx/page/clock", ""), Some(Ok(wbs_plugin::Reply::Html(html))) if html.contains("WBS CLOCK GFX")));
        assert!(matches!(plugin.get("/api/gfx/page/prompter", ""), Some(Ok(wbs_plugin::Reply::Html(html))) if html.contains("WBS PROMPTER")));
        assert!(matches!(plugin.get("/api/gfx/page/x", ""), Some(Ok(wbs_plugin::Reply::Empty(404)))));
        assert!(plugin.get("/api/other", "").is_none());
        let ids: Vec<String> = plugin.devices().into_iter().map(|device| device.id).collect();
        assert_eq!(ids, ["cg", "clock", "prompter"]);
    }
}
