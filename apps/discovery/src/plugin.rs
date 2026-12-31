// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects Discovery to the Tap host: the /api/discovery routes, the devices, the start, and the
//! `services::Discovery` service.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from Discovery itself. Through the service,
//! Discovery announces the streams that other plugins own (DISTRIBUTION's DA outputs). The host calls `plug` when it
//! starts.

use serde_json::Value;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// Discovery as a host plugin and service. Why: the host registers one value for each plugin.
pub(crate) struct Discovery;

impl Plugin for Discovery {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "discovery"
    }
    /// Gives the wrapped streams, the RTSP (Real Time Streaming Protocol) responder and the NMOS (Networked Media Open Specifications) node. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Starts Discovery and follows the install profile.
    ///
    /// Why: the listeners and the announcer must run from the start of the Tap.
    fn start(&self) {
        // The install profile switches announcing while the Tap runs: goodbyes and then quiet, or all announced again.
        wbs_common::profile::on_change(crate::profile_changed);
        crate::start();
    }
    /// Answers GET /api/discovery, /api/discovery/export and /api/discovery/sdp/<tag>.sdp. Why: the DISCOVERY tab reads them.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/discovery" => Some(Ok(json_reply(&crate::status()))),
            "/api/discovery/export" => Some(Ok(json_reply(&serde_json::json!({"r2s": crate::export()})))),
            // a heard session's SDP (Session Description Protocol) as a file (its wild entry's sdp_url): VLC (VideoLAN Client), ffplay, GStreamer open it
            p if p.starts_with("/api/discovery/sdp/") && p.ends_with(".sdp") => {
                let tag = &p["/api/discovery/sdp/".len()..p.len() - 4];
                Some(Ok(match crate::sdp_of(tag) {
                    Some((name, text)) => {
                        let file: String = name.chars().map(|character| if character.is_ascii_alphanumeric() || character == '-' || character == '.' { character } else { '_' }).collect();
                        let body = text.lines().map(|line| line.trim_end_matches('\r')).collect::<Vec<_>>().join("\r\n") + "\r\n";
                        wbs_plugin::Reply::Raw(200, vec![
                            ("Content-Type".into(), "application/sdp".into()),
                            ("Content-Disposition".into(), format!("inline; filename=\"{}.sdp\"", if file.is_empty() { "stream" } else { &file })),
                        ], body.into_bytes())
                    }
                    None => wbs_plugin::reply::json_error(404, "no such session"),
                }))
            }
            _ => None,
        }
    }
    /// Answers POST /api/discovery. Why: the DISCOVERY tab makes and changes the wrapped streams with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/discovery" => Some(loads_object(body).and_then(|request| match wbs_common::profile::refuse_test_mode().filter(|_| crate::would_announce(&request)) {
                // TEST MODE off: no new wrap and no side switched on (Tap #10). The XTM (Ward-Beck XTM console) shows the yellow dot alarm.
                Some(why) => Ok(wbs_plugin::reply::refused(&why)),
                None => crate::control(&request).map(|value| json_reply(&value)),
            })),
            _ => None,
        }
    }
}

impl services::Discovery for Discovery {
    /// Gives the status. Why: other plugins read the discovery lists through the service.
    fn status(&self) -> Value {
        crate::status()
    }
    /// Withdraws each announcement. Why: the host calls it at shutdown.
    fn stop_all(&self) -> Vec<String> {
        crate::stop_all()
    }
    /// Gives the streams heard with an SDP. Why: DISTRIBUTION offers them as DA sources.
    fn sources(&self) -> Vec<Value> {
        crate::sources()
    }
    /// Sets an owner's streams. Why: DISTRIBUTION gives its DA outputs to announce.
    fn put_owned(&self, owner: &str, outputs: Vec<Value>) {
        crate::put_owned(owner, &outputs)
    }
    /// Gives the state of an owner's streams. Why: the DISTRIBUTION tab shows each output's state.
    fn owned(&self, owner: &str) -> Value {
        crate::owned_status(owner)
    }
}

/// Plugs Discovery into the host: its routes and its service. It starts the NMOS node 5 s later.
///
/// Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Discovery);
    services::provide_discovery(Box::new(Discovery));
    // The NMOS node is up from the start, so the console's flows and routes are on NMOS without a wrap. The wait of
    // 5 s lets the MXL (Media eXchange Layer) engine and the router start first.
    wbs_common::spawn_named("discovery-start", || {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if !crate::announce_off() {
            crate::nmos::serving();
        }
    });
}
