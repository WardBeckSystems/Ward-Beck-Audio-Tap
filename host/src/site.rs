// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site files: the XTM `dist/` that the Tap serves from disk, offline.
//!
//! Why a separate file: to find and serve a site file is one job, apart from the routes (http.rs). http.rs serves
//! the site on :8467, and panels.rs serves it on the panel sockets.

use wbs_plugin::Reply;

/// Gives the Content-Type for the extension of `path`. Why: each site file and fetched file needs one.
pub(crate) fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// Gives the folder of the site (wbs_common::site: `--site`, `WBS_SITE`, `site/` beside the binary …), if there is one.
/// Why: http.rs and panels.rs serve the site only when it exists.
pub fn site_dir() -> Option<std::path::PathBuf> {
    wbs_common::site::current()
}

/// Tells if a first path segment names a locale (`fr-CA`, `en`, `zh-Hans`): the locale URLs of the XTM.
/// Why: `/fr-CA/assets/x.js` is the file `assets/x.js`.
fn is_locale(seg: &str) -> bool {
    let mut parts = seg.split('-');
    let lang = parts.next().unwrap_or("");
    (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && parts.all(|p| (2..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// The header that marks each page the Tap serves: `Server-Timing: wbs-tap` (XTM src/core/tap-base.ts TAP_MARK).
///
/// Why: a Tap on a port that is not 8467 (a test Tap with WBS_PORT on a free port) must still be the page's own Tap.
/// The page reads the mark from its navigation entry when it loads, and then calls only its own origin (XTM #183).
pub const TAP_MARK: (&str, &str) = ("Server-Timing", "wbs-tap");

/// Gives the time that a browser can keep a site file. The hashed `assets/*` is kept for a year. The browser asks
/// again each time for all other files (index.html, *.html, sw.js, manifest.json …).
///
/// Why: the browser sees a new site at once, and does not load the unchanged assets again.
fn cache_control(rel: &str) -> &'static str {
    if rel.starts_with("assets/") || rel.contains("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

/// Gives a site file, read from disk each time (no cache, so a new site shows at once).
///
/// - `/` and an app route with no extension (`/fr-CA`, `/routing`) are index.html.
/// - `/fr-CA/assets/x.js` is `assets/x.js` (the relative base of the build).
/// - A missing file with an extension is 404, never the page.
///
/// Why: the Tap serves the XTM offline, on the same origin as the API.
pub fn site_file(dir: &std::path::Path, path: &str) -> Reply {
    let rel = path.trim_start_matches('/');
    if rel.split('/').any(|s| s == "..") || rel.contains('\\') {
        return Reply::Empty(404);
    }
    let found = |r: &str| -> Option<String> {
        let r = if r.is_empty() || r.ends_with('/') { format!("{r}index.html") } else { r.to_string() };
        dir.join(&r).is_file().then_some(r)
    };
    let rel = found(rel)
        .or_else(|| rel.split_once('/').filter(|(first, _)| is_locale(first)).and_then(|(_, rest)| found(rest)))
        .or_else(|| (!rel.rsplit('/').next().unwrap_or("").contains('.')).then(|| "index.html".to_string()).filter(|r| dir.join(r).is_file()));
    let Some(rel) = rel else { return Reply::Empty(404) };
    match std::fs::read(dir.join(&rel)) {
        Ok(body) => {
            let mut h = vec![("Content-Type".into(), mime(&rel).into()), ("Cache-Control".into(), cache_control(&rel).into())];
            if rel.ends_with(".html") {
                h.push((TAP_MARK.0.into(), TAP_MARK.1.into()));
            }
            Reply::Raw(200, h, body)
        }
        Err(_) => Reply::Empty(404),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::split_target;

    /// Serves `path` from `dir` and gives (status, Content-Type, Cache-Control, body).
    fn served(dir: &std::path::Path, path: &str) -> (u16, String, String, Vec<u8>) {
        match site_file(dir, path) {
            Reply::Raw(s, h, b) => {
                let get = |k: &str| h.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
                (s, get("Content-Type"), get("Cache-Control"), b)
            }
            Reply::Empty(s) => (s, String::new(), String::new(), Vec::new()),
            _ => panic!("site_file answers Raw or Empty"),
        }
    }

    #[test]
    fn site_is_served_offline_with_cache_headers() {
        let d = std::env::temp_dir().join(format!("wbs-http-site-{}", std::process::id()));
        std::fs::create_dir_all(d.join("assets")).unwrap();
        std::fs::write(d.join("index.html"), "<div id=\"app\"></div>").unwrap();
        std::fs::write(d.join("assets/a-123.js"), "export {}").unwrap();
        std::fs::write(d.join("sw.js"), "self").unwrap();
        for p in ["/", "/fr-CA", "/routing", "/fr-CA/"] {
            let (s, ct, cc, b) = served(&d, p);
            assert_eq!((s, ct.as_str(), cc.as_str()), (200, "text/html; charset=utf-8", "no-cache"), "{p}");
            assert_eq!(b, b"<div id=\"app\"></div>", "{p}");
        }
        // "/#routing": the browser never sends the fragment, and split_target removes it.
        assert_eq!(split_target("/#routing").0, "/");
        for p in ["/assets/a-123.js", "/fr-CA/assets/a-123.js"] {
            let (s, ct, cc, _) = served(&d, p);
            assert_eq!((s, ct.as_str(), cc.as_str()), (200, "text/javascript; charset=utf-8", "public, max-age=31536000, immutable"), "{p}");
        }
        assert_eq!(served(&d, "/sw.js").2, "no-cache");
        // Each page carries the Tap mark (XTM #183); a script does not.
        let mark = |p: &str| match site_file(&d, p) {
            Reply::Raw(_, h, _) => h.iter().any(|(n, v)| n == TAP_MARK.0 && v == TAP_MARK.1),
            _ => false,
        };
        assert!(mark("/") && mark("/fr-CA/routing"), "pages carry Server-Timing: wbs-tap");
        assert!(!mark("/sw.js"), "scripts carry no mark");
        assert_eq!(served(&d, "/assets/x.js").0, 404, "a missing file with an extension is missing, not the page");
        assert_eq!(served(&d, "/../etc/passwd").0, 404);
        assert_eq!(served(&d, "/fr-CA/nothing.css").0, 404);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn locales() {
        for l in ["fr-CA", "en", "zh-Hans", "es-419"] {
            assert!(is_locale(l), "{l}");
        }
        for l in ["assets", "API", "f", "routing"] {
            assert!(!is_locale(l), "{l}");
        }
    }
}
