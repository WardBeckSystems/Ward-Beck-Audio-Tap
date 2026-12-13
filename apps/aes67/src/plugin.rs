// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the AES67 transmitters to the Tap host: /api/aes67, /api/batch and the aes67 service.
//!
//! Why a separate file: the host contract is one job, apart from the transmitters. lib.rs re-exports `plug`. At the
//! start, the plugin starts the transmitters that WBS_AES67 asks for.

use serde_json::Value;
use wbs_plugin::reply::{json_error, loads_obj, refused};
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// The plugin and the aes67 service. Why: the host calls the `Plugin` and `services::Aes67` traits.
struct Aes67;

impl Plugin for Aes67 {
    wbs_plugin::endpoints!();
    /// Gives "aes67". Why: the host and GET /api/plugins name the plugin.
    fn name(&self) -> &'static str {
        "aes67"
    }
    /// Gives each transmitter as a device. Why: GET /api/plugins.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Registers the demand and the profile watch, then starts the transmitters of WBS_AES67. Why: the host start.
    fn start(&self) {
        wbs_common::demand::provide("an AES67 transmitter", crate::holds_awake);
        // The profile turns transmit or announcing off live: the transmitters stop or withdraw (SAP deletions as
        // goodbyes, Bonjour withdrawn). They announce again when the profile allows it.
        wbs_common::profile::on_change(crate::profile_changed);
        crate::autostart();
    }
    /// Serves GET /api/aes67 (`?fields=…&flow=…`: only those keys and transmitters) and /api/batch. Why: the XTM shows
    /// the transmitters.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/aes67" => Some(Ok(json_reply(&crate::status_pick(&crate::Pick::from_query(query))))),
            // The Bit Spitter batch: its synths and its transmitters together.
            "/api/batch" => Some(Ok(json_reply(&crate::batch_status()))),
            _ => None,
        }
    }
    /// Serves POST /api/aes67 and /api/batch. Refuses a start with 409 when the install profile allows no transmitter,
    /// or TEST MODE is off and it is a test transmitter.
    ///
    /// Why: the XTM switches the transmitters. The profile check comes before the change.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/aes67" => Some((|| {
                let m = loads_obj(body)?;
                if let Some(why) = crate::refuse_start(&m) {
                    return Ok(refused(&why));
                }
                // "fields" / "flow" in the body: the answer carries only those (XTM#42).
                Ok(json_reply(&crate::control_pick(&m, &crate::Pick::from_body(&m))?))
            })()),
            "/api/batch" => Some(loads_obj(body).map(|m| {
                // The batch is a test rig: TEST MODE holds it too.
                if let Some(why) = wbs_common::profile::refuse_test_signal().filter(|_| crate::batch_would_start(&m)) {
                    return refused(&why);
                }
                match crate::batch_control(&m) {
                    Ok(v) => json_reply(&v),
                    Err(e) => json_error(400, &e),
                }
            })),
            _ => None,
        }
    }
}

/// The aes67 service. Why: other plugins use the transmitters without a dependency on this crate.
impl services::Aes67 for Aes67 {
    /// Gives the song that plays. Why: the ANC metadata.
    fn song(&self) -> String {
        crate::current_song()
    }
    /// Gives the status. Why: the service contract.
    fn status(&self) -> Value {
        crate::status()
    }
    /// Stops each transmitter. Why: the teardown of the patchbay (abandon_ship).
    fn stop_all(&self) -> Vec<String> {
        crate::stop_all()
    }
    /// Gives the groups of this Tap as text. Why: the AoIP snapshot and Discovery mark the own sessions.
    fn groups(&self) -> Vec<String> {
        crate::groups().iter().map(|g| g.to_string()).collect()
    }
    /// Serves a control body. Why: other plugins switch their transmitters (for example the LTC generators).
    fn control(&self, body: &serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value, String> {
        crate::control(body)
    }
}

/// Registers the plugin and the aes67 service with the host. Why: the host calls this at the start.
pub fn plug() {
    wbs_plugin::register(&Aes67);
    services::provide_aes67(Box::new(Aes67));
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_common::profile::{self, Profile};
    use wbs_plugin::Reply;

    /// Gives the HTTP status of a route result (None = 404). Why: the tests check the status.
    fn code(r: Option<RouteResult>) -> u16 {
        match r {
            Some(Ok(Reply::Json(s, _))) | Some(Ok(Reply::Empty(s))) | Some(Ok(Reply::Raw(s, _, _))) => s,
            Some(Ok(Reply::Html(_))) => 200,
            Some(Err(e)) => panic!("{e}"),
            None => 404,
        }
    }

    #[test]
    fn devices_list_every_transmitter() {
        let d = Aes67.devices();
        let ids: Vec<&str> = d.iter().map(|d| d.id.as_str()).collect();
        for want in ["wbs-network-ams81", "wbs-moip-ams81", "wbs-network-ams81.gst", "wbs-rx1-ams81", "wbs-rx16-ams81"] {
            assert!(ids.contains(&want), "{want} in {ids:?}");
        }
        let st = crate::status();
        assert_eq!(d.len(), st["transmitters"].as_array().unwrap().len());
        let rx1 = d.iter().find(|d| d.id == "wbs-rx1-ams81").unwrap();
        assert_eq!((rx1.kind.as_str(), rx1.reads[0].as_str()), ("transmitter", "wbs-rx1-ams81"));
        assert!(rx1.extra["group_port"].as_str().unwrap().contains(':'));
        assert_eq!(rx1.extra["enabled"], rx1.on);
    }

    #[test]
    fn listen_refuses_every_start_and_allows_every_stop() {
        let _g = profile::serial();
        profile::set_unsaved(Profile::Listen);
        let id = crate::status()["transmitters"][0]["flow_id"].as_str().unwrap().to_string();
        for body in [r#"{"all": true}"#.to_string(), format!(r#"{{"flow_id": "{id}"}}"#), format!(r#"{{"flow_id": "{id}", "enabled": true}}"#)] {
            assert_eq!(code(Aes67.post("/api/aes67", &body)), 409, "{body}");
        }
        assert_eq!(code(Aes67.post("/api/batch", r#"{"active": true}"#)), 409);
        assert!(!crate::any_running(), "nothing started");
        for body in [r#"{"all": false}"#.to_string(), format!(r#"{{"flow_id": "{id}", "enabled": false}}"#), format!(r#"{{"flow_id": "{id}", "name": "Studio"}}"#)] {
            assert_eq!(code(Aes67.post("/api/aes67", &body)), 200, "{body}");
        }
        assert_eq!(code(Aes67.post("/api/batch", r#"{"active": false}"#)), 200);
        // The last check of the engine: it also refuses a start that does not come through the route (a service
        // call, a restore).
        let mut m = serde_json::Map::new();
        m.insert("flow_id".into(), serde_json::json!(id));
        m.insert("enabled".into(), serde_json::json!(true));
        let st = crate::control(&m).unwrap();
        assert!(!crate::any_running());
        assert!(st["refused"].as_str().unwrap().contains("listen"));
        let t = st["transmitters"].as_array().unwrap().iter().find(|t| t["flow_id"] == id.as_str()).unwrap();
        assert!(t["error"].as_str().unwrap().contains("refused"), "{t}");
        profile::set_unsaved(Profile::Full);
        assert!(crate::status()["refused"].is_null());
    }

    /// Checks that TEST MODE off holds the test transmitters (a Bit Spitter flow, the batch) in a full profile: the
    /// route answers 409 "TEST MODE off", and a start that does not come through the route is refused too. Nothing is
    /// sent. Why: Tap #10.
    #[test]
    fn test_mode_off_holds_the_test_transmitters() {
        let _g = profile::serial();
        profile::set_unsaved(Profile::Full);
        profile::set_test_mode_unsaved(false);
        let id = "wbs-flow-bit-spitter-8";
        let body = format!(r#"{{"flow_id": "{id}", "enabled": true}}"#);
        match Aes67.post("/api/aes67", &body) {
            Some(Ok(Reply::Json(409, b))) => assert!(String::from_utf8_lossy(&b).contains(profile::TEST_MODE_OFF)),
            _ => panic!("409 expected"),
        }
        assert_eq!(code(Aes67.post("/api/batch", r#"{"active": true}"#)), 409);
        assert_eq!(code(Aes67.post("/api/aes67", &format!(r#"{{"flow_id": "{id}", "enabled": false}}"#))), 200, "a stop passes");
        let mut m = serde_json::Map::new();
        m.insert("flow_id".into(), serde_json::json!(id));
        m.insert("enabled".into(), serde_json::json!(true));
        let st = crate::control(&m).unwrap();
        let t = st["transmitters"].as_array().unwrap().iter().find(|t| t["flow_id"] == id).unwrap();
        assert_eq!(t["running"], false);
        assert!(t["error"].as_str().unwrap().contains(profile::TEST_MODE_OFF), "{t}");
        assert!(st["refused"].is_null(), "the other transmitters can start");
        assert_eq!(crate::batch_status()["refused"], profile::TEST_MODE_OFF);
        assert!(!crate::any_running(), "nothing sent");
    }
    /// Gives the JSON of a 200 answer. Why: the pick tests read the body.
    fn body(r: Option<RouteResult>) -> serde_json::Value {
        match r {
            Some(Ok(Reply::Json(200, b))) => serde_json::from_slice(&b).unwrap(),
            _ => panic!("200 expected"),
        }
    }

    /// Checks that `fields` and `flow` give only those keys and transmitters, on GET and in a POST answer, and that the
    /// TX-8's six keys of every transmitter are a small answer. Why: XTM#42 (the TX-8 polled 330 kB each second).
    #[test]
    fn fields_and_flow_pick_a_small_answer() {
        let _g = profile::serial();
        profile::set_unsaved(Profile::Full);
        let whole = serde_json::to_vec(&body(Aes67.get("/api/aes67", ""))).unwrap().len();
        let tx8 = body(Aes67.get("/api/aes67", "fields=flow_id,by_id,name,label,running,error"));
        let list = tx8["transmitters"].as_array().unwrap();
        assert_eq!(list.len(), crate::status()["transmitters"].as_array().unwrap().len(), "every transmitter");
        let mut keys: Vec<&String> = list[0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["by_id", "error", "flow_id", "label", "name", "running"]);
        assert!(tx8.get("ptp_leader").is_some(), "the top keys stay");
        let small = serde_json::to_vec(&tx8).unwrap().len();
        assert!(small * 5 < whole, "{small} bytes is not much smaller than {whole}");

        let one = body(Aes67.get("/api/aes67", "fields=sdp&flow=wbs-network-ams81"));
        let one = one["transmitters"].as_array().unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0]["flow_id"], "wbs-network-ams81", "flow_id is always in it");
        assert!(one[0]["sdp"].as_str().unwrap().starts_with("v=0"));
        assert!(one[0].get("path").is_none());

        let b = r#"{"flow_id": "wbs-network-ams81", "enabled": false, "fields": ["running"], "flow": "wbs-network-ams81"}"#;
        let a = body(Aes67.post("/api/aes67", b));
        assert_eq!(a["transmitters"], serde_json::json!([{"flow_id": "wbs-network-ams81", "running": false}]));
    }
}
