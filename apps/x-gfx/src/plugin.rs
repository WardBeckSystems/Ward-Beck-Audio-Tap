// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the GRAPHICS bucket for the Tap host: the routes, the three devices and the parameters (each control
//! of the X770, X771 and X772 one IS-12 property, IS-07 tally, LOGIC block and API card line).
//!
//! Why a separate file: the connection to the host is one job, apart from the bucket (lib.rs). The host calls `plug`.

use wbs_plugin::params::Param;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};

/// The clock / timer graphic page. Why: the X771's browser source loads it from the Tap.
const CLOCK_HTML: &str = include_str!("../pages/clock.html");
/// The prompter page. Why: the X772's browser source loads it from the Tap.
const PROMPTER_HTML: &str = include_str!("../pages/prompter.html");

/// The GRAPHICS plugin. Why: the host finds the routes, the devices and the start through the `Plugin` trait.
struct GfxPlugin;

impl Plugin for GfxPlugin {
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
            p if p.starts_with("/api/gfx/page/") => match &p["/api/gfx/page/".len()..] {
                "clock" => Some(Ok(Reply::Html(CLOCK_HTML))),
                "prompter" => Some(Ok(Reply::Html(PROMPTER_HTML))),
                _ => Some(Ok(Reply::Empty(404))),
            },
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/gfx").then(|| loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v)))
    }
}

/// Registers the plugin and its parameters with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&GfxPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives every control of the three modules as a parameter. Why: IS-12, IS-07, the API card and LOGIC drive them.
pub fn params() -> Vec<Param> {
    use crate::model::{FACES, LAYERS, SPEED_MAX, STYLES, ZONES};
    const M: &str = "gfx";
    const P: &str = "/api/gfx";
    let act = |path: &str, label: &str, body: &str| Param::action(M, path, label).write(P, body);
    vec![
        // X770 CG
        Param::number(M, "gfx/cg/layer", "X770 CG · LAYER", 1.0, LAYERS as f64, "", 1.0).read(P, "/cg/layer").write(P, r#"{"cg": {"layer": $v}}"#),
        Param::text(M, "gfx/cg/template", "X770 CG · TEMPLATE").read(P, "/cg/template").write(P, r#"{"cg": {"template": $v}}"#),
        Param::text(M, "gfx/cg/field", "X770 CG · FIELD").read(P, "/cg/field").write(P, r#"{"cg": {"field": $v}}"#),
        Param::text(M, "gfx/cg/value", "X770 CG · FIELD TEXT").read(P, "/cg/value").write(P, r#"{"cg": {"value": $v}}"#),
        act("gfx/cg/take", "X770 CG · TAKE", r#"{"cg": {"take": true}}"#).on_air(),
        act("gfx/cg/next", "X770 CG · NEXT", r#"{"cg": {"next": true}}"#).on_air(),
        act("gfx/cg/clear", "X770 CG · CLEAR", r#"{"cg": {"clear": true}}"#).on_air(),
        Param::boolean(M, "gfx/cg/on_air", "X770 CG · ON AIR").read(P, "/cg/on_air"),
        // X771 CLOCK / TIMER GFX
        Param::options(M, "gfx/clock/face", "X771 CLOCK GFX · FACE", FACES).read(P, "/clock/face").write(P, r#"{"clock": {"face": $v}}"#),
        Param::options(M, "gfx/clock/zone", "X771 CLOCK GFX · ZONE", ZONES).read(P, "/clock/zone").write(P, r#"{"clock": {"zone": $v}}"#),
        Param::options(M, "gfx/clock/style", "X771 CLOCK GFX · STYLE", STYLES).read(P, "/clock/style").write(P, r#"{"clock": {"style": $v}}"#),
        act("gfx/clock/page", "X771 CLOCK GFX · PAGE", r#"{"clock": {"page": true}}"#).on_air(),
        Param::boolean(M, "gfx/clock/shows_page", "X771 CLOCK GFX · PAGE LAMP").read(P, "/clock/shows_page"),
        // X772 PROMPTER
        Param::number(M, "gfx/prompter/speed", "X772 PROMPTER · SPEED", 0.0, SPEED_MAX, "px/s", 5.0).read(P, "/prompter/speed").write(P, r#"{"prompter": {"speed": $v}}"#),
        Param::number(M, "gfx/prompter/size", "X772 PROMPTER · SIZE", 24.0, 120.0, "px", 1.0).read(P, "/prompter/size").write(P, r#"{"prompter": {"size": $v}}"#),
        Param::boolean(M, "gfx/prompter/playing", "X772 PROMPTER · PLAY").read(P, "/prompter/playing").write(P, r#"{"prompter": {"play": $v}}"#),
        Param::boolean(M, "gfx/prompter/mirror", "X772 PROMPTER · MIRROR").read(P, "/prompter/mirror").write(P, r#"{"prompter": {"mirror": $v}}"#),
        Param::boolean(M, "gfx/prompter/uppercase", "X772 PROMPTER · UPPERCASE").read(P, "/prompter/uppercase").write(P, r#"{"prompter": {"uppercase": $v}}"#),
        Param::text(M, "gfx/prompter/script", "X772 PROMPTER · SCRIPT").read(P, "/prompter/script").write(P, r#"{"prompter": {"script": $v}}"#),
        act("gfx/prompter/home", "X772 PROMPTER · HOME", r#"{"prompter": {"home": true}}"#),
        act("gfx/prompter/page", "X772 PROMPTER · PAGE", r#"{"prompter": {"page": true}}"#).on_air(),
        Param::number(M, "gfx/prompter/line", "X772 PROMPTER · LINE", 0.0, 1e6, "", 1.0).read(P, "/prompter/line"),
    ]
}

#[cfg(test)]
mod tests {
    use wbs_plugin::Plugin;

    /// Checks that each parameter's read pointer finds a value in GET.
    #[test]
    fn every_parameter_reads_a_value() {
        let st = crate::status();
        for p in super::params() {
            if let Some((_, ptr)) = p.get.as_ref() {
                assert!(st.pointer(ptr).is_some(), "{} reads nothing at {ptr}", p.path);
            }
        }
    }

    /// Checks each write template makes a body that the API takes (actions and settings), with no browser source.
    #[test]
    fn every_template_is_a_body() {
        use serde_json::json;
        for p in super::params() {
            let v = match &p.kind {
                wbs_plugin::params::Kind::Enum(o) => json!(o[0]),
                wbs_plugin::params::Kind::Number { min, .. } => json!(min),
                wbs_plugin::params::Kind::Bool => json!(false),
                _ => json!("X"),
            };
            if p.set.is_some() {
                let (path, body) = p.body(&v).unwrap_or_else(|e| panic!("{}: {e}", p.path));
                assert_eq!(path, "/api/gfx");
                assert!(body.is_object(), "{}", p.path);
            }
        }
    }

    /// Checks the routes: the state, the script, both pages, and nothing else.
    #[test]
    fn routes_answer() {
        let pl = super::GfxPlugin;
        assert!(matches!(pl.get("/api/gfx", ""), Some(Ok(_))));
        assert!(matches!(pl.get("/api/gfx/script", ""), Some(Ok(_))));
        assert!(matches!(pl.get("/api/gfx/page/clock", ""), Some(Ok(wbs_plugin::Reply::Html(h))) if h.contains("WBS CLOCK GFX")));
        assert!(matches!(pl.get("/api/gfx/page/prompter", ""), Some(Ok(wbs_plugin::Reply::Html(h))) if h.contains("WBS PROMPTER")));
        assert!(matches!(pl.get("/api/gfx/page/x", ""), Some(Ok(wbs_plugin::Reply::Empty(404)))));
        assert!(pl.get("/api/other", "").is_none());
        let ids: Vec<String> = pl.devices().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["cg", "clock", "prompter"]);
    }
}
