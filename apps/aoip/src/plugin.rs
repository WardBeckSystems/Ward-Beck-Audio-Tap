// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the AoIP listener to the Tap host: /api/aoip, /api/aoip/multicast and the aoip
//! service (snapshot, PTP (Precision Time Protocol) leader, SDP (Session Description Protocol) parser).
//!
//! Why a separate file: the host contract is one job, apart from the listeners. lib.rs re-exports `plug`. At the
//! start, the plugin starts the SAP (Session Announcement Protocol) / SIP / PTP listeners. The IPs of the Dante devices come from the NMOS (Networked Media Open Specifications) service.

use serde_json::Value;
use wbs_common::{shutdown_flag, state_lock};
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// The plugin and the aoip service. Why: the host calls the `Plugin` and `services::Aoip` traits.
struct Aoip;

impl Plugin for Aoip {
    wbs_plugin::endpoints!();
    /// Gives "aoip". Why: the host and GET /api/plugins name the plugin.
    fn name(&self) -> &'static str {
        "aoip"
    }
    /// Sets the Dante IP (Internet Protocol) provider and starts the listeners. Why: the host calls it at the start.
    fn start(&self) {
        crate::set_dante_ip_provider(Box::new(|| services::nmos().dante_addresses()));
        crate::start(shutdown_flag());
    }
    /// Serves GET /api/aoip (the NMOS AoIP report with the multicast snapshot), GET /api/aoip/multicast and
    /// GET /api/aoip/clock (each node with its offset and lock state).
    ///
    /// Why: the Discovery and Timing views read what the network says.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/aoip" => Some((|| {
                let mut payload = {
                    let _state_guard = state_lock();
                    services::nmos().aoip_or_inspect()
                };
                let multicast = crate::snapshot();
                match payload.as_object_mut() {
                    Some(object) => {
                        object.insert("multicast".into(), multicast);
                    }
                    None => return Err("dict() of a non-dict AoIP report".into()),
                }
                Ok(json_reply(&payload))
            })()),
            "/api/aoip/multicast" => Some(Ok(json_reply(&crate::snapshot()))),
            "/api/aoip/clock" => Some(Ok(json_reply(&crate::clock_report()))),
            _ => None,
        }
    }
}

/// The aoip service. Why: the receivers, AES67 and NMOS use the listener without a dependency on this crate.
impl services::Aoip for Aoip {
    /// Gives the snapshot. Why: the service contract.
    fn snapshot(&self) -> Value {
        crate::snapshot()
    }
    /// Starts the listeners (a second call does nothing). Why: a user of the service can need them first.
    fn ensure_started(&self) {
        crate::start(shutdown_flag());
    }
    /// Gives the clock status of this node. Why: the IS-04 node and the BCP-008 monitors publish it.
    fn clock_status(&self) -> Value {
        crate::clock_status()
    }
    /// Gives the PTP leader. Why: the SDP of each AES67 transmitter names it.
    fn ptp_leader(&self) -> Option<(String, i64)> {
        crate::ptp_leader()
    }
    /// Gives the build features: {vendors}. Why: the XTM (Ward-Beck XTM console) shows if the MAC vendor lookup is in the build.
    fn features(&self) -> Value {
        serde_json::json!({"vendors": cfg!(feature = "vendors")})
    }
    /// Parses an SDP. Why: the receivers read a pasted SDP.
    fn parse_sdp(&self, text: &str) -> Value {
        crate::parse_sdp(text)
    }
}

/// Registers the plugin and the aoip service with the host. Why: the host calls this at the start.
pub fn plug() {
    wbs_plugin::register(&Aoip);
    services::provide_aoip(Box::new(Aoip));
}
