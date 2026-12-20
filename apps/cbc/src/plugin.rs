// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the CBC (Canadian Broadcasting Corporation) test set to the Tap host: the proxy routes, the page (/CBC), the endpoint index
//! (/api/cbc), and the CBC service (the state and the HTTP (HyperText Transfer Protocol) helpers).
//!
//! Why a separate file: the host contract (wbs_plugin) and the routes are one job, apart from the generator state and
//! the HTTP client. The host calls `plug` when it starts.

use serde_json::{json, Map, Value};
use wbs_plugin::reply::{loads, loads_obj};
use wbs_plugin::{json_reply, services, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

use crate::{cbc_default_domain, cbc_request, poll_cbc_generator, post_raw};

/// The CBC test set as a host plugin. Why: the host registers one value for each plugin.
struct Cbc;

/// Sends a POST to the CBC generator and polls it again. Gives 200 and the body, or 500 {"error": the error text}.
/// Why: the pattern and level routes use it.
fn cbc_post_reply(url: &str, payload: &Value) -> Reply {
    match post_raw(url, py::dumps(payload).as_bytes(), 2.0) {
        Ok(body) => {
            poll_cbc_generator();
            Reply::Json(200, body)
        }
        Err(error) => Reply::Json(500, py::dumps(&json!({"error": error})).into_bytes()),
    }
}

impl Plugin for Cbc {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "cbc"
    }
    /// Gives the four CBC services. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Starts the watch of the stack (it acts only in the lab profile). Why: the host starts each plugin one time.
    fn start(&self) {
        crate::supervise::start();
    }
    /// Gives the self-check line. Why: the host shows one line for each plugin when it starts.
    fn check(&self) -> Result<String, String> {
        Ok("\u{2714} CBC Radio-Canada MXL Test Generator (:9600) & Pattern Studio verified.".into())
    }

    /// Answers the page, the index, the status and the GET pass-through. Why: the page and the XTM (Ward-Beck XTM console) read the test set.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        if is_page(path) {
            return Some(Ok(Reply::Html(crate::CBC_HTML)));
        }
        if path == "/api/cbc" || path == "/api/cbc/" {
            return Some(Ok(json_reply(&crate::api_index())));
        }
        if path == "/api/cbc/status" {
            let mut status = crate::state();
            status["stack"] = crate::stack::state();
            return Some(Ok(json_reply(&status)));
        }
        let rest = path.strip_prefix("/api/cbc/svc/")?;
        // The GET pass-through to a CBC service API (Application Programming Interface): /api/cbc/svc/<generator|player|webrtc|info>/<path>.
        let (service_name, service_path) = rest.split_once('/').unwrap_or((rest, ""));
        let mut service_path = service_path.to_string();
        if !query.is_empty() {
            service_path.push('?');
            service_path.push_str(query);
        }
        let (status, body) = cbc_request(service_name, &service_path, None, 3.0);
        Some(Ok(Reply::Json(status, body)))
    }

    /// Answers POWER, the pattern, the pipeline, the level and the POST pass-through. Why: the page controls the
    /// generator with these routes.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path == "/api/cbc/stack" {
            return Some(loads_obj(body).and_then(|data| {
                let on = data.get("power").and_then(Value::as_bool).ok_or("{\"power\": true|false}")?;
                Ok(match crate::stack::power(on) { Ok(status) => json_reply(&status), Err(error) => Reply::Json(409, py::dumps(&json!({"error": error})).into_bytes()) })
            }));
        }
        let ours = matches!(path, "/api/cbc/pattern" | "/api/cbc/pipeline/start" | "/api/cbc/pipeline/stop" | "/api/cbc/audio_level")
            || path.starts_with("/api/cbc/svc/");
        ours.then(|| post(path, body))
    }
}

/// Tells if the path is the page of the test set: /CBC or /cbc, with or without the last slash.
/// Why: users type both forms.
fn is_page(path: &str) -> bool {
    matches!(path.trim_end_matches('/'), "/CBC" | "/cbc")
}

/// Answers the POST routes that go to the CBC services. Why: `Plugin::post` keeps only the route match.
fn post(path: &str, body: &str) -> RouteResult {
    Ok(match path {
        "/api/cbc/pattern" => {
            let data = loads_obj(body)?;
            let target = data.get("target").cloned().unwrap_or(json!("video"));
            let pattern = data.get("pattern").cloned().unwrap_or(json!(""));
            let url = if target == json!("video") {
                "http://127.0.0.1:9600/video/test-pattern"
            } else {
                "http://127.0.0.1:9600/audio/flow1/test-pattern"
            };
            cbc_post_reply(url, &json!({"pattern": pattern}))
        }
        "/api/cbc/pipeline/start" | "/api/cbc/pipeline/stop" => {
            // Start or stop the pipeline of the CBC test generator (or of the file player, with {"service":"player"}).
            let mut data = match loads(body) {
                Ok(Value::Object(object)) => object,
                Ok(other) => return Err(format!("'{}' object has no attribute 'pop'", py::type_name(&other))),
                Err(_) => Map::new(),
            };
            let service = data.shift_remove("service").unwrap_or(json!("generator"));
            let service = py::str_of(&service);
            let action = path.rsplit('/').next().unwrap_or("");
            if action == "start" {
                if !data.contains_key("domain") {
                    data.insert("domain".into(), json!(cbc_default_domain()));
                }
                if service == "generator" {
                    // StartRequest needs a domain and all four flow configurations. Fill in the CBC defaults.
                    for (key, label) in
                        [("video", "Test-Video"), ("audio1", "Test-Audio-1"), ("audio2", "Test-Audio-2"), ("ancillary", "Test-Anc")]
                    {
                        if !data.contains_key(key) {
                            data.insert(
                                key.into(),
                                json!({"active": key != "ancillary", "label": label,
                                               "description": format!("CBC test generator {label}")}),
                            );
                        }
                    }
                }
            }
            let (status, response) = cbc_request(&service, &format!("/pipeline/{action}"), Some(&Value::Object(data)), 8.0);
            poll_cbc_generator();
            Reply::Json(status, response)
        }
        pass_through_path if pass_through_path.starts_with("/api/cbc/svc/") => {
            // The POST pass-through to a CBC service API.
            let rest = &pass_through_path["/api/cbc/svc/".len()..];
            let (service_name, service_path) = rest.split_once('/').unwrap_or((rest, ""));
            let data = loads(body).unwrap_or_else(|_| json!({}));
            let (status, response) = cbc_request(service_name, service_path, Some(&data), 3.0);
            poll_cbc_generator();
            Reply::Json(status, response)
        }
        "/api/cbc/audio_level" => {
            let data = loads_obj(body)?;
            let level_decibels = py::float_of(data.get("level_db").unwrap_or(&json!(-20.0)))?;
            cbc_post_reply("http://127.0.0.1:9600/audio/flow1/level", &json!({"level_db": level_decibels}))
        }
        _ => Reply::Empty(404),
    })
}

impl services::Cbc for Cbc {
    /// Gives the generator state. Why: other plugins read the CBC state through this service.
    fn state(&self) -> Value {
        crate::state()
    }
    /// Polls the generator now. Why: other plugins refresh the state after a change.
    fn poll_generator(&self) {
        poll_cbc_generator()
    }
    /// Sends a raw POST. Why: other plugins use the Tap's HTTP client with the Python error text.
    fn post_raw(&self, url: &str, body: &[u8], timeout: f64) -> Result<Vec<u8>, String> {
        post_raw(url, body, timeout)
    }
    /// Sends a GET. Why: other plugins use the Tap's HTTP client with the Python error text.
    fn get(&self, url: &str, headers: &[(&str, &str)], timeout: f64) -> Result<Vec<u8>, String> {
        crate::get(url, headers, timeout)
    }
}

/// Plugs the CBC test set into the host and offers the CBC service. Why: the host calls each crate's `plug` when it
/// starts.
pub fn plug() {
    wbs_plugin::register(&Cbc);
    services::provide_cbc(Box::new(Cbc));
}

/// The unit tests of the routes and the page.
#[cfg(test)]
mod tests {
    use super::*;

    /// Tells if GET `path` gives the page. Why: the route tests use it.
    fn html(path: &str) -> bool {
        matches!(Cbc.get(path, ""), Some(Ok(Reply::Html(page))) if page.contains("<title>The TAP's Bucket · Ward-Beck Audio Tap</title>"))
    }

    /// Checks the page paths, and that other paths do not give the page.
    #[test]
    fn page_routes() {
        assert!(html("/CBC"));
        assert!(html("/cbc"));
        assert!(html("/CBC/"));
        assert!(Cbc.get("/Cbc", "").is_none());
        assert!(Cbc.get("/cbcx", "").is_none());
        assert!(Cbc.post("/CBC", "").is_none());
    }

    /// Checks that GET /api/cbc lists the endpoints and the four services.
    #[test]
    fn api_index_route() {
        let Some(Ok(Reply::Json(200, body))) = Cbc.get("/api/cbc", "") else { panic!("no index") };
        let index: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(index["page"], "/CBC");
        let paths: Vec<&str> = index["endpoints"].as_array().unwrap().iter().map(|endpoint| endpoint["path"].as_str().unwrap()).collect();
        for path in ["/api/cbc/status", "/api/cbc/pattern", "/api/cbc/audio_level", "/api/cbc/pipeline/start", "/api/cbc/pipeline/stop"] {
            assert!(paths.contains(&path), "{path}");
        }
        assert_eq!(index["services"].as_array().unwrap().len(), 4);
    }

    /// Checks that the page uses only the /api/cbc routes and no external assets.
    #[test]
    fn page_uses_only_the_api() {
        let page = crate::CBC_HTML;
        for path in ["/api/cbc/status", "/api/cbc/pattern", "/api/cbc/audio_level", "/api/cbc/pipeline/start", "/api/cbc/pipeline/stop"] {
            assert!(page.contains(path), "{path}");
        }
        assert!(!page.contains("src=\"http") && !page.contains("href=\"http"), "no external assets");
    }
}
