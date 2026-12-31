// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the patchbay: it adds /api/status, the source, route and generator controls, Reset All and restart
//! to the host. It gives its buses and sources to the other plugins as a service. At start, it builds the WBS (Ward-Beck Systems) topology,
//! then runs the meter reader and the client watchdog.
//!
//! Why a separate file: the HTTP (HyperText Transfer Protocol) routes and the host contract are apart from the audio work in the other files. The
//! host calls `plug()` (generated plug_all()).

use serde_json::{json, Map, Value};
use wbs_common::state_lock;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, services, Plugin, Reply, RouteResult};

use crate as tap;

/// The patchbay plugin. Why: the host and the services take a type that implements their traits.
struct Patchbay;

/// Gives GET /api/status: the whole daemon in one report (the other plugins through their services). With `only`
/// (`?fields=sources,selected_source`), only those keys are made and sent.
///
/// Why: the TAP page reads the state of the Tap with one poll. The whole report is about 800 kilobytes, so a reader that needs
/// two keys asks for them alone (XTM (Ward-Beck XTM console) issue 42); a key that is not asked for is not made either.
fn status_payload(only: Option<&[String]>) -> Value {
    let want = |key: &str| only.is_none_or(|keys| keys.iter().any(|candidate| candidate == key));
    let pipeline_data = if want("pipeline") { without_flow_lists(tap::get_cached_pipeline(), &["layers", "layer3_shared_memory_mxl", "telemetry"]) } else { Value::Null };
    let _state = state_lock();
    let mut map = Map::new();
    let mut put = |key: &str, value: &dyn Fn() -> Value| {
        if want(key) {
            map.insert(key.into(), value());
        }
    };
    put("physical_sink", &|| json!(tap::physical_sink()));
    put("selected_source", &|| json!(tap::selected_source()));
    put("sources", &|| Value::Array(tap::available_sources()));
    // The number of sources alone: with the NMOS (Networked Media Open Specifications) flows of a big network the list is megabytes (7,116 sources, 2.6 MB
    // on 2026-12-13), and the CBC (Canadian Broadcasting Corporation) check only counts them (XTM issue 42).
    put("source_count", &|| json!(tap::available_sources().len()));
    put("routes", &tap::routes_json);
    put("meters", &tap::meter_levels_json);
    put("source_meters", &tap::source_meters);
    put("test_tone", &tap::test_tone_json);
    put("bit_buddy", &tap::bitbuddy_json);
    put("nmos", &|| {
        let nodes = services::nmos().nodes();
        json!({"count": nodes.len(), "nodes": nodes})
    });
    put("aoip", &|| services::nmos().aoip_or_inspect());
    put("cbc_generator", &|| services::cbc().state());
    put("all_domains", &|| services::mxl().scan_all_domains());
    // Each flow once: in `all_domains` (Tap #80). The MXL (Media eXchange Layer) telemetry and the pipeline's MXL layer carried the same
    // lists two more times (853 kilobytes); GET /api/mxl and /api/pipeline still give them whole.
    put("mxl", &|| without_flow_lists(services::mxl().telemetry(), &[]));
    put("pipeline", &|| pipeline_data.clone());
    put("profile", &wbs_common::profile::summary);
    put("tap_version", &|| json!(env!("CARGO_PKG_VERSION")));
    put("site", &wbs_common::site::json);
    // The page at /tap: "xtm" (the XTM's rack) or "built-in" (Tap #14).
    put("tap_page", &|| json!(wbs_common::tap_page::source()));
    Value::Object(map)
}

/// Gives `v` without the `domains` and `flows` of the object at `path` in it (nothing changes when it is not there).
///
/// Why: GET /api/status lists each MXL flow once, in `all_domains` (Tap #80).
fn without_flow_lists(mut value: Value, path: &[&str]) -> Value {
    let mut at = Some(&mut value);
    for key in path {
        at = at.and_then(|node| node.get_mut(*key));
    }
    if let Some(Value::Object(object)) = at {
        object.remove("domains");
        object.remove("flows");
    }
    value
}

/// Gives GET /api/version: {tap_version, site: {directory, source, xtm_version, xtm_commit, built} | null} (Tap #4). `modules`: the install choice, only on a Tap that carries
/// some of them (Tap #84).
///
/// Why: the XTM compares its build with the site that this Tap carries, without the cost of /api/status.
fn version_payload() -> Value {
    let mut payload = json!({"tap_version": env!("CARGO_PKG_VERSION"), "site": wbs_common::site::json()});
    let choice = wbs_common::modules::current();
    if choice.limited() {
        payload["modules"] = choice.json();
    }
    payload
}

/// Does one of the patchbay's POSTs (see POSTS). An unknown path gives 404.
///
/// Why: the faces set the source, the routes and the generators, and ask for Reset All and restart.
fn post(path: &str, body: &str) -> RouteResult {
    Ok(match path {
        "/api/set_source" => {
            let data = loads_object(body)?;
            let new_source = data.get("source").cloned().unwrap_or(json!(""));
            let _state = state_lock();
            if let Some(name) = new_source.as_str() {
                let valid = tap::available_sources().iter().any(|source| source.get("name").and_then(|name_value| name_value.as_str()) == Some(name));
                if valid {
                    tap::set_selected_source(name);
                    tap::apply_routes();
                }
            }
            Reply::Empty(200)
        }
        "/api/refresh_sources" => {
            let _state = state_lock();
            tap::refresh_sources();
            Reply::Empty(200)
        }
        "/api/toggle" => {
            let data = loads_object(body)?;
            let route = data.get("route").cloned().unwrap_or(Value::Null);
            let _state = state_lock();
            tap::toggle_route(&route);
            Reply::Empty(200)
        }
        "/api/heartbeat" => json_reply(&json!({"idle_limit_s": tap::client_timeout_seconds()})),
        "/api/toggle_test_tone" | "/api/test_tone" => {
            let data = loads_object(body)?;
            let specification = tap::ToneSpecification::from_body(&data)?;
            let restart = data.get("restart");
            // One reference of the four (0 … 3), alone: `{ref, restart: on / off (missing: toggle), listen?, its setting}`.
            if let Some(reference_value) = data.get("ref") {
                let number = reference_value.as_u64().ok_or("ref must be 0 … 3")? as usize;
                let _state = state_lock();
                let on = match restart {
                    Some(Value::Bool(flag)) => *flag,
                    _ => !tap::reference_active(number),
                };
                tap::set_reference_tone(number, on, data.get("listen").and_then(|value| value.as_bool()), Some(specification))?;
                return Ok(json_reply(&tap::test_tone_json()));
            }
            {
                let _state = state_lock();
                match restart {
                    Some(Value::Bool(true)) => tap::start_test_tone(specification.clone())?,
                    Some(Value::Bool(false)) => tap::stop_test_tone(),
                    _ if tap::test_tone_active() => tap::stop_test_tone(),
                    _ => tap::start_test_tone(specification.clone())?,
                }
            }
            json_reply(&tap::test_tone_json())
        }
        "/api/bitbuddy" => {
            let data = loads_object(body)?;
            // The page sends the whole setting. A missing field keeps its last value.
            let mut configuration = tap::bit_buddy_configuration();
            for (key, value) in data.iter() {
                if BIT_BUDDY_FIELDS.contains(&key.as_str()) && is_short_setting(value) {
                    configuration.insert(key.clone(), value.clone());
                }
            }
            {
                let _state = state_lock();
                let start = || tap::start_bit_buddy(configuration.clone());
                match data.get("active") {
                    Some(Value::Bool(false)) => tap::stop_bit_buddy(),
                    Some(Value::Bool(true)) => start()?,
                    _ if tap::bitbuddy_active() => {
                        if data.get("restart").map(wbs_values::is_switched_on).unwrap_or(false) {
                            start()?
                        } else {
                            tap::stop_bit_buddy()
                        }
                    }
                    _ => start()?,
                }
            }
            json_reply(&tap::bitbuddy_json())
        }
        "/api/bitbuddy/file" => {
            let data = loads_object(body)?;
            let reply = tap::set_bit_buddy_file(&data)?;
            // A file source that plays starts again with the new file.
            if tap::bitbuddy_active() && tap::bit_buddy_configuration().get("pattern").and_then(|value| value.as_str()) == Some("file") {
                let _state = state_lock();
                tap::start_bit_buddy(tap::bit_buddy_configuration())?;
            }
            json_reply(&reply)
        }
        "/api/force_speakers" => {
            {
                let _state = state_lock();
                tap::force_speakers();
            }
            json_reply(&json!({"status": "ok", "speaker_split": true, "physical_sink": tap::physical_sink()}))
        }
        "/api/reset_all" => json_reply(&tap::reset_all()),
        "/api/restart" => {
            tap::full_restart();
            Reply::Empty(200)
        }
        _ => Reply::Empty(404),
    })
}

/// The POST paths of the patchbay. Why: `Plugin::post` answers only these paths, and the others go to other plugins.
const POSTS: [&str; 11] = [
    "/api/set_source",
    "/api/refresh_sources",
    "/api/toggle",
    "/api/heartbeat",
    "/api/toggle_test_tone",
    "/api/test_tone",
    "/api/bitbuddy",
    "/api/bitbuddy/file",
    "/api/force_speakers",
    "/api/reset_all",
    "/api/restart",
];

impl Plugin for Patchbay {
    wbs_plugin::endpoints!();
    /// Gives "patchbay". Why: the host lists and finds the plugin by this name.
    fn name(&self) -> &'static str {
        "patchbay"
    }
    /// Gives the patchbay's devices. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Does `--check`: it tests the Bit Buddy's defaults and counts the sources that the sound server lists.
    ///
    /// Why: the self-test asks each plugin if it can work.
    fn check(&self) -> Result<String, String> {
        if crate::bit_buddy_configuration().get("pattern").and_then(|value| value.as_str()) != Some("sweep") {
            return Err("Bit Buddy config invalid".into());
        }
        Ok(format!(
            "Detected audio subsystem ({} available audio sources).\n[WARD BECK TAP] \u{2714} M452S Bit Buddy engine verified.",
            crate::list_sources().len()
        ))
    }

    /// Builds the WBS topology, then starts the meter reader and the client watchdog.
    ///
    /// Why: the host starts each plugin once.
    fn start(&self) {
        println!("[WARD BECK TAP] Initializing virtual buses, multi-source meters, and signal tap point...");
        tap::full_restart();
        wbs_common::spawn_named("patch-meters", tap::meter_reader_loop);
        wbs_common::spawn_named("patch-watchdog", tap::client_watchdog_loop);
        wbs_common::spawn_named("patch-outcards", crate::outcards::worker);
    }

    /// Answers the patchbay's GETs: /api/status, /api/version, /api/bitbuddy and /api/test_tone. Others: None.
    ///
    /// Why: the faces poll the state of the Tap and of the generators.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        Some(Ok(match path {
            "/api/status" => json_reply(&status_payload(wbs_plugin::reply::query_list(query, "fields").as_deref())),
            // Fast (not the whole /api/status): the XTM compares its own build with the site that this Tap carries.
            "/api/version" => json_reply(&version_payload()),
            "/api/soundcards" => json_reply(&crate::outcards::status()),
            "/api/bitbuddy" => {
                let _state = state_lock();
                // The test tone is in the reply too, so one generator poll of a page sees both.
                let mut reply = tap::bitbuddy_json();
                if let Some(object) = reply.as_object_mut() {
                    object.insert("test_tone".into(), tap::test_tone_json());
                }
                json_reply(&reply)
            }
            "/api/test_tone" => json_reply(&tap::test_tone_json()),
            _ => return None,
        }))
    }

    /// Does a POST in POSTS. Others: None. Why: the host asks each plugin in turn.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        POSTS.contains(&path).then(|| post(path, body))
    }
}

/// The patchbay's service for the other plugins. Each method calls the crate function of the same name.
///
/// Why: the other plugins reach the patchbay only through this service, not through the crate.
impl services::Patchbay for Patchbay {
    fn refresh_sources(&self) {
        tap::refresh_sources()
    }
    fn apply_routes(&self) {
        tap::apply_routes()
    }
    fn available_sources(&self) -> Vec<Value> {
        tap::available_sources()
    }
    fn is_virtual_sink(&self, name: &str) -> bool {
        tap::is_virtual_sink(name)
    }
    fn physical_sink(&self) -> String {
        tap::physical_sink()
    }
    fn selected_source(&self) -> String {
        tap::selected_source()
    }
    fn set_selected_source(&self, name: &str) {
        tap::set_selected_source(name)
    }
    fn source_meters(&self) -> Value {
        tap::source_meters()
    }
    fn meter_levels(&self) -> Value {
        tap::meter_levels_json()
    }
    fn abandon_ship(&self) {
        let _state = state_lock();
        tap::abandon_ship()
    }
    fn client_checkin(&self) {
        tap::client_checkin()
    }
}

/// Connects the patchbay to the host: it registers the plugin and gives its service.
///
/// Why: the host's generated plug_all() calls it once at start.
pub fn plug() {
    wbs_plugin::register(&Patchbay);
    services::provide_patchbay(Box::new(Patchbay));
}

/// The fields of the Bit Buddy's setting (bitbuddy.rs `start_bit_buddy`). Why: another field would be kept, and given
/// in each status.
const BIT_BUDDY_FIELDS: [&str; 14] = ["pattern", "level_db", "tone_hz", "ch_b", "ext", "ext_locked", "fault", "sample_rate", "pro_mode", "audio_data", "validity", "sweep_start_hz", "sweep_stop_hz", "sweep_time_s"];

/// Tells if a value can be a setting: a number, a switch, nothing, or a text of at most 256 bytes.
fn is_short_setting(value: &serde_json::Value) -> bool {
    !value.is_object() && !value.is_array() && value.as_str().is_none_or(|text| text.len() <= 256)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_short_setting_is_kept() {
        use serde_json::json;
        assert!([json!(1), json!(true), json!(null), json!("tone")].iter().all(super::is_short_setting));
        assert!([json!({}), json!([1]), json!("x".repeat(257))].iter().all(|value| !super::is_short_setting(value)));
        assert!(!super::BIT_BUDDY_FIELDS.contains(&"other"));
    }

    #[test]
    fn version_is_small_and_names_the_tap() {
        let version = super::version_payload();
        assert_eq!(version["tap_version"], env!("CARGO_PKG_VERSION"));
        assert!(version.get("site").is_some(), "site: an object or null");
        assert_eq!(version.as_object().unwrap().len(), 2);
    }

    /// The status drops the copies of the flow lists, at their place only (Tap #80).
    #[test]
    fn status_lists_flows_once() {
        use serde_json::json;
        let telemetry = json!({"domain_id": "d", "flows": [1], "domains": {"a": {}}});
        assert_eq!(super::without_flow_lists(telemetry, &[]), json!({"domain_id": "d"}));
        let pipeline = json!({"layers": {"layer3_shared_memory_mxl": {"name": "n", "telemetry": {"flows": [1], "domains": {}, "tai_epoch_ns": 1}}, "layer4": {"flows": [2]}}});
        let trimmed = super::without_flow_lists(pipeline, &["layers", "layer3_shared_memory_mxl", "telemetry"]);
        assert_eq!(trimmed, json!({"layers": {"layer3_shared_memory_mxl": {"name": "n", "telemetry": {"tai_epoch_ns": 1}}, "layer4": {"flows": [2]}}}));
        assert_eq!(super::without_flow_lists(json!({}), &["layers", "x"]), json!({}));
    }

    /// ?fields= gives only the keys asked for (XTM issue 42: a reader of two keys does not get 800 kilobytes).
    #[test]
    fn fields_give_only_the_keys_asked_for() {
        let only = ["tap_version".to_string(), "tap_page".to_string(), "nope".to_string()];
        let status = super::status_payload(Some(&only));
        let mut keys: Vec<&String> = status.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["tap_page", "tap_version"]);
        assert_eq!(status["tap_version"], env!("CARGO_PKG_VERSION"));
    }
}
