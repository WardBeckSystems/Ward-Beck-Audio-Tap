// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! DMX (Digital Multiplex lighting control) out of the PTZ (Pan-Tilt-Zoom) controls, sent as sACN (ANSI (American National
//! Standards Institute) E1.31), for the rigs that take DMX: pedestals, dollies, tracks and heads.
//!
//! Why: the user, 2026-12-29: `add pedestal and dolly as faders … they can be send as tally control as well as DMX,
//! a lot of PTZ rigs can be dmx`.
//!
//! The patch: camera n (1 … ) takes 8 slots from `address + (n − 1) × 8` in one universe.
//!
//! | Slot | Carries | Value |
//! |---|---|---|
//! | 1 PAN, 2 TILT, 3 ZOOM, 4 FOCUS, 5 pedestal, 6 DOLLY | the speed the control asks for | 128 still, 1 full one way, 255 full the other |
//! | 7 IRIS | the aperture | 0 … 255 from open to shut |
//! | 8 TALLY | the tally lamp | 255 programme, 128 preview, 0 dark |
//!
//! A speed that no control refreshed within the deadman time goes back to still, as on a VISCA (Video System Control
//! Architecture) head. OFF until someone turns it on.

use crate::engine::{Engine, DEADMAN};
use crate::visca::{APERTURE_OPEN, APERTURE_SHUT};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The slots of one camera.
pub const SLOTS: usize = 8;
/// The last start address that leaves room for one camera.
const ADDRESS_MAXIMUM: usize = 512 - SLOTS + 1;

/// The output settings (kept in ptz.json).
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub enabled: bool,
    pub universe: u16,
    pub address: usize,
    /// "" = sACN multicast, else one IPv4 (Internet Protocol version 4) address
    pub destination: String,
}

impl Default for Output {
    fn default() -> Output {
        Output { enabled: false, universe: 201, address: 1, destination: String::new() }
    }
}

impl Output {
    /// The settings as the API (Application Programming Interface) and the settings file give them.
    pub fn json(&self) -> Value {
        json!({"enabled": self.enabled, "universe": self.universe, "address": self.address, "destination": self.destination})
    }

    /// Gives these settings with what `asked` changes. A value that cannot be used is refused, and nothing changes.
    pub fn changed(&self, asked: &Value) -> Result<Output, String> {
        let mut output = self.clone();
        if let Some(on) = asked.get("enabled") {
            output.enabled = on.as_bool().unwrap_or_else(|| on.as_f64().is_some_and(|number| number != 0.0));
        }
        if let Some(universe) = asked.get("universe").and_then(Value::as_u64) {
            let universe = u16::try_from(universe).ok().filter(|universe| wbs_sacn::valid_universe(*universe));
            output.universe = universe.ok_or("dmx universe: 1 … 63999")?;
        }
        if let Some(address) = asked.get("address").and_then(Value::as_u64) {
            output.address = Some(address as usize).filter(|address| (1..=ADDRESS_MAXIMUM).contains(address)).ok_or("dmx address: 1 … 505")?;
        }
        if let Some(destination) = asked.get("destination").and_then(Value::as_str) {
            wbs_sacn::Destination::parse(destination.trim())?;
            output.destination = destination.trim().to_string();
        }
        Ok(output)
    }
}

/// A speed −1 … 1 as a slot: 128 is still.
fn speed_slot(speed: f64) -> u8 {
    (128.0 + speed.clamp(-1.0, 1.0) * 127.0).round() as u8
}

/// Gives the universe's slots at time `now`. A camera that does not fit in the universe is left out.
pub fn frame(engine: &Engine, output: &Output, now: Instant) -> [u8; 512] {
    let mut slots = [0u8; 512];
    for camera in engine.cameras() {
        let number = camera.configuration().number as usize;
        let at = output.address - 1 + number.saturating_sub(1) * SLOTS;
        if number == 0 || at + SLOTS > slots.len() {
            continue;
        }
        let live = camera.live();
        let fresh = live.asked_at.is_some_and(|asked| now.saturating_duration_since(asked) <= DEADMAN);
        let want = if fresh { live.want } else { Default::default() };
        let speeds = [want.pan * live.rate, want.tilt * live.rate, want.zoom, want.focus, want.pedestal, want.dolly];
        for (slot, speed) in slots[at..at + speeds.len()].iter_mut().zip(speeds) {
            *slot = speed_slot(speed);
        }
        let aperture = live.readback.iris.map_or(0.0, |iris| (iris - APERTURE_OPEN) / (APERTURE_SHUT - APERTURE_OPEN));
        slots[at + 6] = (aperture.clamp(0.0, 1.0) * 255.0).round() as u8;
        slots[at + 7] = if live.programme { 255 } else if live.preview { 128 } else { 0 };
    }
    slots
}

/// Sends the frame while the output is on. It returns when the Audio Tap shuts down, with its stream terminated.
fn send(engine: Arc<Engine>) {
    let mut sender: Option<wbs_sacn::Sender> = None;
    let identifier = wbs_sacn::Cid::random();
    let folder = wbs_log::log_path().parent().map(std::path::Path::to_path_buf).unwrap_or_default();
    // the universe this source sends, so that the meters' output keeps off it (Ward-Beck-Audio-Tap#85)
    let mut claim = wbs_sacn::Claim::new(&folder, "ptz");
    while !wbs_common::is_shutting_down() {
        let output = engine.dmx();
        let destination = wbs_sacn::Destination::parse(&output.destination).ok().filter(|_| output.enabled && wbs_common::profile::refuse_transmit().is_none());
        let Some(destination) = destination else {
            if let Some(mut stopped) = sender.take() {
                stopped.terminate_all();
            }
            claim.release();
            std::thread::sleep(Duration::from_millis(250));
            continue;
        };
        if sender.is_none() {
            sender = wbs_sacn::Sender::new(identifier, "WBS PTZ", destination).ok();
        }
        let Some(transmitter) = sender.as_mut() else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        transmitter.set_destination(destination);
        for universe in transmitter.universes() {
            if universe != output.universe {
                let _ = transmitter.terminate(universe);
            }
        }
        let now = Instant::now();
        claim.hold(&[output.universe], now);
        if let Err(error) = transmitter.offer(output.universe, &frame(&engine, &output, now), now).and_then(|_| transmitter.announce(now)) {
            wbs_log::log_limited(wbs_log::Level::Warn, "ptz", "dmx", Duration::from_secs(60), &format!("universe {}: {error}", output.universe));
        }
        std::thread::sleep(wbs_sacn::MINIMUM_INTERVAL);
    }
    claim.release();
    if let Some(mut stopped) = sender {
        stopped.terminate_all();
    }
}

/// Starts the send thread (idle while the output is off).
pub fn start(engine: Arc<Engine>) {
    // held until the stream is terminated: the exit waits (Ward-Beck-Audio-Tap#120)
    let hold = wbs_common::exit_hold::hold_exit();
    wbs_plugin::spawn_named("ptz-dmx", move || {
        send(engine);
        drop(hold);
    });
}
