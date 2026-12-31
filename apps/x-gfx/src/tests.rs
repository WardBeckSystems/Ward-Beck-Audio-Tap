// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the GRAPHICS bucket against a mock mxl-browser-source (tiny_http on a free port): the OGraf library,
//! the layer state machine (load → ready → on → stopped → empty), the source mode and the page navigation.
//!
//! Why: the real function is a CEF container; the bucket's contract with it is its HTTP (HyperText Transfer Protocol) API (Application Programming Interface) (docs/api.md), and the
//! mock answers that API as its documents say.

use crate::model::{self, GraphicsBucket, Graphic};
use crate::{apply, character_generator, navigate};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One request the mock saw: method, path, body.
type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

/// The state of the mock browser source.
#[derive(Default)]
struct Mock {
    mode: String,
    page: String,
    state: String,
    graphic: String,
    instance: String,
    step: i64,
    loads: u32,
    /// How many loads still find the renderer page loading (set when the mode goes to ograf).
    renderer_loading: u32,
}

/// Starts a mock mxl-browser-source; gives its base address and the requests it saw.
fn mock() -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut mock_state = Mock { mode: "page".into(), page: "https://templates.local/blank.html".into(), state: "empty".into(), ..Default::default() };
        for mut request in server.incoming_requests() {
            let method = request.method().as_str().to_string();
            let path = request.url().split('?').next().unwrap_or("").to_string();
            let mut text = String::new();
            let _ = request.as_reader().read_to_string(&mut text);
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let target = "/ograf/v1/renderers/main/target/graphicInstance";
            let (code, out) = match (method.as_str(), path.as_str()) {
                ("GET", "/ograf/v1/graphics") => (200, json!({"graphics": [{"id": "l3rd-name", "name": "Lower third"}]})),
                ("GET", "/ograf/v1/graphics/l3rd-name") => (200, json!({"graphic": {"id": "l3rd-name", "name": "Lower third", "stepCount": 2,
                    "schema": {"type": "object", "properties": {"name": {"type": "string", "title": "Name"}, "title": {"type": "string"},
                        "size": {"type": "number", "title": "Size"}, "list": {"type": "array"}}}}})),
                ("GET", "/api/v1/ograf/layers") => (200, json!({"layers": [{"layer": 1, "state": mock_state.state, "graphicId": mock_state.graphic,
                    "graphicInstanceId": mock_state.instance, "step": mock_state.step}, {"layer": 2, "state": "empty"}]})),
                ("GET", "/api/v1/source") => (200, json!({"url": mock_state.page, "mode": mock_state.mode})),
                ("PATCH", "/api/v1/source") => {
                    mock_state.mode = body["mode"].as_str().unwrap_or(&mock_state.mode).to_string();
                    mock_state.renderer_loading = if mock_state.mode == "ograf" { 2 } else { 0 };
                    (200, json!({"mode": mock_state.mode}))
                }
                ("GET", "/api/v1/status") => (200, json!({"type": "status", "ready": true, "page": {"url": mock_state.page, "state": "loaded"}})),
                ("POST", "/api/v1/source/navigate") => {
                    mock_state.page = body["url"].as_str().unwrap_or("").into();
                    (200, json!({}))
                }
                ("POST", request_path) if request_path == format!("{target}/load") && mock_state.renderer_loading > 0 => {
                    mock_state.renderer_loading -= 1;
                    (409, json!({"status": 409, "title": "Conflict", "detail": "the renderer page is loading or recovering"}))
                }
                ("POST", request_path) if request_path == format!("{target}/load") => {
                    mock_state.loads += 1;
                    mock_state.graphic = body["graphicId"].as_str().unwrap_or("").into();
                    mock_state.instance = format!("inst-{}", mock_state.loads);
                    mock_state.state = "ready".into();
                    (200, json!({"graphicInstanceId": mock_state.instance, "statusCode": 200}))
                }
                ("POST", request_path) if request_path.starts_with(target) => {
                    if body["graphicInstanceId"] != json!(mock_state.instance) {
                        (404, json!({"status": 404, "title": "Not Found", "detail": "no such instance"}))
                    } else {
                        match &request_path[target.len()..] {
                            "/playAction" => {
                                mock_state.state = "on".into();
                                mock_state.step += body["params"]["delta"].as_i64().unwrap_or(0);
                            }
                            "/stopAction" => mock_state.state = "stopped".into(),
                            _ => {}
                        }
                        (200, json!({"statusCode": 200, "currentStep": mock_state.step}))
                    }
                }
                ("PUT", request_path) if request_path == format!("{target}/clear") => {
                    mock_state = Mock { mode: mock_state.mode.clone(), page: mock_state.page.clone(), state: "empty".into(), loads: mock_state.loads, ..Default::default() };
                    (200, json!({"graphicInstances": []}))
                }
                _ => (404, json!({"error": "not found"})),
            };
            let _ = request.respond(tiny_http::Response::from_string(out.to_string()).with_status_code(code)
                .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()));
        }
    });
    (base, seen)
}

/// The (method, path) of each request seen that is an action (not a read). Why: the tests check the calls in order.
fn actions_seen(seen: &Seen) -> Vec<(String, String)> {
    seen.lock().unwrap().iter().filter(|(method, _, _)| method != "GET").map(|(method, path, _)| (method.clone(), path.rsplit('/').next().unwrap_or("").to_string())).collect()
}

/// Gives a JSON (JavaScript Object Notation) object as a Map. Why: `apply` takes the POST body as a Map.
fn object_of(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

#[test]
fn fields_come_from_the_schema() {
    let manifest = json!({"schema": {"properties": {"name": {"type": "string", "title": "Name"}, "n": {"type": "integer"}, "o": {"type": "object"}}}});
    let fields = character_generator::fields(&manifest);
    assert_eq!(fields.len(), 2);
    assert_eq!((fields[0].key.as_str(), fields[0].label.as_str(), fields[0].number), ("name", "Name", false));
    assert_eq!((fields[1].key.as_str(), fields[1].label.as_str(), fields[1].number), ("n", "n", true));
}

#[test]
fn the_library_and_its_fields_are_read() {
    let (base, _) = mock();
    let library = character_generator::graphics(&base, &[]).unwrap();
    assert_eq!(library.len(), 1);
    assert_eq!((library[0].id.as_str(), library[0].name.as_str(), library[0].steps), ("l3rd-name", "Lower third", 2));
    assert_eq!(library[0].fields.iter().map(|field| field.key.as_str()).collect::<Vec<_>>(), ["name", "title", "size"]);
    assert_eq!(character_generator::layer(&base, 2).unwrap().state, "empty");
}

#[test]
fn take_loads_plays_updates_and_clear_takes_off() {
    let (base, seen) = mock();
    let data = json!({"name": "TONY", "size": 3.0});
    assert_eq!(character_generator::take(&base, 1, "", &data), Err("NO TEMPLATE".into()));
    // the first TAKE: the source goes to ograf, the graphic loads and plays
    assert_eq!(character_generator::take(&base, 1, "l3rd-name", &data), Ok("LOAD"));
    // the renderer page is still loading twice (HTTP 409), as the real function after a change of mode
    assert_eq!(actions_seen(&seen), [("PATCH".into(), "source".into()), ("POST".into(), "load".into()), ("POST".into(), "load".into()), ("POST".into(), "load".into()), ("POST".into(), "playAction".into())]);
    let load = seen.lock().unwrap().iter().find(|(_, path, _)| path.ends_with("/load")).unwrap().2.clone();
    assert_eq!(load, json!({"renderTarget": {"layer": 1}, "graphicId": "l3rd-name", "params": {"data": {"name": "TONY", "size": 3.0}}}));
    let layer = character_generator::layer(&base, 1).unwrap();
    assert_eq!((layer.state.as_str(), layer.graphic.as_str(), layer.instance.as_str()), ("on", "l3rd-name", "inst-1"));
    // TAKE while on air: the new text goes in, nothing reloads
    seen.lock().unwrap().clear();
    assert_eq!(character_generator::take(&base, 1, "l3rd-name", &json!({"name": "ANTHONY"})), Ok("UPDATE"));
    assert_eq!(actions_seen(&seen), [("POST".to_string(), "updateAction".to_string())]);
    // NEXT: one step on
    assert_eq!(character_generator::next(&base, 1), Ok("NEXT"));
    assert_eq!(character_generator::layer(&base, 1).unwrap().step, Some(1));
    // CLEAR: off air (stopAction), then the layer is freed
    assert_eq!(character_generator::clear(&base, 1), Ok("STOP"));
    assert_eq!(character_generator::layer(&base, 1).unwrap().state, "stopped");
    // TAKE again: the same instance plays again
    seen.lock().unwrap().clear();
    assert_eq!(character_generator::take(&base, 1, "l3rd-name", &json!({})), Ok("PLAY"));
    assert_eq!(actions_seen(&seen), [("POST".to_string(), "updateAction".to_string()), ("POST".to_string(), "playAction".to_string())]);
    assert_eq!(character_generator::clear(&base, 1), Ok("STOP"));
    assert_eq!(character_generator::clear(&base, 1), Ok("CLEAR"));
    assert_eq!(character_generator::layer(&base, 1).unwrap().state, "empty");
    assert_eq!(character_generator::clear(&base, 1), Ok("EMPTY"));
    assert_eq!(character_generator::next(&base, 1), Err("LAYER EMPTY".into()));
}

#[test]
fn page_navigates_the_browser_source() {
    let (base, seen) = mock();
    assert_eq!(navigate(&base, "http://10.0.0.5:8467/api/gfx/page/clock"), Ok("PAGE"));
    let navigation = seen.lock().unwrap().iter().find(|(_, path, _)| path.ends_with("navigate")).unwrap().2.clone();
    assert_eq!(navigation, json!({"url": "http://10.0.0.5:8467/api/gfx/page/clock"}));
    assert_eq!(crate::page_of(&base).unwrap(), "http://10.0.0.5:8467/api/gfx/page/clock");
}

#[test]
fn a_dead_function_is_an_error_not_a_hang() {
    let started = Instant::now();
    let error = character_generator::take("http://127.0.0.1:9", 1, "x", &json!({})).unwrap_err();
    assert!(error.starts_with("no answer"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn settings_are_checked_before_anything_changes() {
    let mut bucket = GraphicsBucket::default();
    bucket.character_generator.graphics = vec![Graphic { id: "l3rd-name".into(), name: "L3".into(), steps: 1, fields: character_generator::fields(&json!({"schema": {"properties": {"name": {"type": "string"}, "n": {"type": "number"}}}})) }];
    let now = Instant::now();
    let before = format!("{:?}", model::to_json(&bucket));
    assert!(apply(&mut bucket, &object_of(json!({"clock": {"face": "a-b"}, "prompter": {"size": "big"}})), now).is_err());
    assert!(apply(&mut bucket, &object_of(json!({"clock": {"zone": "Mars/Olympus"}})), now).is_err());
    assert!(apply(&mut bucket, &object_of(json!({"cg": {"base": "localhost"}})), now).is_err());
    assert!(apply(&mut bucket, &object_of(json!({"cg": {"layer": 9}})), now).is_err());
    assert_eq!(format!("{:?}", model::to_json(&bucket)), before, "a refused POST changed nothing");
    // TEMPLATE picks its first field; FIELD TEXT goes to it; a number field is sent as a number
    let actions = apply(&mut bucket, &object_of(json!({"cg": {"template": "l3rd-name", "value": "TONY KUZUB", "layer": 3}})), now).unwrap();
    assert_eq!(actions, Default::default());
    apply(&mut bucket, &object_of(json!({"cg": {"field": "n", "value": "12"}})), now).unwrap();
    assert_eq!(bucket.character_generator.layer, 3);
    assert_eq!(bucket.character_generator.data(), json!({"n": 12.0, "name": "TONY KUZUB"}));
    // FIELD TEXT reads back the picked field's text (its parameter's value on every control protocol of the Tap)
    assert_eq!(crate::status_of(&bucket, now, |_| Value::Null)["cg"]["value"], "12");
    let actions = apply(&mut bucket, &object_of(json!({"cg": {"take": true}, "clock": {"page": 1, "timer": {"chan": "b", "run": true}}})), now).unwrap();
    assert!(actions.take && actions.clock_page && !actions.clear && actions.timer == Some(("B".into(), true)));
}

#[test]
fn the_prompter_runs_at_its_speed_and_keeps_its_scripts() {
    let mut bucket = GraphicsBucket::default();
    let started = Instant::now();
    apply(&mut bucket, &object_of(json!({"prompter": {"speed": 1000, "size": 50}})), started).unwrap();
    assert_eq!((bucket.prompter.speed, bucket.prompter.size), (model::SPEED_MAXIMUM, 48));
    apply(&mut bucket, &object_of(json!({"prompter": {"speed": 100, "play": true}})), started).unwrap();
    let two_seconds_later = started + Duration::from_secs(2);
    assert!((bucket.prompter.position(two_seconds_later) - 200.0).abs() < 1e-6);
    // a new speed keeps the read where it is
    apply(&mut bucket, &object_of(json!({"prompter": {"speed": 50}})), two_seconds_later).unwrap();
    assert!((bucket.prompter.position(two_seconds_later + Duration::from_secs(1)) - 250.0).abs() < 1e-6);
    apply(&mut bucket, &object_of(json!({"prompter": {"play": false}})), two_seconds_later + Duration::from_secs(1)).unwrap();
    assert!((bucket.prompter.position(two_seconds_later + Duration::from_secs(9)) - 250.0).abs() < 1e-6);
    // scripts: new, text, rename, pick, HOME
    let rev = bucket.prompter.rev;
    apply(&mut bucket, &object_of(json!({"prompter": {"new": "NEWS 6", "text": "ONE\nTWO\nTHREE"}})), two_seconds_later).unwrap();
    assert_eq!((bucket.prompter.script, bucket.prompter.position_pixels), (1, 0.0));
    assert!(bucket.prompter.rev > rev);
    assert_eq!(bucket.prompter.line(two_seconds_later), (1, 3));
    assert!(apply(&mut bucket, &object_of(json!({"prompter": {"name": "SCRIPT 1"}})), two_seconds_later).is_err(), "a name of its own");
    apply(&mut bucket, &object_of(json!({"prompter": {"name": "NEWS 11", "home": true, "mirror": true, "uppercase": false}})), two_seconds_later).unwrap();
    apply(&mut bucket, &object_of(json!({"prompter": {"script": "SCRIPT 1"}})), two_seconds_later).unwrap();
    assert_eq!(bucket.prompter.script, 0);
    assert!(apply(&mut bucket, &object_of(json!({"prompter": {"script": "NONE"}})), two_seconds_later).is_err());
    // what gfx.json keeps comes back the same
    let mut back = GraphicsBucket::default();
    model::from_json(&mut back, &model::to_json(&bucket));
    assert_eq!(model::to_json(&back), model::to_json(&bucket));
    assert_eq!(back.prompter.scripts[1].name, "NEWS 11");
    assert!(back.prompter.mirror && !back.prompter.uppercase);
}

#[test]
fn the_reply_names_the_pages_and_the_timers() {
    let bucket = GraphicsBucket { tap_url: "http://10.1.1.1:8467".into(), ..GraphicsBucket::default() };
    let reply_value = crate::status_of(&bucket, Instant::now(), |timer_id| json!(timer_id == "A"));
    assert_eq!(reply_value["clock"]["page_url"], "http://10.1.1.1:8467/api/gfx/page/clock");
    assert_eq!(reply_value["clock"]["timers"], json!([{"id": "A", "running": true}, {"id": "B", "running": false}]));
    assert_eq!(reply_value["prompter"]["page_url"], "http://10.1.1.1:8467/api/gfx/page/prompter");
    assert_eq!(reply_value["cg"]["model"], "X770");
    assert_eq!(reply_value["prompter"]["line"], 1);
}

/// A library with very many graphics gives no more than the limit, and no more requests than that.
#[test]
fn a_library_has_a_limit() {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        let list: Vec<Value> = (0..400).map(|number| json!({"id": format!("graphic-{number}")})).collect();
        for request in server.incoming_requests() {
            *count.lock().unwrap() += 1;
            let answer = if request.url() == "/ograf/v1/graphics" { json!({"graphics": list}) } else { json!({}) };
            let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
        }
    });
    let library = character_generator::graphics(&base, &[]).unwrap();
    assert!(library.len() <= 256 && *asked.lock().unwrap() <= 257, "{} graphics", library.len());
}
