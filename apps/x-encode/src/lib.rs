// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MXL (Media eXchange Layer) VIDEO ▸ ENCODE (XTM.WBSps.ca#204, umbrella #185): out to the world.
//!
//! Three modules, three plugins of this one crate (one process line in host/racks.toml):
//!
//!   X755 ENCODER             plugin `x-encoder`      /api/x-encoder      mxl-srt-gateway egress over its REST API (Application Programming Interface):
//!                                                                        DESTINATION ring, PRIMARY / SECONDARY,
//!                                                                        AUTO, DRM (Digital Rights Management), ON AIR, EGRESS readout
//!   X756 MONITOR OUT         plugin `x-monitor-out`  /api/x-monitor-out  mxl-webrtc-monitor's channels routed by
//!                                                                        IS-05 on its NMOS (Networked Media Open Specifications) node: CHANNEL 1-4, SOURCE
//!   X757 RECORD DESTINATION  plugin `x-record`       /api/x-record       OBS (Open Broadcaster Software) Studio over obs-websocket v5: `REC`,
//!                                                                        STOP, PAUSE, SCENE ring
//!
//! Each far function runs as its own process (container, or OBS itself); this crate holds none of their code and
//! links none of it: HTTP (HyperText Transfer Protocol) and WebSocket only. Control only (#185): no picture in the faces.
//!
//! The addresses (and the secrets) come from x-encode.json beside the Tap log, else the environment, else the far
//! programs' defaults: see state.rs.

mod commands;
mod encoder;
mod http;
mod monitor;
mod obs;
mod record;
mod state;
pub mod types;

/// Registers the three plugins and their parameters with the host. Why: the Tap calls it once at the start.
pub fn plug() {
    encoder::plug();
    monitor::plug();
    record::plug();
}

#[cfg(test)]
mod tests;
