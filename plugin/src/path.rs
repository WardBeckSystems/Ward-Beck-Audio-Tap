// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal paths of the MXL flows.
//!
//! Why: user, 2026-12-06: "in the SDP of all created transmitters I would like the full signal patch explained how it
//! is received... what processes it... etc etc". Why a separate file: the apps that write flows and the AES67
//! transmitters that read the paths must not depend on each other.
//!
//! - Each application that writes MXL flows tells, for each flow that it makes, what feeds the flow and what it does
//!   on the way: a [`Hop`] (its inputs: other flows, or a signal from outside the TAP; then its own processes, in
//!   order).
//! - It registers a lookup with [`provide`]. The lookup answers from the state of the application at the time of the
//!   question.
//! - The AES67 transmitters walk the hops back to the sources ([`chain`]). They print the full path in their SDP
//!   (`a=x-wbs-path`, `a=x-wbs-step`).

use std::sync::Mutex;

/// One input of a flow. Why: a hop has flows and outside signals as inputs.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// Another MXL flow (chain walks its path too)
    Flow(String),
    /// A signal from outside the TAP, in words ("sound card hw:1 inputs 1-2", "AES67 'Studio A' 239.69.1.2:5004")
    Origin(String),
}

/// The hop of one flow: its inputs, then the processes that make the flow from them, in order.
/// Why: each application tells its part of the path with one Hop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hop {
    pub inputs: Vec<Input>,
    /// The processes, in the order in which the signal meets them ("M462 Equalizer: HF +3 dB at 10 kHz")
    pub steps: Vec<String>,
    /// The flow carries nothing by design now (a router output with nothing routed, a place with no live position).
    /// The signal map (GET /api/graph) does not count it as an island or a fault.
    pub idle: bool,
    /// The application that makes the flow, as it declared itself (shape.rs): what other machines see of the flow at
    /// the top of its SDP. None: not declared (or a PipeWire node).
    pub app: Option<crate::shape::AppTag>,
}

impl Hop {
    /// Makes an empty hop. Why: the start of the builder calls.
    pub fn new() -> Hop {
        Hop::default()
    }
    /// Adds an MXL flow as an input (an empty id adds nothing). Why: most hops start from another flow.
    pub fn flow(mut self, id: impl Into<String>) -> Hop {
        let id = id.into();
        if !id.is_empty() {
            self.inputs.push(Input::Flow(id));
        }
        self
    }
    /// Adds a signal from outside the TAP as an input, in words. Why: the start of a path.
    pub fn origin(mut self, what: impl Into<String>) -> Hop {
        self.inputs.push(Input::Origin(what.into()));
        self
    }
    /// Adds one process, in words. Why: the SDP shows each process on its own line.
    pub fn step(mut self, what: impl Into<String>) -> Hop {
        self.steps.push(what.into());
        self
    }
    /// Marks the flow as idle: it carries nothing by design now. Why: the signal map (XTM #25) must tell a flow that
    /// waits for a source from a flow that lost one.
    pub fn idle(mut self) -> Hop {
        self.idle = true;
        self
    }
    /// Adds to the last step the API URL path (with its query) that sets the process to its current state. The
    /// transmitters print it on its own `a=x-wbs-control:<n>` line under the step.
    ///
    /// Why: user, 2026-12-07: "in the SDP … a URL that controls the processor under the values of the processors".
    pub fn control(mut self, api: impl Into<String>) -> Hop {
        if let Some(s) = self.steps.last_mut() {
            s.push(CONTROL);
            s.push_str(&api.into());
        }
        self
    }
}

/// The separator between the words of a step and the API path of its control (Hop::control).
/// Why: a step stays one String. The unit separator never shows in the words.
pub const CONTROL: char = '\u{1F}';

/// Gives the words of a step, without its control. Why: the SDP step line has only the words.
pub fn text_of(step: &str) -> &str {
    step.split(CONTROL).next().unwrap_or(step)
}

/// Gives the control API path of a step ("/api/racks/M462B.2?on=true&…"), if it has one.
/// Why: the transmitters print it on its own line.
pub fn control_of(step: &str) -> Option<&str> {
    step.split_once(CONTROL).map(|(_, c)| c).filter(|c| !c.is_empty())
}

/// The lookup of an application: the hop of a flow that it makes, or None (not one of its flows).
/// Why: `hop` asks each registered lookup in turn.
pub type Provider = fn(&str) -> Option<Hop>;

/// The registered lookups. Why: `provide` adds to it and `hop` reads it.
static PROVIDERS: Mutex<Vec<Provider>> = Mutex::new(Vec::new());

/// Registers the lookup of an application (one time, at plug-in). A second call with the same lookup adds nothing.
/// Why: each application that writes flows calls it.
pub fn provide(p: Provider) {
    let mut v = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|q| std::ptr::fn_addr_eq(*q, p)) {
        v.push(p);
    }
}

/// Gives the hop of `flow`, from the application that makes it: a lookup of this process, else the process that
/// makes the flow (process.rs). Why: `chain` walks the path with it, also through the racks of other processes.
pub fn hop(flow: &str) -> Option<Hop> {
    local_hop(flow).or_else(|| crate::process::remote_hop(flow))
}

/// Gives the hop of `flow` from the lookups of this process only. Why: the host answers another rack's question
/// with it, and must not ask the other racks again.
pub fn local_hop(flow: &str) -> Option<Hop> {
    if flow.starts_with(PW) {
        return link_hop(flow);
    }
    let v = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let own = v.iter().find_map(|p| p(flow)).map(|mut h| {
        // the app that declared the flow (shape.rs), on its hop
        if h.app.is_none() {
            h.app = crate::shape::app_of(flow).map(|a| a.tag());
        }
        h
    });
    // the links into the flow (a card read into it: link(card, "flow:<id>")) are inputs too, so a loop through
    // PipeWire and back into the flow is seen
    match (own, link_hop(flow)) {
        (Some(mut h), Some(l)) => {
            for i in l.inputs {
                if !h.inputs.contains(&i) {
                    h.inputs.push(i);
                }
            }
            h.steps.extend(l.steps);
            Some(h)
        }
        (h, l) => h.or(l),
    }
}

// ── PipeWire and hardware links ──────────────────────────────────────────────────────────────────────────────────
//
// Why: user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal connections", "if that were the
// case this loop would have been prevented" (a headphone feed, parec of a sink's monitor, fell back to the HDMI
// monitor that it played into: a loop that no path described). Each connection that the Tap makes outside MXL (a
// parec | pacat feed, a pw-link, a loopback, a sound card read into a flow or a flow played to a card) is a link, by
// the [`link`] call that makes it. A PipeWire node is a path node `pw:<node.name>` (a sink's monitor is the sink), so
// `chain` and `upstream` walk through PipeWire as through MXL, the transmitters print it in their SDP, and a link
// that would close a loop is refused before it is made. The contract test (host/tests/sdp_paths.rs) fails a crate
// that starts such a connection without `path::link`.

/// The prefix of a PipeWire node as a path node. Why: a node and an MXL flow can have the same name.
pub const PW: &str = "pw:";

/// Gives the path node of PipeWire node or source `name` (`pw:<name>`); a sink's monitor source is its sink, and an
/// id that is already a path node (an MXL flow id is given as `flow:<id>`) is kept.
///
/// Why: parec reads `<sink>.monitor`, which is the sound that goes into `<sink>`: one node, or a loop hides.
pub fn pw(name: &str) -> String {
    if let Some(f) = name.strip_prefix("flow:") {
        return f.to_string();
    }
    if name.starts_with(PW) {
        return name.to_string();
    }
    format!("{PW}{}", name.strip_suffix(".monitor").unwrap_or(name))
}

/// One live link: from a path node to a path node, and what makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkInfo {
    pub id: u64,
    pub from: String,
    pub to: String,
    pub what: String,
}

/// The live links. Why: `link` adds, a `Link` dropped removes, `link_hop` and `links` read.
static LINKS: Mutex<Vec<LinkInfo>> = Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A link while it lives: dropping it (the feed ends, the loopback is unloaded) takes it out of the paths.
#[derive(Debug)]
pub struct Link(u64);

impl Drop for Link {
    fn drop(&mut self) {
        LINKS.lock().unwrap_or_else(|e| e.into_inner()).retain(|l| l.id != self.0);
    }
}

/// Registers a connection that the Tap makes from `from` to `to` (PipeWire node names, `<sink>.monitor`, or
/// `flow:<MXL flow id>`), with what makes it in words ("M475A headphones feed: parec | pacat"). Gives the Link to keep
/// while the connection lives, or the refusal: a link from a node to itself, or one whose source is already fed by
/// its destination (a loop: feedback).
///
/// Why: see the section above. Call it before the connection is made, and do not make it on Err.
pub fn link(from: &str, to: &str, what: impl Into<String>) -> Result<Link, String> {
    let (f, t) = (pw(from), pw(to));
    if f == t {
        return Err(format!("{from} -> {to}: a link into itself (feedback)"));
    }
    if upstream(&f).iter().any(|n| *n == t) {
        return Err(format!("{from} -> {to}: {to} already feeds {from} (a loop: feedback)"));
    }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LINKS.lock().unwrap_or_else(|e| e.into_inner()).push(LinkInfo { id, from: f, to: t, what: what.into() });
    Ok(Link(id))
}

/// Gives the live links. Why: the signal map and the diagnostics show them.
pub fn links() -> Vec<LinkInfo> {
    LINKS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Gives the hop of a PipeWire node: the live links into it, each an input, and what makes them. None: no link of
/// the Tap goes into it (a node of its own, a card: the path stops there, as at an origin).
fn link_hop(node: &str) -> Option<Hop> {
    let into: Vec<LinkInfo> = links().into_iter().filter(|l| l.to == node).collect();
    if into.is_empty() {
        return None;
    }
    let mut h = Hop::new();
    for l in &into {
        h = h.flow(l.from.clone());
    }
    for l in &into {
        h = h.step(format!("{} ({} -> {})", l.what, l.from, l.to));
    }
    Some(h)
}

impl Hop {
    /// Gives the hop as JSON: `{inputs: [{flow} | {origin}], steps, idle}`. Why: a hop goes between processes.
    pub fn json(&self) -> serde_json::Value {
        let inputs: Vec<serde_json::Value> = self
            .inputs
            .iter()
            .map(|i| match i {
                Input::Flow(f) => serde_json::json!({"flow": f}),
                Input::Origin(o) => serde_json::json!({"origin": o}),
            })
            .collect();
        let app = self.app.as_ref().map(|a| serde_json::json!({"name": a.name, "model": a.model, "domain": a.domain, "svg": a.svg}));
        serde_json::json!({"inputs": inputs, "steps": self.steps, "idle": self.idle, "app": app})
    }
    /// Makes a hop from its JSON (`json`). None when it is not a hop. Why: the process that asked reads it.
    pub fn from_json(v: &serde_json::Value) -> Option<Hop> {
        let inputs = v.get("inputs")?.as_array()?;
        let mut h = Hop::new();
        for i in inputs {
            match (i.get("flow").and_then(|x| x.as_str()), i.get("origin").and_then(|x| x.as_str())) {
                (Some(f), _) => h.inputs.push(Input::Flow(f.to_string())),
                (_, Some(o)) => h.inputs.push(Input::Origin(o.to_string())),
                _ => {}
            }
        }
        h.steps = v.get("steps").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        h.idle = v.get("idle").and_then(|b| b.as_bool()).unwrap_or(false);
        h.app = v.get("app").filter(|a| a.is_object()).map(|a| {
            let s = |k: &str| a.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            crate::shape::AppTag { name: s("name"), model: s("model"), domain: s("domain"), svg: s("svg") }
        });
        Some(h)
    }
}

/// The maximum depth that `chain` follows. Why: a path has few hops. This limit only stops a runaway path.
const MAX_DEPTH: usize = 12;
/// The maximum number of steps that `chain` gives. Why: an SDP must stay small.
const MAX_STEPS: usize = 40;

/// Gives the full path of `flow`, source first, each step as one line of plain words. `lookup` gives the hop of a
/// flow. A flow that feeds itself (directly or through a loop) shows one time, and `chain_with` does not follow it
/// again.
///
/// Why: `chain` uses the registered lookups. The tests give their own lookup.
pub fn chain_with(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>) -> Vec<String> {
    let mut out = Vec::new();
    walk(flow, lookup, &mut Vec::new(), &mut Vec::new(), &mut out);
    out.truncate(MAX_STEPS);
    out
}

/// Gives the full path of `flow` from the registered applications. Why: the AES67 transmitters print it in their SDP.
pub fn chain(flow: &str) -> Vec<String> {
    chain_with(flow, &hop)
}

/// Walks the path of `flow` into `out`, depth first.
///
/// - `stack`: the flows on the walk now (a loop meets one of them again).
/// - `done`: the flows that are already in `out` in full (a flow that feeds two branches shows one time).
///
/// Why: chain_with calls it. It calls itself for each input flow.
fn walk(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>, stack: &mut Vec<String>, done: &mut Vec<String>, out: &mut Vec<String>) {
    if out.len() >= MAX_STEPS {
        return;
    }
    if stack.iter().any(|f| f == flow) {
        out.push(format!("(loops back to MXL flow {flow})"));
        return;
    }
    if done.iter().any(|f| f == flow) {
        out.push(format!("MXL flow {flow} (its path above)"));
        return;
    }
    if stack.len() >= MAX_DEPTH {
        out.push(format!("MXL flow {flow} (path not followed further)"));
        return;
    }
    let Some(h) = lookup(flow) else {
        out.push(format!("MXL flow {flow}"));
        done.push(flow.to_string());
        return;
    };
    stack.push(flow.to_string());
    for i in &h.inputs {
        match i {
            Input::Flow(f) => walk(f, lookup, stack, done, out),
            Input::Origin(o) => out.push(format!("Received: {o}")),
        }
    }
    stack.pop();
    // More than one input: the summing point tells which inputs.
    if h.inputs.len() > 1 {
        let names: Vec<String> = h.inputs.iter().map(|i| match i {
            Input::Flow(f) => f.clone(),
            Input::Origin(o) => o.clone(),
        }).collect();
        out.push(format!("Together: {}", names.join(" + ")));
    }
    out.extend(h.steps.iter().cloned());
    out.push(format!("MXL flow {flow}"));
    done.push(flow.to_string());
}

/// Gives every flow id on the path of `flow`: `flow` itself first, then each flow that feeds it, nearest first
/// (depth first), each one time. `lookup` gives the hop of a flow. It stops at a loop and at MAX_DEPTH hops.
///
/// Why: a receiver must refuse a flow that its own outputs feed, also through other applications (COMS.WBSps.ca#2:
/// a turret output sent out on NDI TX and received back on NDI RX). The step text of `chain` does not give the ids.
pub fn upstream_with(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>) -> Vec<String> {
    let mut out = Vec::new();
    collect(flow, lookup, 0, &mut out);
    out
}

/// Gives every flow id on the path of `flow`, from the registered applications (as `upstream_with`).
///
/// Why: the receivers' guards against feedback (COMS) use it. The caller must not hold a lock that a lookup takes.
pub fn upstream(flow: &str) -> Vec<String> {
    upstream_with(flow, &hop)
}

/// Adds `flow` and the flows that feed it to `out`, depth first. A flow that is already in `out` stops the walk.
///
/// Why: upstream_with calls it. It calls itself for each input flow.
fn collect(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>, depth: usize, out: &mut Vec<String>) {
    if flow.is_empty() || out.iter().any(|f| f == flow) {
        return;
    }
    out.push(flow.to_string());
    if depth >= MAX_DEPTH {
        return;
    }
    let Some(h) = lookup(flow) else { return };
    for i in &h.inputs {
        if let Input::Flow(f) = i {
            collect(f, lookup, depth + 1, out);
        }
    }
}

/// Gives text that is safe in an SDP: printable, no line breaks, max. `max` characters.
/// Why: a line break in a step would break the SDP.
pub fn sdp_text(t: &str, max: usize) -> String {
    let t: String = text_of(t).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_link_that_would_close_a_loop_is_refused() {
        use super::{chain, link, links, pw};
        assert_eq!(pw("wbs_hw1.monitor"), "pw:wbs_hw1");
        assert_eq!(pw("flow:wbs-flow-x"), "wbs-flow-x");
        // the headphones feed of the feedback (2026-12-19): the sink's monitor played back into the same sink
        assert!(link("t_hdmi.monitor", "t_hdmi", "feed").is_err());
        let a = link("t_hw1.monitor", "t_hp", "M475A headphones feed").unwrap();
        let b = link("t_hp.monitor", "t_hdmi", "loopback").unwrap();
        // the HDMI back into hw1 would close the loop hw1 -> hp -> hdmi -> hw1
        assert!(link("t_hdmi.monitor", "t_hw1", "feed").is_err());
        let c = chain("pw:t_hdmi");
        assert!(c.iter().any(|s| s.contains("M475A headphones feed")), "{c:?}");
        drop(a);
        // the feed ended: the link is out of the paths, and the other way is free
        assert!(!links().iter().any(|l| l.what == "M475A headphones feed"));
        let d = link("t_hdmi.monitor", "t_hw1", "feed");
        assert!(d.is_ok());
        drop((b, d));
        // a card read into a flow, the flow played to a sink, the sink's monitor back into the card: refused
        let e = link("t_card", "flow:t-flow", "read").unwrap();
        let f = link("flow:t-flow", "t_out", "play").unwrap();
        assert!(link("t_out.monitor", "t_card", "back").is_err());
        drop((e, f));
    }

    use super::*;
    use std::collections::HashMap;

    /// Makes a lookup map from (flow, hop) pairs.
    fn map(v: &[(&str, Hop)]) -> HashMap<String, Hop> {
        v.iter().map(|(k, h)| (k.to_string(), h.clone())).collect()
    }

    #[test]
    fn a_straight_path() {
        let m = map(&[
            ("eq", Hop::new().flow("in").step("M462 Equalizer: HF +3 dB")),
            ("in", Hop::new().origin("sound card hw:1 inputs 1-2").step("Router input 1")),
        ]);
        let c = chain_with("eq", &|f| m.get(f).cloned());
        assert_eq!(c, vec!["Received: sound card hw:1 inputs 1-2", "Router input 1", "MXL flow in", "M462 Equalizer: HF +3 dB", "MXL flow eq"]);
    }

    #[test]
    fn branches_then_the_sum() {
        let m = map(&[("sum", Hop::new().flow("a").origin("tone").step("Summed"))]);
        let c = chain_with("sum", &|f| m.get(f).cloned());
        assert_eq!(c, vec!["MXL flow a", "Received: tone", "Together: a + tone", "Summed", "MXL flow sum"]);
        // A flow that feeds two branches shows one time.
        let d = map(&[
            ("mix", Hop::new().flow("x").flow("y").step("Mix")),
            ("x", Hop::new().flow("src").step("X")),
            ("y", Hop::new().flow("src").step("Y")),
            ("src", Hop::new().origin("mic").step("Pre")),
        ]);
        let c = chain_with("mix", &|f| d.get(f).cloned());
        assert_eq!(c, vec!["Received: mic", "Pre", "MXL flow src", "X", "MXL flow x", "MXL flow src (its path above)", "Y", "MXL flow y", "Together: x + y", "Mix", "MXL flow mix"]);
    }

    #[test]
    fn a_loop_is_said_once() {
        let m = map(&[("a", Hop::new().flow("b").step("A")), ("b", Hop::new().flow("a").step("B"))]);
        let c = chain_with("a", &|f| m.get(f).cloned());
        assert_eq!(c, vec!["(loops back to MXL flow a)", "B", "MXL flow b", "A", "MXL flow a"]);
        let s = map(&[("s", Hop::new().flow("s").step("self"))]);
        assert_eq!(chain_with("s", &|f| s.get(f).cloned()).len(), 3);
    }

    #[test]
    fn unknown_flows_and_runaways_stop() {
        assert_eq!(chain_with("x", &|_| None), vec!["MXL flow x"]);
        // An endless line of new flows: the depth and step limits stop it.
        let c = chain_with("f0", &|f| Some(Hop::new().flow(format!("{f}0")).step("pass")));
        assert!(c.len() <= MAX_STEPS && !c.is_empty());
    }

    #[test]
    fn upstream_gives_each_flow_once() {
        // Three hops and a loop back to the start: each flow shows one time, the walk stops.
        let m = map(&[
            ("rx", Hop::new().flow("tx").step("NDI RX")),
            ("tx", Hop::new().flow("out").origin("x").step("NDI TX")),
            ("out", Hop::new().flow("rx").flow("mic").step("COMS")),
        ]);
        assert_eq!(upstream_with("rx", &|f| m.get(f).cloned()), vec!["rx", "tx", "out", "mic"]);
        assert_eq!(upstream_with("x", &|_| None), vec!["x"]);
        // An endless line of new flows: the depth limit stops it.
        let c = upstream_with("f", &|f| Some(Hop::new().flow(format!("{f}0"))));
        assert_eq!(c.len(), MAX_DEPTH + 1);
    }

    #[test]
    fn sdp_safe() {
        assert_eq!(sdp_text("a\r\nb\tc  d", 100), "a b c d");
        assert_eq!(sdp_text("abcdef", 3), "abc");
    }
}
