// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ptz-sim: a VISCA over IP camera on the bench, for a console to drive without a robotic head.
//!
//! Usage: `ptz-sim [bind] [--model name] [--pedestal] [--freed host:port[/id]]`
//!   --model     answer as one of the heads in profile.rs (default standard)
//!   bind        where to answer (default 0.0.0.0:52381)
//!   --pedestal  answer the WBS PED / DOLLY extension (the PED / DOLLY module shows its faders)
//!   --freed     send FreeD D1 of its position to host:port, camera id (default 1), 50 times a second
//! It prints where it points once a second. Add it on the console: POST /api/ptz {"add": {"address": "127.0.0.1"}}.

use std::time::Duration;
use wbs_ptz::profile::Profile;
use wbs_ptz::sim::Sim;

/// Starts the simulator and prints its pose until killed.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let bind = args.iter().find(|a| !a.starts_with("--") && a.contains(':')).cloned().unwrap_or_else(|| "0.0.0.0:52381".into());
    let pedestal = args.iter().any(|a| a == "--pedestal");
    let sim = match Sim::start(&bind, pedestal) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ptz-sim: {bind}: {e}");
            std::process::exit(1);
        }
    };
    if let Some(place) = args.iter().position(|argument| argument == "--model") {
        match args.get(place + 1).and_then(|name| Profile::parse(name)) {
            Some(profile) => sim.state().profile = profile,
            None => {
                eprintln!("ptz-sim: --model wants one of {}", wbs_ptz::profile::ALL.map(|profile| profile.name).join(", "));
                std::process::exit(1);
            }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--freed") {
        let spec = args.get(i + 1).cloned().unwrap_or_default();
        let (to, id) = spec.split_once('/').map_or((spec.as_str(), "1"), |(a, b)| (a, b));
        match to.parse() {
            Ok(a) => sim.state().freed_to = Some((a, id.parse().unwrap_or(1))),
            Err(_) => eprintln!("ptz-sim: --freed wants host:port[/id], not {spec}"),
        }
    }
    println!("ptz-sim: VISCA over IP on {}{}", sim.addr(), if pedestal { " with a pedestal and a track" } else { "" });
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let s = sim.state();
        println!(
            "pan {:7.1}°  tilt {:6.1}°  zoom {:5.1}%  focus {:5.1}%  iris f/{:<4}  AF {}  AE {}{}",
            s.pan,
            s.tilt,
            s.zoom / wbs_ptz::visca::ZOOM_MAX * 100.0,
            wbs_ptz::visca::focus_percent(s.profile, s.focus.round() as u16),
            wbs_ptz::visca::iris_to_f(s.iris),
            if s.autofocus { "on" } else { "off" },
            if s.autoiris { "on" } else { "off" },
            if s.pedestal { format!("  ped {:.0} mm  dolly {:.0} mm", s.ped_mm, s.dolly_mm) } else { String::new() },
        );
    }
}
