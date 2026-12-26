// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal paths of the MXL (Media eXchange Layer) flows.
//!
//! Why: user, 2026-12-06: "in the SDP (Session Description Protocol) of all created transmitters I would like the full
//! signal patch explained how it is received... what processes it...". Why a separate file: the apps that write flows and the AES67
//! transmitters that read the paths must not depend on each other.
//!
//! - Each application that writes MXL flows tells, for each flow that it makes, what feeds the flow and what it does
//!   on the way: a [`Hop`] (its inputs: other flows, or a signal from outside the TAP; then its own processes, in
//!   order).
//! - It registers a lookup with [`provide`]. The lookup answers from the state of the application at the time of the
//!   question.
//! - The AES67 transmitters walk the hops back to the sources ([`chain`]). They print the full path in their SDP
//!   (`a=x-wbs-path`, `a=x-wbs-step`).

use std::collections::HashSet;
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
    /// Marks the flow as idle: it carries nothing by design now. Why: the signal map (XTM (Ward-Beck XTM console) #25) must tell a flow that
    /// waits for a source from a flow that lost one.
    pub fn idle(mut self) -> Hop {
        self.idle = true;
        self
    }
    /// Adds to the last step the API (Application Programming Interface) URL (Uniform Resource Locator) path (with its
    /// query) that sets the process to its current state. The
    /// transmitters print it on its own `a=x-wbs-control:<n>` line under the step.
    ///
    /// Why: user, 2026-12-07: "in the SDP … a URL that controls the processor under the values of the processors".
    pub fn control(mut self, api: impl Into<String>) -> Hop {
        if let Some(step) = self.steps.last_mut() {
            step.push(CONTROL);
            step.push_str(&api.into());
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
    step.split_once(CONTROL).map(|(_, control)| control).filter(|control| !control.is_empty())
}

/// The lookup of an application: the hop of a flow that it makes, or None (not one of its flows).
/// Why: `hop` asks each registered lookup in turn.
pub type Provider = fn(&str) -> Option<Hop>;

/// The registered lookups. Why: `provide` adds to it and `hop` reads it.
static PROVIDERS: Mutex<Vec<Provider>> = Mutex::new(Vec::new());

/// Registers the lookup of an application (one time, at plug-in). A second call with the same lookup adds nothing.
/// Why: each application that writes flows calls it.
pub fn provide(provider: Provider) {
    let mut providers = PROVIDERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if !providers.iter().any(|registered| std::ptr::fn_addr_eq(*registered, provider)) {
        providers.push(provider);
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
    if flow.starts_with(PIPEWIRE_PREFIX) {
        return link_hop(flow);
    }
    let providers = PROVIDERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    let own = providers.iter().find_map(|provider| provider(flow)).map(|mut hop| {
        // the app that declared the flow (shape.rs), on its hop
        if hop.app.is_none() {
            hop.app = crate::shape::app_of(flow).map(|app| app.tag());
        }
        hop
    });
    // the links into the flow (a card read into it: link(card, "flow:<id>")) are inputs too, so a loop through
    // PipeWire and back into the flow is seen
    match (own, link_hop(flow)) {
        (Some(mut hop), Some(linked)) => {
            for input in linked.inputs {
                if !hop.inputs.contains(&input) {
                    hop.inputs.push(input);
                }
            }
            hop.steps.extend(linked.steps);
            Some(hop)
        }
        (hop, linked) => hop.or(linked),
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
pub const PIPEWIRE_PREFIX: &str = "pw:";

/// Gives the path node of PipeWire node or source `name` (`pw:<name>`); a sink's monitor source is its sink, and an
/// id that is already a path node (an MXL flow id is given as `flow:<id>`) is kept.
///
/// Why: parec reads `<sink>.monitor`, which is the sound that goes into `<sink>`: one node, or a loop hides.
pub fn pipewire_node(name: &str) -> String {
    if let Some(flow) = name.strip_prefix("flow:") {
        return flow.to_string();
    }
    if name.starts_with(PIPEWIRE_PREFIX) {
        return name.to_string();
    }
    format!("{PIPEWIRE_PREFIX}{}", name.strip_suffix(".monitor").unwrap_or(name))
}

/// One live link: from a path node to a path node, and what makes it.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveLink {
    pub id: u64,
    pub from: String,
    pub to: String,
    pub what: String,
}

/// The live links. Why: `link` adds, a `Link` dropped removes, `link_hop` and `links` read.
static LINKS: Mutex<Vec<LiveLink>> = Mutex::new(Vec::new());
/// The id of the next link. It changes only while LINKS is locked, together with the push, so `link` sees from it
/// that a link was added after its loop check started. Why: two links made at the same time must not close a loop.
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A link while it lives: dropping it (the feed ends, the loopback is unloaded) takes it out of the paths.
#[derive(Debug)]
pub struct Link(u64);

impl Drop for Link {
    fn drop(&mut self) {
        LINKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|live| live.id != self.0);
    }
}

/// Registers a connection that the Tap makes from `from` to `to` (PipeWire node names, `<sink>.monitor`, or
/// `flow:<MXL flow id>`), with what makes it in words ("M475A headphones feed: parec | pacat"). Gives the Link to keep
/// while the connection lives, or the refusal: a link from a node to itself, or one whose source is already fed by
/// its destination (a loop: feedback).
///
/// The loop check and the push count as one operation: when another link was added while the check walked, the check
/// is done again. LINKS is not locked during the walk, because the walk calls the lookups of the applications, which
/// take their own locks. A removed link cannot close a loop, so it does not start the check again.
///
/// Why: see the section above. Call it before the connection is made, and do not make it on Err.
pub fn link(from: &str, to: &str, what: impl Into<String>) -> Result<Link, String> {
    let (from_node, to_node) = (pipewire_node(from), pipewire_node(to));
    if from_node == to_node {
        return Err(format!("{from} -> {to}: a link into itself (feedback)"));
    }
    loop {
        let next_at_check = NEXT.load(std::sync::atomic::Ordering::SeqCst);
        if upstream(&from_node).contains(&to_node) {
            return Err(format!("{from} -> {to}: {to} already feeds {from} (a loop: feedback)"));
        }
        let mut live_links = LINKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if NEXT.load(std::sync::atomic::Ordering::SeqCst) != next_at_check {
            continue;
        }
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        live_links.push(LiveLink { id, from: from_node, to: to_node, what: what.into() });
        return Ok(Link(id));
    }
}

/// Gives the live links. Why: the signal map and the diagnostics show them.
pub fn links() -> Vec<LiveLink> {
    LINKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// Gives the hop of a PipeWire node: the live links into it, each an input, and what makes them. None: no link of
/// the Tap goes into it (a node of its own, a card: the path stops there, as at an origin).
fn link_hop(node: &str) -> Option<Hop> {
    let into: Vec<LiveLink> = links().into_iter().filter(|live| live.to == node).collect();
    if into.is_empty() {
        return None;
    }
    let mut hop = Hop::new();
    for live in &into {
        hop = hop.flow(live.from.clone());
    }
    for live in &into {
        hop = hop.step(format!("{} ({} -> {})", live.what, live.from, live.to));
    }
    Some(hop)
}

impl Hop {
    /// Gives the hop as JSON (JavaScript Object Notation): `{inputs: [{flow} | {origin}], steps, idle}`. Why: a hop goes between processes.
    pub fn json(&self) -> serde_json::Value {
        let inputs: Vec<serde_json::Value> = self
            .inputs
            .iter()
            .map(|input| match input {
                Input::Flow(flow) => serde_json::json!({"flow": flow}),
                Input::Origin(origin) => serde_json::json!({"origin": origin}),
            })
            .collect();
        let app = self.app.as_ref().map(|app| serde_json::json!({"name": app.name, "model": app.model, "domain": app.domain, "svg": app.svg}));
        serde_json::json!({"inputs": inputs, "steps": self.steps, "idle": self.idle, "app": app})
    }
    /// Makes a hop from its JSON (`json`). None when it is not a hop. Why: the process that asked reads it.
    pub fn from_json(json: &serde_json::Value) -> Option<Hop> {
        let inputs = json.get("inputs")?.as_array()?;
        let mut hop = Hop::new();
        for input in inputs {
            match (input.get("flow").and_then(|value| value.as_str()), input.get("origin").and_then(|value| value.as_str())) {
                (Some(flow), _) => hop.inputs.push(Input::Flow(flow.to_string())),
                (_, Some(origin)) => hop.inputs.push(Input::Origin(origin.to_string())),
                _ => {}
            }
        }
        hop.steps = json
            .get("steps")
            .and_then(|steps| steps.as_array())
            .map(|steps| steps.iter().filter_map(|step| step.as_str().map(String::from)).collect())
            .unwrap_or_default();
        hop.idle = json.get("idle").and_then(|idle| idle.as_bool()).unwrap_or(false);
        hop.app = json.get("app").filter(|app| app.is_object()).map(|app| {
            let text_of = |key: &str| app.get(key).and_then(|value| value.as_str()).unwrap_or("").to_string();
            crate::shape::AppTag { name: text_of("name"), model: text_of("model"), domain: text_of("domain"), svg: text_of("svg") }
        });
        Some(hop)
    }
}

/// The maximum depth that `chain` prints. Why: an SDP must stay small. The loop checks (`upstream`) have no limit.
const MAXIMUM_DEPTH: usize = 12;
/// The maximum number of steps that `chain` gives. Why: an SDP must stay small.
const MAXIMUM_STEPS: usize = 40;

/// Gives the full path of `flow`, source first, each step as one line of plain words. `lookup` gives the hop of a
/// flow. A flow that feeds itself (directly or through a loop) shows one time, and `chain_with` does not follow it
/// again.
///
/// Why: `chain` uses the registered lookups. The tests give their own lookup.
pub fn chain_with(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>) -> Vec<String> {
    let mut out = Vec::new();
    walk(flow, lookup, &mut Vec::new(), &mut Vec::new(), &mut out);
    out.truncate(MAXIMUM_STEPS);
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
    if out.len() >= MAXIMUM_STEPS {
        return;
    }
    if stack.iter().any(|on_walk| on_walk == flow) {
        out.push(format!("(loops back to MXL flow {flow})"));
        return;
    }
    if done.iter().any(|walked| walked == flow) {
        out.push(format!("MXL flow {flow} (its path above)"));
        return;
    }
    if stack.len() >= MAXIMUM_DEPTH {
        out.push(format!("MXL flow {flow} (path not followed further)"));
        return;
    }
    let Some(hop) = lookup(flow) else {
        out.push(format!("MXL flow {flow}"));
        done.push(flow.to_string());
        return;
    };
    stack.push(flow.to_string());
    for input in &hop.inputs {
        match input {
            Input::Flow(input_flow) => walk(input_flow, lookup, stack, done, out),
            Input::Origin(origin) => out.push(format!("Received: {origin}")),
        }
    }
    stack.pop();
    // More than one input: the summing point tells which inputs.
    if hop.inputs.len() > 1 {
        let names: Vec<String> = hop.inputs.iter().map(|input| match input {
            Input::Flow(input_flow) => input_flow.clone(),
            Input::Origin(origin) => origin.clone(),
        }).collect();
        out.push(format!("Together: {}", names.join(" + ")));
    }
    out.extend(hop.steps.iter().cloned());
    out.push(format!("MXL flow {flow}"));
    done.push(flow.to_string());
}

/// Gives every flow id on the path of `flow`: `flow` itself first, then each flow that feeds it, nearest first
/// (depth first), each one time. `lookup` gives the hop of a flow. It follows the whole path, however long: a flow
/// that was seen is not followed again, so a loop ends the walk.
///
/// Why: a receiver must refuse a flow that its own outputs feed, also through other applications (COMS.WBSps.ca#2:
/// a turret output sent out on the NDI (Network Device Interface) transmitter and received back on the NDI receiver). The step text of `chain` does not give the ids.
pub fn upstream_with(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // a list and not a recursion: a long path must not overflow the thread's call stack
    let mut to_visit = vec![flow.to_string()];
    while let Some(visiting) = to_visit.pop() {
        if visiting.is_empty() || !seen.insert(visiting.clone()) {
            continue;
        }
        if let Some(hop) = lookup(&visiting) {
            // in reverse, so that the first input is visited first
            to_visit.extend(hop.inputs.into_iter().rev().filter_map(|input| match input {
                Input::Flow(input_flow) => Some(input_flow),
                Input::Origin(_) => None,
            }));
        }
        out.push(visiting);
    }
    out
}

/// Gives every flow id on the path of `flow`, from the registered applications (as `upstream_with`).
///
/// Why: the receivers' guards against feedback (COMS) use it. The caller must not hold a lock that a lookup takes.
pub fn upstream(flow: &str) -> Vec<String> {
    upstream_with(flow, &hop)
}

/// Gives text that is safe in an SDP: printable, no line breaks, at most `maximum_characters` characters.
/// Why: a line break in a step would break the SDP.
pub fn sdp_text(text: &str, maximum_characters: usize) -> String {
    let printable: String = text_of(text).chars().map(|character| if character.is_control() { ' ' } else { character }).collect();
    printable.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(maximum_characters).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_link_that_would_close_a_loop_is_refused() {
        use super::{chain, link, links, pipewire_node};
        assert_eq!(pipewire_node("wbs_hw1.monitor"), "pw:wbs_hw1");
        assert_eq!(pipewire_node("flow:wbs-flow-x"), "wbs-flow-x");
        // the headphones feed of the feedback (2026-12-19): the sink's monitor played back into the same sink
        assert!(link("t_hdmi.monitor", "t_hdmi", "feed").is_err());
        let headphones_feed = link("t_hw1.monitor", "t_hp", "M475A headphones feed").unwrap();
        let loopback = link("t_hp.monitor", "t_hdmi", "loopback").unwrap();
        // the HDMI back into hw1 would close the loop hw1 -> hp -> hdmi -> hw1
        assert!(link("t_hdmi.monitor", "t_hw1", "feed").is_err());
        let hdmi_chain = chain("pw:t_hdmi");
        assert!(hdmi_chain.iter().any(|step| step.contains("M475A headphones feed")), "{hdmi_chain:?}");
        drop(headphones_feed);
        // the feed ended: the link is out of the paths, and the other way is free
        assert!(!links().iter().any(|live| live.what == "M475A headphones feed"));
        let other_way = link("t_hdmi.monitor", "t_hw1", "feed");
        assert!(other_way.is_ok());
        drop((loopback, other_way));
        // a card read into a flow, the flow played to a sink, the sink's monitor back into the card: refused
        let read = link("t_card", "flow:t-flow", "read").unwrap();
        let play = link("flow:t-flow", "t_out", "play").unwrap();
        assert!(link("t_out.monitor", "t_card", "back").is_err());
        drop((read, play));
    }

    use super::*;
    use std::collections::HashMap;

    /// Makes a lookup map from (flow, hop) pairs.
    fn map(pairs: &[(&str, Hop)]) -> HashMap<String, Hop> {
        pairs.iter().map(|(flow, hop)| (flow.to_string(), hop.clone())).collect()
    }

    #[test]
    fn a_straight_path() {
        let hops = map(&[
            ("eq", Hop::new().flow("in").step("M462 Equalizer: HF +3 dB")),
            ("in", Hop::new().origin("sound card hw:1 inputs 1-2").step("Router input 1")),
        ]);
        let walked = chain_with("eq", &|flow| hops.get(flow).cloned());
        assert_eq!(walked, vec!["Received: sound card hw:1 inputs 1-2", "Router input 1", "MXL flow in", "M462 Equalizer: HF +3 dB", "MXL flow eq"]);
    }

    #[test]
    fn branches_then_the_sum() {
        let hops = map(&[("sum", Hop::new().flow("a").origin("tone").step("Summed"))]);
        let walked = chain_with("sum", &|flow| hops.get(flow).cloned());
        assert_eq!(walked, vec!["MXL flow a", "Received: tone", "Together: a + tone", "Summed", "MXL flow sum"]);
        // A flow that feeds two branches shows one time.
        let shared = map(&[
            ("mix", Hop::new().flow("x").flow("y").step("Mix")),
            ("x", Hop::new().flow("src").step("X")),
            ("y", Hop::new().flow("src").step("Y")),
            ("src", Hop::new().origin("mic").step("Pre")),
        ]);
        let walked = chain_with("mix", &|flow| shared.get(flow).cloned());
        assert_eq!(walked, vec!["Received: mic", "Pre", "MXL flow src", "X", "MXL flow x", "MXL flow src (its path above)", "Y", "MXL flow y", "Together: x + y", "Mix", "MXL flow mix"]);
    }

    #[test]
    fn a_loop_is_said_once() {
        let hops = map(&[("a", Hop::new().flow("b").step("A")), ("b", Hop::new().flow("a").step("B"))]);
        let walked = chain_with("a", &|flow| hops.get(flow).cloned());
        assert_eq!(walked, vec!["(loops back to MXL flow a)", "B", "MXL flow b", "A", "MXL flow a"]);
        let looped = map(&[("s", Hop::new().flow("s").step("self"))]);
        assert_eq!(chain_with("s", &|flow| looped.get(flow).cloned()).len(), 3);
    }

    #[test]
    fn unknown_flows_and_runaways_stop() {
        assert_eq!(chain_with("x", &|_| None), vec!["MXL flow x"]);
        // An endless line of new flows: the depth and step limits stop it.
        let walked = chain_with("f0", &|flow| Some(Hop::new().flow(format!("{flow}0")).step("pass")));
        assert!(walked.len() <= MAXIMUM_STEPS && !walked.is_empty());
    }

    #[test]
    fn upstream_gives_each_flow_once() {
        // Three hops and a loop back to the start: each flow shows one time, the walk stops.
        let hops = map(&[
            ("rx", Hop::new().flow("tx").step("NDI RX")),
            ("tx", Hop::new().flow("out").origin("x").step("NDI TX")),
            ("out", Hop::new().flow("rx").flow("mic").step("COMS")),
        ]);
        assert_eq!(upstream_with("rx", &|flow| hops.get(flow).cloned()), vec!["rx", "tx", "out", "mic"]);
        assert_eq!(upstream_with("x", &|_| None), vec!["x"]);
        // A long line: every flow of it is given, far beyond the depth that `chain` prints.
        let walked = upstream_with("0", &|flow| flow.parse::<u32>().ok().filter(|number| *number < 100_000).map(|number| Hop::new().flow((number + 1).to_string())));
        assert_eq!(walked.len(), 100_001);
    }

    #[test]
    fn a_loop_of_more_than_twelve_hops_is_refused() {
        use super::link;
        let line: Vec<_> = (0..13).map(|number| link(&format!("t_long_{number}"), &format!("t_long_{}", number + 1), "hop").unwrap()).collect();
        assert!(link("t_long_13", "t_long_0", "back").is_err());
        drop(line);
    }

    /// Holds the first lookup of each of the two racing checks until both checks are walking.
    static RACE_MEETING: std::sync::Barrier = std::sync::Barrier::new(2);
    static RACE_LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn racing_lookup(flow: &str) -> Option<Hop> {
        if flow.starts_with("t-race-") && RACE_LOOKUPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
            RACE_MEETING.wait();
        }
        None
    }

    #[test]
    fn one_of_two_racing_links_that_would_close_a_loop_is_refused() {
        use super::{link, provide};
        provide(racing_lookup);
        let one_way = std::thread::spawn(|| link("flow:t-race-a", "flow:t-race-b", "one way"));
        let other_way = std::thread::spawn(|| link("flow:t-race-b", "flow:t-race-a", "other way"));
        let (one_way, other_way) = (one_way.join().unwrap(), other_way.join().unwrap());
        assert!(one_way.is_ok() != other_way.is_ok(), "{one_way:?} {other_way:?}");
    }

    #[test]
    fn sdp_safe() {
        assert_eq!(sdp_text("a\r\nb\tc  d", 100), "a b c d");
        assert_eq!(sdp_text("abcdef", 3), "abc");
    }
}
