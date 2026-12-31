// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site files: the XTM (Ward-Beck XTM console) `dist/` that the Tap serves from disk, offline.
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
pub fn site_folder() -> Option<std::path::PathBuf> {
    wbs_common::site::current()
}

/// Tells if a first path segment names a locale (`fr-CA`, `en`, `zh-Hans`): the locale URLs (Uniform Resource Locator)
/// of the XTM.
/// Why: `/fr-CA/assets/x.js` is the file `assets/x.js`.
fn is_locale(segment: &str) -> bool {
    let mut parts = segment.split('-');
    let language = parts.next().unwrap_or("");
    (2..=3).contains(&language.len())
        && language.chars().all(|character| character.is_ascii_lowercase())
        && parts.all(|part| (2..=4).contains(&part.len()) && part.chars().all(|character| character.is_ascii_alphanumeric()))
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
fn cache_control(relative: &str) -> &'static str {
    if relative.starts_with("assets/") || relative.contains("/assets/") {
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
/// Why: the Tap serves the XTM offline, on the same origin as the API (Application Programming Interface).
pub fn site_file(folder: &std::path::Path, path: &str) -> Reply {
    let relative = path.trim_start_matches('/');
    if relative.split('/').any(|segment| segment == "..") || relative.contains(['\\', ':']) {
        return Reply::Empty(404);
    }
    let found = |wanted: &str| -> Option<String> {
        let wanted = if wanted.is_empty() || wanted.ends_with('/') { format!("{wanted}index.html") } else { wanted.to_string() };
        folder.join(&wanted).is_file().then_some(wanted)
    };
    let relative = found(relative)
        .or_else(|| relative.split_once('/').filter(|(first, _)| is_locale(first)).and_then(|(_, rest)| found(rest)))
        .or_else(|| (!relative.rsplit('/').next().unwrap_or("").contains('.')).then(|| "index.html".to_string()).filter(|index| folder.join(index).is_file()));
    let Some(relative) = relative else { return Reply::Empty(404) };
    match std::fs::read(folder.join(&relative)) {
        Ok(body) => {
            let mut headers = vec![("Content-Type".into(), mime(&relative).into()), ("Cache-Control".into(), cache_control(&relative).into())];
            if relative.ends_with(".html") {
                headers.push((TAP_MARK.0.into(), TAP_MARK.1.into()));
            }
            Reply::Raw(200, headers, body)
        }
        Err(_) => Reply::Empty(404),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::split_target;

    /// Serves `path` from `folder` and gives (status, Content-Type, Cache-Control, body).
    fn served(folder: &std::path::Path, path: &str) -> (u16, String, String, Vec<u8>) {
        match site_file(folder, path) {
            Reply::Raw(status, headers, body) => {
                let get = |wanted: &str| headers.iter().find(|(name, _)| name == wanted).map(|(_, value)| value.clone()).unwrap_or_default();
                (status, get("Content-Type"), get("Cache-Control"), body)
            }
            Reply::Empty(status) => (status, String::new(), String::new(), Vec::new()),
            _ => panic!("site_file answers Raw or Empty"),
        }
    }

    #[test]
    fn site_is_served_offline_with_cache_headers() {
        let folder = std::env::temp_dir().join(format!("wbs-http-site-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("assets")).unwrap();
        std::fs::write(folder.join("index.html"), "<div id=\"app\"></div>").unwrap();
        std::fs::write(folder.join("assets/a-123.js"), "export {}").unwrap();
        std::fs::write(folder.join("sw.js"), "self").unwrap();
        for path in ["/", "/fr-CA", "/routing", "/fr-CA/"] {
            let (status, content_type, cache, body) = served(&folder, path);
            assert_eq!((status, content_type.as_str(), cache.as_str()), (200, "text/html; charset=utf-8", "no-cache"), "{path}");
            assert_eq!(body, b"<div id=\"app\"></div>", "{path}");
        }
        // "/#routing": the browser never sends the fragment, and split_target removes it.
        assert_eq!(split_target("/#routing").0, "/");
        for path in ["/assets/a-123.js", "/fr-CA/assets/a-123.js"] {
            let (status, content_type, cache, _) = served(&folder, path);
            assert_eq!((status, content_type.as_str(), cache.as_str()), (200, "text/javascript; charset=utf-8", "public, max-age=31536000, immutable"), "{path}");
        }
        assert_eq!(served(&folder, "/sw.js").2, "no-cache");
        // Each page carries the Tap mark (XTM #183); a script does not.
        let mark = |path: &str| match site_file(&folder, path) {
            Reply::Raw(_, headers, _) => headers.iter().any(|(name, value)| name == TAP_MARK.0 && value == TAP_MARK.1),
            _ => false,
        };
        assert!(mark("/") && mark("/fr-CA/routing"), "pages carry Server-Timing: wbs-tap");
        assert!(!mark("/sw.js"), "scripts carry no mark");
        assert_eq!(served(&folder, "/assets/x.js").0, 404, "a missing file with an extension is missing, not the page");
        assert_eq!(served(&folder, "/../etc/passwd").0, 404);
        // on Windows a path with a drive in it leaves the folder
        std::fs::create_dir_all(folder.join("C:")).unwrap();
        std::fs::write(folder.join("C:/outside.txt"), "x").unwrap();
        assert_eq!(served(&folder, "/C:/outside.txt").0, 404);
        assert_eq!(served(&folder, "/fr-CA/nothing.css").0, 404);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn locales() {
        for locale in ["fr-CA", "en", "zh-Hans", "es-419"] {
            assert!(is_locale(locale), "{locale}");
        }
        for segment in ["assets", "API", "f", "routing"] {
            assert!(!is_locale(segment), "{segment}");
        }
    }
}
