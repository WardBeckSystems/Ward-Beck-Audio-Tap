//! Signal paths (user, 2026-12-06: "in the SDP of all created transmitters I would like the full signal patch
//! explained how it is received... what processes it... etc etc").
//!
//! Every application that writes MXL flows says, for a flow it makes, what feeds it and what it does on the way: a
//! [`Hop`] (its inputs: other flows, or a signal from outside the TAP; then its own processes, in order). It registers a
//! lookup with [`provide`], answered from its own state at the moment it is asked. The AES67 transmitters walk the hops
//! back to the sources ([`chain`]) and print the whole path in their SDP (`a=x-wbs-path`, `a=x-wbs-step`).

use std::sync::Mutex;

/// What feeds a flow.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// Another MXL flow (its own path is walked in turn)
    Flow(String),
    /// A signal from outside the TAP, in words ("sound card hw:1 inputs 1-2", "AES67 'Studio A' 239.69.1.2:5004")
    Origin(String),
}

/// One flow's hop: its inputs, then what happens to them, in order, to make the flow.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hop {
    pub inputs: Vec<Input>,
    /// The processes, in the order the signal meets them ("M462 Equalizer: HF +3 dB at 10 kHz")
    pub steps: Vec<String>,
}

impl Hop {
    pub fn new() -> Hop {
        Hop::default()
    }
    pub fn flow(mut self, id: impl Into<String>) -> Hop {
        let id = id.into();
        if !id.is_empty() {
            self.inputs.push(Input::Flow(id));
        }
        self
    }
    pub fn origin(mut self, what: impl Into<String>) -> Hop {
        self.inputs.push(Input::Origin(what.into()));
        self
    }
    pub fn step(mut self, what: impl Into<String>) -> Hop {
        self.steps.push(what.into());
        self
    }
    /// The API URL path (with its query) that sets the last step's process to what it is now (user, 2026-12-07: "in
    /// the SDP … a URL that controls the processor under the values of the processors"); the transmitters print it
    /// on its own `a=x-wbs-control:<n>` line under the step.
    pub fn control(mut self, api: impl Into<String>) -> Hop {
        if let Some(s) = self.steps.last_mut() {
            s.push(CONTROL);
            s.push_str(&api.into());
        }
        self
    }
}

/// Between a step's words and its control's API path (Hop::control)
pub const CONTROL: char = '\u{1F}';

/// A step's words, without its control
pub fn text_of(step: &str) -> &str {
    step.split(CONTROL).next().unwrap_or(step)
}

/// A step's control API path ("/api/racks/M462B.2?on=true&…"), if it has one
pub fn control_of(step: &str) -> Option<&str> {
    step.split_once(CONTROL).map(|(_, c)| c).filter(|c| !c.is_empty())
}

/// An application's answer: the hop of a flow it makes, or None (not one of its flows).
pub type Provider = fn(&str) -> Option<Hop>;

static PROVIDERS: Mutex<Vec<Provider>> = Mutex::new(Vec::new());

/// Register an application's lookup (once, at plug-in).
pub fn provide(p: Provider) {
    let mut v = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner());
    if !v.iter().any(|q| std::ptr::fn_addr_eq(*q, p)) {
        v.push(p);
    }
}

/// The hop of `flow`, from whichever application makes it.
pub fn hop(flow: &str) -> Option<Hop> {
    let v = PROVIDERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    v.iter().find_map(|p| p(flow))
}

/// Deepest a path is followed, and most steps printed (a path is a few hops; this only stops a runaway).
const MAX_DEPTH: usize = 12;
const MAX_STEPS: usize = 40;

/// The whole path of `flow`, source first, each step one line of plain words; `lookup` gives a flow's hop.
/// A flow feeding itself (directly or round a loop) is said once and not followed again.
pub fn chain_with(flow: &str, lookup: &dyn Fn(&str) -> Option<Hop>) -> Vec<String> {
    let mut out = Vec::new();
    walk(flow, lookup, &mut Vec::new(), &mut Vec::new(), &mut out);
    out.truncate(MAX_STEPS);
    out
}

/// The whole path of `flow` from the registered applications.
pub fn chain(flow: &str) -> Vec<String> {
    chain_with(flow, &hop)
}

/// `stack`: the flows being walked (a loop is one of them again); `done`: the flows already said in full (a flow that
/// feeds two branches is said once).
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
    // more than one input: the summing point says which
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

/// SDP-safe text: printable, no line breaks, at most `max` characters.
pub fn sdp_text(t: &str, max: usize) -> String {
    let t: String = text_of(t).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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
        // a flow feeding two branches is said once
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
        // an endless line of new flows: cut at the depth / step limits
        let c = chain_with("f0", &|f| Some(Hop::new().flow(format!("{f}0")).step("pass")));
        assert!(c.len() <= MAX_STEPS && !c.is_empty());
    }

    #[test]
    fn sdp_safe() {
        assert_eq!(sdp_text("a\r\nb\tc  d", 100), "a b c d");
        assert_eq!(sdp_text("abcdef", 3), "abc");
    }
}
