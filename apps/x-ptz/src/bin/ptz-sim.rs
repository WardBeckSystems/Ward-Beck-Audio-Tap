// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ptz-sim: a VISCA (Video System Control Architecture) over IP (Internet Protocol) camera on the bench, for a console to drive without a robotic head.
//!
//! Usage: `ptz-sim [bind] [--model name] [--pedestal] [--freed host:port[/id]]`
//!   --model     answer as one of the heads in profile.rs (default standard)
//!   bind        where to answer (default 0.0.0.0:52381)
//!   --pedestal  answer the WBS (Ward-Beck Systems) `PED` / `DOLLY` extension (the `PED` / `DOLLY` module shows its faders)
//!   --freed     send FreeD D1 of its position to host:port, camera id (default 1), 50 times a second
//! It prints where it points once a second. Add it on the console: POST /api/ptz {"add": {"address": "127.0.0.1"}}.

use std::time::Duration;
use wbs_ptz::profile::Profile;
use wbs_ptz::sim::Sim;

/// Starts the simulator and prints its pose until killed.
fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let bind = arguments.iter().find(|argument| !argument.starts_with("--") && argument.contains(':')).cloned().unwrap_or_else(|| "0.0.0.0:52381".into());
    let pedestal = arguments.iter().any(|argument| argument == "--pedestal");
    let sim = match Sim::start(&bind, pedestal) {
        Ok(state) => state,
        Err(error) => {
            eprintln!("ptz-sim: {bind}: {error}");
            std::process::exit(1);
        }
    };
    if let Some(place) = arguments.iter().position(|argument| argument == "--model") {
        match arguments.get(place + 1).and_then(|name| Profile::parse(name)) {
            Some(profile) => sim.state().profile = profile,
            None => {
                eprintln!("ptz-sim: --model wants one of {}", wbs_ptz::profile::ALL.map(|profile| profile.name).join(", "));
                std::process::exit(1);
            }
        }
    }
    if let Some(place) = arguments.iter().position(|argument| argument == "--freed") {
        let specification = arguments.get(place + 1).cloned().unwrap_or_default();
        let (to, id) = specification.split_once('/').map_or((specification.as_str(), "1"), |(argument, camera_id)| (argument, camera_id));
        match to.parse() {
            Ok(argument) => sim.state().freed_to = Some((argument, id.parse().unwrap_or(1))),
            Err(_) => eprintln!("ptz-sim: --freed wants host:port[/id], not {specification}"),
        }
    }
    println!("ptz-sim: VISCA over IP on {}{}", sim.address(), if pedestal { " with a pedestal and a track" } else { "" });
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let state = sim.state();
        println!(
            "pan {:7.1}°  tilt {:6.1}°  zoom {:5.1}%  focus {:5.1}%  iris f/{:<4}  AF {}  AE {}{}",
            state.pan,
            state.tilt,
            state.zoom / wbs_ptz::visca::ZOOM_MAXIMUM * 100.0,
            wbs_ptz::visca::focus_percent(state.profile, state.focus.round() as u16),
            wbs_ptz::visca::iris_to_aperture(state.iris),
            if state.autofocus { "on" } else { "off" },
            if state.autoiris { "on" } else { "off" },
            if state.pedestal { format!("  ped {:.0} mm  dolly {:.0} mm", state.pedestal_millimetres, state.dolly_millimetres) } else { String::new() },
        );
    }
}
