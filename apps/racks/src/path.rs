// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal-path step of a rack module's output (wbs_plugin::path): its receiver, then the module and its settings,
//! and the URL (Uniform Resource Locator) that sets the module as it is now.
//!
//! Why a separate file: the signal path is one job, apart from the routes (plugin.rs). Each transmitter's SDP (Session Description Protocol) says
//! its whole path, source to wire (a=x-wbs-path, a=x-wbs-step). plugin.rs gives `hop` to wbs_plugin::path.

/// Gives the URL that sets module `id` to what it is now: "/api/racks/M462B.2?on=true&lf_gain_db=3".
///
/// Why: the SDP gives this URL under the module's step (a=x-wbs-control), so that a controller can set the module.
fn control_url(id: &str, on: bool, settings: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
    let quote = |text: &str| text.bytes().map(|byte| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
        byte => format!("%{byte:02X}"),
    }).collect::<String>();
    let mut url = format!("/api/racks/{}?on={on}", quote(id));
    for (key, value) in settings.into_iter().flatten() {
        let text = match value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        url.push_str(&format!("&{}={}", quote(key), quote(&text)));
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
    let (id, module) = st["racks"].as_object()?.iter().find(|(id, _)| crate::out_flow_id(id) == flow)?;
    let model = module["module"].as_str().unwrap_or(id.split('.').next().unwrap_or(id));
    let name = st["modules"].as_array().and_then(|modules| modules.iter().find(|entry| entry["id"] == model)).and_then(|entry| entry["name"].as_str()).unwrap_or("");
    let number_text = |value: &serde_json::Value| match value.as_f64() {
        Some(number) if number.fract().abs() < 1e-9 => format!("{number:.0}"),
        Some(number) => format!("{number:.1}"),
        None => value.as_str().map(str::to_string).unwrap_or_else(|| value.to_string()),
    };
    let settings_text = module["settings"].as_object().map(|settings| settings.iter().map(|(key, value)| setting(key, &number_text(value))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let on = module["on"].as_bool().unwrap_or(false);
    let mut hop = Hop::new().flow(module["source"].as_str().unwrap_or(""));
    let key = module["key"].as_str().unwrap_or("");
    if !key.is_empty() {
        hop = hop.flow(key);
    }
    let what = format!(
        "{id}{} {}{}{}",
        if name.is_empty() { String::new() } else { format!(" {name}") },
        if on { "IN" } else { "OUT (bypassed)" },
        if settings_text.is_empty() || !on { String::new() } else { format!(": {settings_text}") },
        if key.is_empty() { String::new() } else { " (keyed by the second input)".to_string() }
    );
    Some(hop.step(what).control(control_url(id, on, module["settings"].as_object())))
}

/// Gives one setting in words: "lf_gain_db" 3 → "LF GAIN +3 dB", "eq_in" true → "EQ IN on".
///
/// Why: the signal path is for people to read.
fn setting(key: &str, value: &str) -> String {
    let (name, unit) = [("_db", " dB"), ("_hz", " Hz"), ("_ms", " ms"), ("_s", " s")]
        .iter()
        .find_map(|(suffix, unit)| key.strip_suffix(suffix).map(|name| (name, *unit)))
        .unwrap_or((key, ""));
    let text = match value {
        "true" => "on".to_string(),
        "false" => "off".to_string(),
        v if unit == " dB" && !v.starts_with('-') && v != "0" => format!("+{v}"),
        v => v.to_string(),
    };
    format!("{} {text}{unit}", name.replace('_', " ").to_uppercase())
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
        let module = crate::module(id).unwrap();
        let empty = super::hop(&flow).unwrap();
        assert!(empty.inputs.is_empty(), "{empty:?}");
        crate::lock(&module).source = "wbs-test-src".into();
        let fed = super::hop(&flow).unwrap();
        assert_eq!(fed.inputs, vec![Input::Flow("wbs-test-src".into())], "added: {fed:?}");
        // IN, then OUT: the step and its control follow
        crate::lock(&module).insert.on = true;
        let inn = super::hop(&flow).unwrap();
        assert!(inn.steps[0].contains(" IN") && inn.steps[0].contains("on=true"), "{:?}", inn.steps);
        crate::lock(&module).insert.on = false;
        let out = super::hop(&flow).unwrap();
        assert!(out.steps[0].contains("OUT (bypassed)") && out.steps[0].contains("on=false"), "{:?}", out.steps);
        // the source taken
        crate::lock(&module).source.clear();
        assert!(super::hop(&flow).unwrap().inputs.is_empty(), "taken: no input");
    }
}
