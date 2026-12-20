// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal-path step of a rack module's output (wbs_plugin::path): its receiver, then the module and its settings,
//! and the URL that sets the module as it is now.
//!
//! Why a separate file: the signal path is one job, apart from the routes (plugin.rs). Each transmitter's SDP says
//! its whole path, source to wire (a=x-wbs-path, a=x-wbs-step). plugin.rs gives `hop` to wbs_plugin::path.

/// Gives the URL that sets module `id` to what it is now: "/api/racks/M462B.2?on=true&lf_gain_db=3".
///
/// Why: the SDP gives this URL under the module's step (a=x-wbs-control), so that a controller can set the module.
fn control_url(id: &str, on: bool, settings: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
    let q = |t: &str| t.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        b => format!("%{b:02X}"),
    }).collect::<String>();
    let mut url = format!("/api/racks/{}?on={on}", q(id));
    for (k, v) in settings.into_iter().flatten() {
        let v = match v {
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        url.push_str(&format!("&{}={}", q(k), q(&v)));
    }
    url
}

/// Gives the signal-path step of a rack module's output flow: its receiver (and KEY), then the module, IN or OUT, and
/// its settings in words. None: the flow is not a rack output.
///
/// Why: the SDP signal path of each transmitter tells each module that the audio went through.
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if !flow.starts_with("wbs-rack-") {
        return None;
    }
    let st = crate::status();
    let (id, m) = st["racks"].as_object()?.iter().find(|(id, _)| crate::out_flow_id(id) == flow)?;
    let model = m["module"].as_str().unwrap_or(id.split('.').next().unwrap_or(id));
    let name = st["modules"].as_array().and_then(|v| v.iter().find(|x| x["id"] == model)).and_then(|x| x["name"].as_str()).unwrap_or("");
    let num = |v: &serde_json::Value| match v.as_f64() {
        Some(x) if x.fract().abs() < 1e-9 => format!("{x:.0}"),
        Some(x) => format!("{x:.1}"),
        None => v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
    };
    let set = m["settings"].as_object().map(|o| o.iter().map(|(k, v)| setting(k, &num(v))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let on = m["on"].as_bool().unwrap_or(false);
    let mut h = Hop::new().flow(m["source"].as_str().unwrap_or(""));
    let key = m["key"].as_str().unwrap_or("");
    if !key.is_empty() {
        h = h.flow(key);
    }
    let what = format!(
        "{id}{} {}{}{}",
        if name.is_empty() { String::new() } else { format!(" {name}") },
        if on { "IN" } else { "OUT (bypassed)" },
        if set.is_empty() || !on { String::new() } else { format!(": {set}") },
        if key.is_empty() { String::new() } else { " (keyed by the second input)".to_string() }
    );
    Some(h.step(what).control(control_url(id, on, m["settings"].as_object())))
}

/// Gives one setting in words: "lf_gain_db" 3 → "LF GAIN +3 dB", "eq_in" true → "EQ IN on".
///
/// Why: the signal path is for people to read.
fn setting(k: &str, v: &str) -> String {
    let (name, unit) = [("_db", " dB"), ("_hz", " Hz"), ("_ms", " ms"), ("_s", " s")]
        .iter()
        .find_map(|(sfx, u)| k.strip_suffix(sfx).map(|n| (n, *u)))
        .unwrap_or((k, ""));
    let v = match v {
        "true" => "on".to_string(),
        "false" => "off".to_string(),
        v if unit == " dB" && !v.starts_with('-') && v != "0" => format!("+{v}"),
        v => v.to_string(),
    };
    format!("{} {v}{unit}", name.replace('_', " ").to_uppercase())
}

#[cfg(test)]
mod tests {
    use wbs_plugin::path::Input;

    /// The SDP contract (host/tests/sdp_paths.rs): a rack module's output path follows the source put on it and taken
    /// off it, and its IN / OUT.
    #[test]
    fn the_path_follows_what_is_added_and_taken() {
        let id = "M466.997";
        let flow = crate::out_flow_id(id);
        assert_eq!(super::hop("not-a-rack"), None);
        assert_eq!(super::hop(&flow), None, "not made yet: no path");
        // the module made, its source set on the real module (no worker thread)
        let m = crate::module(id).unwrap();
        let empty = super::hop(&flow).unwrap();
        assert!(empty.inputs.is_empty(), "{empty:?}");
        crate::lock(&m).source = "wbs-test-src".into();
        let fed = super::hop(&flow).unwrap();
        assert_eq!(fed.inputs, vec![Input::Flow("wbs-test-src".into())], "added: {fed:?}");
        // IN, then OUT: the step and its control follow
        crate::lock(&m).insert.on = true;
        let inn = super::hop(&flow).unwrap();
        assert!(inn.steps[0].contains(" IN") && inn.steps[0].contains("on=true"), "{:?}", inn.steps);
        crate::lock(&m).insert.on = false;
        let out = super::hop(&flow).unwrap();
        assert!(out.steps[0].contains("OUT (bypassed)") && out.steps[0].contains("on=false"), "{:?}", out.steps);
        // the source taken
        crate::lock(&m).source.clear();
        assert!(super::hop(&flow).unwrap().inputs.is_empty(), "taken: no input");
    }
}
