// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the GRAPHICS bucket against a mock mxl-browser-source (tiny_http on a free port): the OGraf library,
//! the layer state machine (load → ready → on → stopped → empty), the source mode and the page navigation.
//!
//! Why: the real function is a CEF container; the bucket's contract with it is its HTTP API (docs/api.md), and the
//! mock answers that API as its docs say.

use crate::model::{self, Gfx, Graphic};
use crate::{apply, cg, navigate};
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
}

/// Starts a mock mxl-browser-source; gives its base address and the requests it saw.
fn mock() -> (String, Seen) {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut m = Mock { mode: "page".into(), page: "https://templates.local/blank.html".into(), state: "empty".into(), ..Default::default() };
        for mut rq in server.incoming_requests() {
            let method = rq.method().as_str().to_string();
            let path = rq.url().split('?').next().unwrap_or("").to_string();
            let mut text = String::new();
            let _ = rq.as_reader().read_to_string(&mut text);
            let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            log.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
            let t = "/ograf/v1/renderers/main/target/graphicInstance";
            let (code, out) = match (method.as_str(), path.as_str()) {
                ("GET", "/ograf/v1/graphics") => (200, json!({"graphics": [{"id": "l3rd-name", "name": "Lower third"}]})),
                ("GET", "/ograf/v1/graphics/l3rd-name") => (200, json!({"graphic": {"id": "l3rd-name", "name": "Lower third", "stepCount": 2,
                    "schema": {"type": "object", "properties": {"name": {"type": "string", "title": "Name"}, "title": {"type": "string"},
                        "size": {"type": "number", "title": "Size"}, "list": {"type": "array"}}}}})),
                ("GET", "/api/v1/ograf/layers") => (200, json!({"layers": [{"layer": 1, "state": m.state, "graphicId": m.graphic,
                    "graphicInstanceId": m.instance, "step": m.step}, {"layer": 2, "state": "empty"}]})),
                ("GET", "/api/v1/source") => (200, json!({"url": m.page, "mode": m.mode})),
                ("PATCH", "/api/v1/source") => {
                    m.mode = body["mode"].as_str().unwrap_or(&m.mode).to_string();
                    (200, json!({"mode": m.mode}))
                }
                ("GET", "/api/v1/status") => (200, json!({"type": "status", "ready": true, "page": {"url": m.page, "state": "loaded"}})),
                ("POST", "/api/v1/source/navigate") => {
                    m.page = body["url"].as_str().unwrap_or("").into();
                    (200, json!({}))
                }
                ("POST", p) if p == format!("{t}/load") => {
                    m.loads += 1;
                    m.graphic = body["graphicId"].as_str().unwrap_or("").into();
                    m.instance = format!("inst-{}", m.loads);
                    m.state = "ready".into();
                    (200, json!({"graphicInstanceId": m.instance, "statusCode": 200}))
                }
                ("POST", p) if p.starts_with(t) => {
                    if body["graphicInstanceId"] != json!(m.instance) {
                        (404, json!({"status": 404, "title": "Not Found", "detail": "no such instance"}))
                    } else {
                        match &p[t.len()..] {
                            "/playAction" => {
                                m.state = "on".into();
                                m.step += body["params"]["delta"].as_i64().unwrap_or(0);
                            }
                            "/stopAction" => m.state = "stopped".into(),
                            _ => {}
                        }
                        (200, json!({"statusCode": 200, "currentStep": m.step}))
                    }
                }
                ("PUT", p) if p == format!("{t}/clear") => {
                    m = Mock { mode: m.mode.clone(), page: m.page.clone(), state: "empty".into(), loads: m.loads, ..Default::default() };
                    (200, json!({"graphicInstances": []}))
                }
                _ => (404, json!({"error": "not found"})),
            };
            let _ = rq.respond(tiny_http::Response::from_string(out.to_string()).with_status_code(code)
                .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()));
        }
    });
    (base, seen)
}

/// The (method, path) of each request seen that is an action (not a read). Why: the tests check the calls in order.
fn acts(seen: &Seen) -> Vec<(String, String)> {
    seen.lock().unwrap().iter().filter(|(m, _, _)| m != "GET").map(|(m, p, _)| (m.clone(), p.rsplit('/').next().unwrap_or("").to_string())).collect()
}

/// Gives a JSON object as a Map. Why: `apply` takes the POST body as a Map.
fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

#[test]
fn fields_come_from_the_schema() {
    let m = json!({"schema": {"properties": {"name": {"type": "string", "title": "Name"}, "n": {"type": "integer"}, "o": {"type": "object"}}}});
    let f = cg::fields(&m);
    assert_eq!(f.len(), 2);
    assert_eq!((f[0].key.as_str(), f[0].label.as_str(), f[0].number), ("name", "Name", false));
    assert_eq!((f[1].key.as_str(), f[1].label.as_str(), f[1].number), ("n", "n", true));
}

#[test]
fn the_library_and_its_fields_are_read() {
    let (base, _) = mock();
    let g = cg::graphics(&base, &[]).unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!((g[0].id.as_str(), g[0].name.as_str(), g[0].steps), ("l3rd-name", "Lower third", 2));
    assert_eq!(g[0].fields.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(), ["name", "title", "size"]);
    assert_eq!(cg::layer(&base, 2).unwrap().state, "empty");
}

#[test]
fn take_loads_plays_updates_and_clear_takes_off() {
    let (base, seen) = mock();
    let data = json!({"name": "TONY", "size": 3.0});
    assert_eq!(cg::take(&base, 1, "", &data), Err("NO TEMPLATE".into()));
    // the first TAKE: the source goes to ograf, the graphic loads and plays
    assert_eq!(cg::take(&base, 1, "l3rd-name", &data), Ok("LOAD"));
    assert_eq!(acts(&seen), [("PATCH".into(), "source".into()), ("POST".into(), "load".into()), ("POST".into(), "playAction".into())]);
    let load = seen.lock().unwrap().iter().find(|(_, p, _)| p.ends_with("/load")).unwrap().2.clone();
    assert_eq!(load, json!({"renderTarget": {"layer": 1}, "graphicId": "l3rd-name", "params": {"data": {"name": "TONY", "size": 3.0}}}));
    let l = cg::layer(&base, 1).unwrap();
    assert_eq!((l.state.as_str(), l.graphic.as_str(), l.instance.as_str()), ("on", "l3rd-name", "inst-1"));
    // TAKE while on air: the new text goes in, nothing reloads
    seen.lock().unwrap().clear();
    assert_eq!(cg::take(&base, 1, "l3rd-name", &json!({"name": "ANTHONY"})), Ok("UPDATE"));
    assert_eq!(acts(&seen), [("POST".to_string(), "updateAction".to_string())]);
    // NEXT: one step on
    assert_eq!(cg::next(&base, 1), Ok("NEXT"));
    assert_eq!(cg::layer(&base, 1).unwrap().step, Some(1));
    // CLEAR: off air (stopAction), then the layer is freed
    assert_eq!(cg::clear(&base, 1), Ok("STOP"));
    assert_eq!(cg::layer(&base, 1).unwrap().state, "stopped");
    // TAKE again: the same instance plays again
    seen.lock().unwrap().clear();
    assert_eq!(cg::take(&base, 1, "l3rd-name", &json!({})), Ok("PLAY"));
    assert_eq!(acts(&seen), [("POST".to_string(), "updateAction".to_string()), ("POST".to_string(), "playAction".to_string())]);
    assert_eq!(cg::clear(&base, 1), Ok("STOP"));
    assert_eq!(cg::clear(&base, 1), Ok("CLEAR"));
    assert_eq!(cg::layer(&base, 1).unwrap().state, "empty");
    assert_eq!(cg::clear(&base, 1), Ok("EMPTY"));
    assert_eq!(cg::next(&base, 1), Err("LAYER EMPTY".into()));
}

#[test]
fn page_navigates_the_browser_source() {
    let (base, seen) = mock();
    assert_eq!(navigate(&base, "http://10.0.0.5:8467/api/gfx/page/clock"), Ok("PAGE"));
    let nav = seen.lock().unwrap().iter().find(|(_, p, _)| p.ends_with("navigate")).unwrap().2.clone();
    assert_eq!(nav, json!({"url": "http://10.0.0.5:8467/api/gfx/page/clock"}));
    assert_eq!(crate::page_of(&base).unwrap(), "http://10.0.0.5:8467/api/gfx/page/clock");
}

#[test]
fn a_dead_function_is_an_error_not_a_hang() {
    let t = Instant::now();
    let e = cg::take("http://127.0.0.1:9", 1, "x", &json!({})).unwrap_err();
    assert!(e.starts_with("no answer"), "{e}");
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn settings_are_checked_before_anything_changes() {
    let mut g = Gfx::default();
    g.cg.graphics = vec![Graphic { id: "l3rd-name".into(), name: "L3".into(), steps: 1, fields: cg::fields(&json!({"schema": {"properties": {"name": {"type": "string"}, "n": {"type": "number"}}}})) }];
    let now = Instant::now();
    let before = format!("{:?}", model::to_json(&g));
    assert!(apply(&mut g, &obj(json!({"clock": {"face": "a-b"}, "prompter": {"size": "big"}})), now).is_err());
    assert!(apply(&mut g, &obj(json!({"clock": {"zone": "Mars/Olympus"}})), now).is_err());
    assert!(apply(&mut g, &obj(json!({"cg": {"base": "localhost"}})), now).is_err());
    assert!(apply(&mut g, &obj(json!({"cg": {"layer": 9}})), now).is_err());
    assert_eq!(format!("{:?}", model::to_json(&g)), before, "a refused POST changed nothing");
    // TEMPLATE picks its first field; FIELD TEXT goes to it; a number field is sent as a number
    let a = apply(&mut g, &obj(json!({"cg": {"template": "l3rd-name", "value": "TONY KUZUB", "layer": 3}})), now).unwrap();
    assert_eq!(a, Default::default());
    apply(&mut g, &obj(json!({"cg": {"field": "n", "value": "12"}})), now).unwrap();
    assert_eq!(g.cg.layer, 3);
    assert_eq!(g.cg.data(), json!({"n": 12.0, "name": "TONY KUZUB"}));
    // FIELD TEXT reads back the picked field's text (its parameter's value on every control protocol of the Tap)
    assert_eq!(crate::status_of(&g, now, |_| Value::Null)["cg"]["value"], "12");
    let a = apply(&mut g, &obj(json!({"cg": {"take": true}, "clock": {"page": 1, "timer": {"chan": "b", "run": true}}})), now).unwrap();
    assert!(a.take && a.clock_page && !a.clear && a.timer == Some(("B".into(), true)));
}

#[test]
fn the_prompter_runs_at_its_speed_and_keeps_its_scripts() {
    let mut g = Gfx::default();
    let t0 = Instant::now();
    apply(&mut g, &obj(json!({"prompter": {"speed": 1000, "size": 50}})), t0).unwrap();
    assert_eq!((g.prompter.speed, g.prompter.size), (model::SPEED_MAX, 48));
    apply(&mut g, &obj(json!({"prompter": {"speed": 100, "play": true}})), t0).unwrap();
    let t1 = t0 + Duration::from_secs(2);
    assert!((g.prompter.pos(t1) - 200.0).abs() < 1e-6);
    // a new speed keeps the read where it is
    apply(&mut g, &obj(json!({"prompter": {"speed": 50}})), t1).unwrap();
    assert!((g.prompter.pos(t1 + Duration::from_secs(1)) - 250.0).abs() < 1e-6);
    apply(&mut g, &obj(json!({"prompter": {"play": false}})), t1 + Duration::from_secs(1)).unwrap();
    assert!((g.prompter.pos(t1 + Duration::from_secs(9)) - 250.0).abs() < 1e-6);
    // scripts: new, text, rename, pick, HOME
    let rev = g.prompter.rev;
    apply(&mut g, &obj(json!({"prompter": {"new": "NEWS 6", "text": "ONE\nTWO\nTHREE"}})), t1).unwrap();
    assert_eq!((g.prompter.script, g.prompter.pos_px), (1, 0.0));
    assert!(g.prompter.rev > rev);
    assert_eq!(g.prompter.line(t1), (1, 3));
    assert!(apply(&mut g, &obj(json!({"prompter": {"name": "SCRIPT 1"}})), t1).is_err(), "a name of its own");
    apply(&mut g, &obj(json!({"prompter": {"name": "NEWS 11", "home": true, "mirror": true, "uppercase": false}})), t1).unwrap();
    apply(&mut g, &obj(json!({"prompter": {"script": "SCRIPT 1"}})), t1).unwrap();
    assert_eq!(g.prompter.script, 0);
    assert!(apply(&mut g, &obj(json!({"prompter": {"script": "NONE"}})), t1).is_err());
    // what gfx.json keeps comes back the same
    let mut back = Gfx::default();
    model::from_json(&mut back, &model::to_json(&g));
    assert_eq!(model::to_json(&back), model::to_json(&g));
    assert_eq!(back.prompter.scripts[1].name, "NEWS 11");
    assert!(back.prompter.mirror && !back.prompter.uppercase);
}

#[test]
fn the_reply_names_the_pages_and_the_timers() {
    let g = Gfx { tap_url: "http://10.1.1.1:8467".into(), ..Gfx::default() };
    let v = crate::status_of(&g, Instant::now(), |c| json!(c == "A"));
    assert_eq!(v["clock"]["page_url"], "http://10.1.1.1:8467/api/gfx/page/clock");
    assert_eq!(v["clock"]["timers"], json!([{"id": "A", "running": true}, {"id": "B", "running": false}]));
    assert_eq!(v["prompter"]["page_url"], "http://10.1.1.1:8467/api/gfx/page/prompter");
    assert_eq!(v["cg"]["model"], "X770");
    assert_eq!(v["prompter"]["line"], 1);
}
