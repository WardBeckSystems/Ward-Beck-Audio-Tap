// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! PTZ (Pan-Tilt-Zoom) (MXL (Media eXchange Layer) VIDEO, the first video bucket): robotic cameras moved, framed and recalled from the console.
//!
//! Why: WardBeckSystems/XTM.WBSps.ca #187 / #188 ("the Tap app every PTZ module talks to"). The faces (CAMERA SELECT,
//! JOYSTICK, LENS, `PED` / `DOLLY`, PRESETS; XTM (Ward-Beck XTM console) MXL-Video/PTZ) only send controls; this crate talks to the heads.
//! Control only: PTZ never touches a picture. The cameras' video reaches the console as MXL flows through the
//! GATEWAYS bucket; a camera here only names its flow (`flow_id`) for the POOL MANAGER.
//!
//! Files:
//! - engine.rs: the cameras, a worker thread each, latest-wins velocity, presets, fly-to, PATH, LOOK-AT, tallies.
//! - driver.rs: VISCA over IP (Internet Protocol) and Pelco-D drivers (commands out, read-back in).
//! - visca.rs, pelco.rs, freed.rs: the wire formats (FreeD D1 in for position read-back).
//! - profile.rs: the numbers that differ between VISCA (Video System Control Architecture) heads, by model.
//! - api.rs: the HTTP (HyperText Transfer Protocol) replies and bodies; plugin.rs: the host plugin and the IS-12 parameters (cameras past 8 get
//!   theirs when they come).
//! - nmos.rs: the NMOS (Networked Media Open Specifications) IS-04 video senders as a camera list (beside the VISCA scan and the manual add).
//! - tsl_in.rs: TSL (Television Systems Limited) tally in, for a vision mixer that is not the console's.
//! - dmx.rs: the controls and the tally as DMX (Digital Multiplex lighting control) over sACN, for the rigs that take it.
//! - sim.rs: a VISCA over IP camera for the tests and the `ptz-sim` binary.

pub mod api;
pub mod dmx;
pub mod driver;
pub mod engine;
pub mod freed;
mod model_share;
pub mod nmos;
pub mod pelco;
pub mod plugin;
pub mod profile;
pub mod sim;
pub mod tsl_in;
pub mod visca;

pub use plugin::plug;

/// The most cameras, and the highest number of one. Why: each camera has a thread, and every number up to the highest
/// has its parameters (`plugin::declare_cameras`). The parameter `ptz/camera` ends here too.
pub const MOST_CAMERAS: usize = 64;

#[cfg(test)]
mod tests;
