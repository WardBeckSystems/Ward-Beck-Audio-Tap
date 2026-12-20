// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The applications on the machine declare themselves: their name, their model number and their DOMAIN, and each
//! domain has a SHAPE of itself, an emblem built from simple parts (a centre and a ring of petals) the way a broadcast
//! gem is built. It is the top level that other machines see of a flow: the AES67 SDP prints it at the session level,
//! above the path (`a=x-wbs-app`, `a=x-wbs-shape` with the SVG), and the NMOS senders tag it. Audio within the machine
//! does not need it (MXL readers never look at it).
//!
//! Why: user, 2026-12-19: "make each domain declare a shape of itself", "I want the domains to look like the CBC
//! logo", "I want that SVG in the sdp", "the intercom, the console, the timers are all different domains", "the
//! applications on the machine should declare themselves", "it's sort of the top level to other machines", "it could
//! be filtered out completely for the audio within the same machine".
//!
//! - An application calls [`declare`] once at plug-in with its [`App`]: which flows are its own (id prefixes), its
//!   name, its model and its [`Domain`].
//! - `path::local_hop` puts the app of the flow on the hop (`Hop::app`), so it crosses processes with the path.
//! - The contract test (host/tests/sdp_paths.rs) fails a crate that makes MXL flows and declares no app.

use std::sync::Mutex;

/// The domains: the buckets of the console (the XTM's footer groups). Each has its own shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Inputs,
    Outputs,
    Console,
    Summing,
    Placement,
    Processing,
    Mixers,
    Effects,
    Monitoring,
    Intercom,
    Turrets,
    Panels,
    Timing,
    Capture,
    Playout,
    Moip,
    Mxl,
    Nmos,
    Control,
    Tones,
    Analyzers,
    Logic,
}

/// The part that a petal of a shape is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Petal {
    /// A half disc, its round side out
    Half,
    /// A quarter disc
    Quarter,
    /// A rounded bar, pointing out
    Bar,
    /// A square, turned to point out
    Diamond,
    /// A disc
    Dot,
    /// A triangle, pointing out
    Wedge,
}

impl Domain {
    /// Gives the domain's name, as the console's bucket says it.
    pub fn name(self) -> &'static str {
        use Domain::*;
        match self {
            Inputs => "INPUTS",
            Outputs => "OUTPUTS",
            Console => "CONSOLE",
            Summing => "SUMMING",
            Placement => "PLACEMENT",
            Processing => "PROCESSING",
            Mixers => "MIXERS",
            Effects => "EFFECTS",
            Monitoring => "MONITORING",
            Intercom => "INTERCOM",
            Turrets => "TURRETS",
            Panels => "PANELS",
            Timing => "TIMING",
            Capture => "CAPTURE",
            Playout => "PLAYOUT",
            Moip => "MOIP",
            Mxl => "MXL",
            Nmos => "NMOS",
            Control => "CONTROL",
            Tones => "TONES",
            Analyzers => "ANALYZERS",
            Logic => "LOGIC",
        }
    }

    /// Gives the shape of the domain: its petals (how many, which part) and its colour. No two domains are alike.
    ///
    /// Why: a domain is known by its shape at a glance, as a network's gem is (the count and the part tell it; the
    /// colour helps).
    pub fn shape(self) -> (u8, Petal, &'static str) {
        use Domain::*;
        use Petal::*;
        match self {
            Inputs => (4, Half, "#2e9e5b"),
            Outputs => (4, Wedge, "#d0532f"),
            Console => (8, Half, "#e8432e"),
            Summing => (6, Quarter, "#f08a24"),
            Placement => (5, Diamond, "#9a6ad8"),
            Processing => (6, Bar, "#4a8fe0"),
            Mixers => (8, Bar, "#f3b13a"),
            Effects => (7, Dot, "#c04fb8"),
            Monitoring => (3, Half, "#3fb6c8"),
            Intercom => (6, Half, "#4fbf4a"),
            Turrets => (5, Half, "#7bc043"),
            Panels => (4, Diamond, "#8d9095"),
            Timing => (12, Bar, "#d62c2c"),
            Capture => (3, Wedge, "#b5472b"),
            Playout => (5, Wedge, "#e07a1f"),
            Moip => (8, Dot, "#2f7fd0"),
            Mxl => (8, Quarter, "#1f5fa8"),
            Nmos => (6, Diamond, "#3a6fb0"),
            Control => (4, Bar, "#6b7480"),
            Tones => (10, Dot, "#cfa63c"),
            Analyzers => (12, Dot, "#4ab0a0"),
            Logic => (3, Diamond, "#7b4a24"),
        }
    }

    /// Gives the SVG of the domain's shape: a 100 × 100 emblem, a disc in the centre and its petals round it, in one
    /// colour, one line (it goes on one SDP line).
    pub fn svg(self) -> String {
        let (n, petal, col) = self.shape();
        let mut parts = String::new();
        for i in 0..n {
            let a = 360.0 * i as f64 / n as f64;
            let p = match petal {
                Petal::Half => "<path d=\"M-11 -22A11 11 0 0 1 11 -22Z\" transform=\"translate(0 -8)\"/>".to_string(),
                Petal::Quarter => "<path d=\"M-10 -20L-10 -38A18 18 0 0 1 8 -20Z\"/>".to_string(),
                Petal::Bar => "<rect x=\"-4\" y=\"-42\" width=\"8\" height=\"18\" rx=\"4\"/>".to_string(),
                Petal::Diamond => "<rect x=\"-7\" y=\"-7\" width=\"14\" height=\"14\" transform=\"translate(0 -31) rotate(45)\"/>".to_string(),
                Petal::Dot => "<circle cy=\"-32\" r=\"7\"/>".to_string(),
                Petal::Wedge => "<path d=\"M-10 -21L0 -42L10 -21Z\"/>".to_string(),
            };
            parts.push_str(&format!("<g transform=\"rotate({a:.1})\">{p}</g>"));
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-50 -50 100 100\" aria-label=\"{}\"><g fill=\"{col}\"><circle r=\"12\"/>{parts}</g></svg>",
            self.name()
        )
    }
}

/// An application of the machine, as it declares itself.
#[derive(Debug)]
pub struct App {
    /// Its name ("COMS", "FADERS")
    pub name: &'static str,
    /// Its model number ("M451")
    pub model: &'static str,
    /// Its domain
    pub domain: Domain,
    /// The beginnings of the ids of the MXL flows that it makes ("wbs-coms-")
    pub flows: &'static [&'static str],
}

/// What a hop says of the app of its flow: name, model, domain name and the domain's SVG. Why: it crosses processes
/// in the hop's JSON, and the transmitters print it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppTag {
    pub name: String,
    pub model: String,
    pub domain: String,
    pub svg: String,
}

impl App {
    /// Gives the tag of the app. Why: path::local_hop puts it on the hop.
    pub fn tag(&self) -> AppTag {
        AppTag { name: self.name.into(), model: self.model.into(), domain: self.domain.name().into(), svg: self.domain.svg() }
    }
}

/// The apps declared in this process.
static APPS: Mutex<Vec<&'static App>> = Mutex::new(Vec::new());

/// Declares an application (once, at plug-in; a second call with the same app adds nothing).
///
/// Why: see the file comment. Each application that makes MXL flows calls it.
pub fn declare(app: &'static App) {
    let mut v = APPS.lock().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|a| std::ptr::eq(*a, app)) {
        v.push(app);
    }
}

/// Gives the app declared in this process that makes `flow` (the longest prefix wins), or None.
pub fn app_of(flow: &str) -> Option<&'static App> {
    let v = APPS.lock().unwrap_or_else(|e| e.into_inner());
    v.iter()
        .flat_map(|a| a.flows.iter().filter(|p| flow.starts_with(**p)).map(move |p| (p.len(), *a)))
        .max_by_key(|(n, _)| *n)
        .map(|(_, a)| a)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Domain; 22] = {
        use Domain::*;
        [Inputs, Outputs, Console, Summing, Placement, Processing, Mixers, Effects, Monitoring, Intercom, Turrets, Panels, Timing, Capture, Playout, Moip, Mxl, Nmos, Control, Tones, Analyzers, Logic]
    };

    #[test]
    fn every_domain_has_a_shape_of_its_own() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                let (sa, sb) = (a.shape(), b.shape());
                assert!((sa.0, sa.1) != (sb.0, sb.1), "{} and {} have the same shape", a.name(), b.name());
            }
            let s = a.svg();
            assert!(s.starts_with("<svg") && s.ends_with("</svg>") && !s.contains('\n') && s.len() < 2000, "{s}");
        }
    }

    #[test]
    fn an_app_owns_its_flows() {
        static COMS: App = App { name: "COMS", model: "M451", domain: Domain::Intercom, flows: &["wbs-coms-"] };
        static TURRET: App = App { name: "TURRET", model: "M7886", domain: Domain::Turrets, flows: &["wbs-coms-stn"] };
        declare(&COMS);
        declare(&TURRET);
        assert_eq!(app_of("wbs-coms-aux4").unwrap().name, "COMS");
        assert_eq!(app_of("wbs-coms-stn2").unwrap().name, "TURRET", "the longer prefix wins");
        assert!(app_of("wbs-faders-master").is_none());
        assert_eq!(COMS.tag().domain, "INTERCOM");
    }
}
