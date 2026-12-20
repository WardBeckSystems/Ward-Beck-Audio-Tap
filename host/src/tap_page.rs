// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Tap page that this binary serves at /tap, and the checks of that page (docs/INSTALL-PROFILES.md item 18, Tap
//! #14).
//!
//! Why a separate file: host/build.rs chooses the page (the XTM (Ward-Beck XTM console) one-file rack when `WBS_TAP_PAGE` names it, else
//! host/web/tap.html). This file holds the result, and the self-test and the unit tests ask the same checks of it.
//!
//! - The built-in page links to the live XTM (ward-beck.ca, xtm.wbsps.ca) and opens /api/stream/meters.
//! - The XTM page is same-origin: it needs no live URL (Uniform Resource Locator). It opens a stream of the Tap (/api/stream/flow) and carries
//!   the marker `data-wbs-tap-rack` (XTM tap.html), which the release smoke run looks for.
//! - Both pages must work offline: no script or style from another host.

/// The page, as host/build.rs copied it to OUT_DIR. Why: http.rs serves it at /tap, and at / when there is no site.
pub const TAP_HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/tap.html"));

/// "xtm" or "built-in": the page that host/build.rs embedded. Why: main.rs gives it to wbs_common::tap_page for the
/// status routes, and the self-test asks the checks of that kind of page.
pub const TAP_PAGE_SOURCE: &str = env!("WBS_TAP_PAGE_SOURCE");

/// The marker that the XTM's Tap page carries (XTM tap.html). Why: it proves that /tap is the rack, not the old page.
pub const RACK_MARKER: &str = "data-wbs-tap-rack";

/// Gives the checks of a page: (passed, message on failure). `source` is "xtm" or "built-in".
///
/// Why: `--check` (the installers, CI) must know that the embedded page is complete before the Tap runs. The two
/// pages differ, so each one gets its own checks.
pub fn checks(html: &str, source: &str) -> Vec<(bool, &'static str)> {
    let xtm = source == "xtm";
    vec![
        (html.chars().count() > 500, "HTML template empty"),
        (html.contains("WARD BECK TAP") || html.contains("Ward-Beck"), "HTML header missing"),
        (xtm || html.contains("ward-beck.ca") || html.contains("xtm.wbsps.ca"), "Live URL missing"),
        (if xtm { html.contains("api/stream/") } else { html.contains("api/stream/meters") }, "Telemetry SSE endpoint missing"),
        (!xtm || html.contains(RACK_MARKER), "Rack marker data-wbs-tap-rack missing"),
        (offline(html), "The page loads a script or style from another host"),
    ]
}

/// Tells if no `<script src>` and no `<link href>` of the page names another host (http:, https: or //).
///
/// Why: the Tap page must work with no network (the plain install, the Local-only profile). A link `<a href>` to the
/// live site is allowed: it loads nothing.
pub fn offline(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    for (tag, attribute) in [("<script", "src="), ("<link", "href=")] {
        let mut from = 0;
        while let Some(offset) = lower[from..].find(tag) {
            let start = from + offset;
            let end = lower[start..].find('>').map_or(lower.len(), |tag_end| start + tag_end);
            let element = &lower[start..end];
            if let Some(attribute_at) = element.find(attribute) {
                let value = element[attribute_at + attribute.len()..].trim_start_matches(['"', '\'']);
                if value.starts_with("http:") || value.starts_with("https:") || value.starts_with("//") {
                    return false;
                }
            }
            from = end.max(start + 1);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that passes every check of its kind.
    fn page(body: &str) -> String {
        format!("<!DOCTYPE html><title>Ward-Beck Audio Tap</title>{body}{}", " ".repeat(600))
    }

    #[test]
    fn embedded_page_passes_its_checks() {
        assert!(TAP_PAGE_SOURCE == "xtm" || TAP_PAGE_SOURCE == "built-in");
        for (ok, message) in checks(TAP_HTML, TAP_PAGE_SOURCE) {
            assert!(ok, "{TAP_PAGE_SOURCE} page: {message}");
        }
    }

    #[test]
    fn xtm_page_needs_no_live_url_but_the_marker() {
        let rack = page(r#"<main data-wbs-tap-rack></main><script type="module">fetch("/api/stream/flow")</script>"#);
        assert!(checks(&rack, "xtm").iter().all(|(ok, _)| *ok));
        // The built-in checks ask for the live URL and the meter stream.
        assert!(!checks(&rack, "built-in").iter().all(|(ok, _)| *ok));
        let no_marker = page(r#"<script type="module">fetch("/api/stream/flow")</script>"#);
        assert!(checks(&no_marker, "xtm").iter().any(|(ok, message)| !ok && message.contains("marker")));
    }

    #[test]
    fn offline_refuses_other_hosts() {
        assert!(offline(r#"<script>1</script><link rel="icon" href="data:,"><a href="https://ward-beck.ca">x</a>"#));
        assert!(offline(r#"<script type="module" src="./assets/a.js"></script>"#));
        assert!(!offline(r#"<script src="https://cdn.example/x.js"></script>"#));
        assert!(!offline(r#"<LINK rel="stylesheet" HREF='//fonts.example/f.css'>"#));
    }
}
