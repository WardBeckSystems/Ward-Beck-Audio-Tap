// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pages connected to the Tap: each page's origin, headless or not, connected since, and its open streams.
//!
//! Why a separate file: the table of pages is one job, apart from the routes (http.rs) and the streams (stream.rs).
//! XTM.WBSps.ca#102: in the review, three headless Chromes that another session forgot ran for 7 h. They used approx.
//! 180 % CPU and 4 GB, and held the Tap's flows and meter streams. The CM444 COMPUTER showed threads, but no pages.
//!
//! - http.rs (`to_stream`) and racks/forward.rs (`tunnel`) call `open` for each long-lived stream. The stream thread
//!   holds the `Open` until the stream ends.
//! - A page is known by the `page=` of its stream URL (the XTM sends one id for each tab). A flow without `page=` is
//!   known by its `id=`. Another stream without `page=` is a page of its own.
//! - http.rs (`do_get`) adds `pages` to the answer of GET /api/computer (`with_pages`). Thus the list is the list of
//!   the process that the pages connect to, also when CM444 runs in a rack process.
//! - No IP addresses: the guard lets only Ward-Beck origins in, and the list shows only these origins.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::server::Req;

/// A page with no stream open stays in the table this long (not listed). Why: a stream that opens again (a lost
/// connection, a tab that shows again) keeps its page's "connected since".
const KEEP: Duration = Duration::from_secs(60);

/// The kinds of stream that the table counts, by their path. Why: the list says which streams each page holds.
const KINDS: [(&str, &str); 4] = [("/api/stream/flow", "flow"), ("/api/stream/meters", "meters"), ("/api/ingest/", "ingest"), ("/api/egress/", "egress")];

/// One page in the table. Why: the list of GET /api/computer is made from it.
struct Page {
    origin: String,
    headless: bool,
    first: Instant,
    /// The wall time of `first`, as the log writes it.
    since: String,
    /// The open streams, by kind.
    open: BTreeMap<&'static str, u32>,
    /// The time that the last stream closed. `None` while a stream is open.
    gone: Option<Instant>,
}

/// Gives the table of pages, by page key. Why: the stream threads and the API share it through one lock.
fn table() -> &'static Mutex<HashMap<String, Page>> {
    static T: OnceLock<Mutex<HashMap<String, Page>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// One open stream of a page. When it drops, the page's count of that kind goes down.
///
/// Why: the stream thread holds it, so the table is right also when a stream ends with an error.
pub(crate) struct Open {
    key: String,
    kind: &'static str,
}

impl Drop for Open {
    /// Counts the stream as closed. Why: a page with no stream open leaves the list.
    fn drop(&mut self) {
        let mut t = table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = t.get_mut(&self.key) {
            if let Some(n) = p.open.get_mut(self.kind) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    p.open.remove(self.kind);
                }
            }
            if p.open.is_empty() {
                p.gone = Some(Instant::now());
            }
        }
    }
}

/// Gives the value of `name=` in a query, if it has one (max. 64 bytes). Why: the page key comes from the stream URL.
fn query_value(query: &str, name: &str) -> Option<String> {
    let v = query.split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))?;
    let v = wbs_plugin::reply::unquote_plus(v);
    (!v.is_empty() && v.len() <= 64).then_some(v)
}

/// Tells if a page is a headless browser, from its User-Agent (or its Sec-CH-UA brands).
///
/// Why: a headless Chrome that a test left running is the page that an operator must find. Chrome and Chromium in
/// headless mode give "HeadlessChrome"; other tools give "Headless".
pub(crate) fn is_headless(user_agent: &str, ch_ua: &str) -> bool {
    [user_agent, ch_ua].iter().any(|s| s.to_ascii_lowercase().contains("headless"))
}

/// Gives the origin to list for a request: its Origin header, else "this Tap's page".
///
/// Why: the Tap's own page (same origin) sends no Origin. The Host header can be an IP address, and the list shows
/// no IP addresses.
fn origin_name(rq: &Req) -> String {
    match rq.header("Origin").map(str::trim) {
        Some(o) if !o.is_empty() && o != "null" => o.chars().filter(|c| !c.is_control()).take(80).collect(),
        _ => "this Tap's page".into(),
    }
}

/// Records a stream of a page that opens. Gives the `Open` that the stream thread holds, or `None` for a path that is
/// not a page stream, and in a rack process (the supervisor keeps the table).
///
/// Why: http.rs and racks/forward.rs call it when they move a stream to its own thread.
pub(crate) fn open(rq: &Req) -> Option<Open> {
    if crate::racks::rack().is_some() {
        return None;
    }
    let (path, query) = crate::http::split_target(&rq.url);
    let kind = KINDS.iter().find(|(p, _)| if p.ends_with('/') { path.starts_with(p) } else { path == *p })?.1;
    let ua = rq.header("User-Agent").unwrap_or("");
    let ch = rq.header("Sec-CH-UA").unwrap_or("");
    Some(add(query_value(&query, "page"), (kind == "flow").then(|| query_value(&query, "id")).flatten(), kind, origin_name(rq), is_headless(ua, ch)))
}

/// Adds one stream of `kind` to the page `page` (else the flow `flow`, else a page of its own). Why: `open` calls it;
/// the tests call it without a request.
fn add(page: Option<String>, flow: Option<String>, kind: &'static str, origin: String, headless: bool) -> Open {
    static N: AtomicU64 = AtomicU64::new(0);
    let key = page.map(|p| format!("page {p}")).or_else(|| flow.map(|f| format!("flow {f}"))).unwrap_or_else(|| format!("stream {}", N.fetch_add(1, Ordering::Relaxed)));
    let now = Instant::now();
    let mut t = table().lock().unwrap_or_else(|e| e.into_inner());
    t.retain(|_, p| p.gone.is_none_or(|g| now.duration_since(g) < KEEP));
    let p = t.entry(key.clone()).or_insert_with(|| Page { origin, headless, first: now, since: wbs_log::timestamp(), open: BTreeMap::new(), gone: None });
    *p.open.entry(kind).or_insert(0) += 1;
    p.gone = None;
    Open { key, kind }
}

/// Gives the pages with a stream open, the oldest first: origin, headless, open_s (seconds), since (wall time) and
/// the open streams by kind.
///
/// Why: `with_pages` adds it to GET /api/computer; the CM444 face lists it ("3 pages, 2 headless, open 7 h").
pub(crate) fn list() -> Value {
    let t = table().lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<&Page> = t.values().filter(|p| p.gone.is_none()).collect();
    v.sort_by_key(|p| p.first);
    Value::Array(v.iter().map(|p| json!({"origin": p.origin, "headless": p.headless, "open_s": p.first.elapsed().as_secs(), "since": p.since, "streams": p.open})).collect())
}

/// Adds `pages` (crate `list`) to the JSON answer of GET /api/computer. Other paths and other answers stay as they are.
///
/// Why: the table is in the process that the pages connect to (the supervisor), and CM444 can run in a rack process.
/// http.rs (`do_get`) calls it for each GET, so the plain GET and the flow both get the list.
pub(crate) fn with_pages(path: &str, r: crate::http::RouteResult) -> crate::http::RouteResult {
    if path != "/api/computer" || crate::racks::rack().is_some() {
        return r;
    }
    match r {
        Ok(crate::http::Reply::Json(s, b)) => {
            let Ok(mut v) = serde_json::from_slice::<Value>(&b) else { return Ok(crate::http::Reply::Json(s, b)) };
            if let Some(o) = v.as_object_mut() {
                o.insert("pages".into(), list());
            }
            Ok(wbs_plugin::json_reply(&v))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives the listed pages of `origin`. Why: other tests of this crate can add pages to the same table.
    fn of(origin: &str) -> Vec<Value> {
        list().as_array().unwrap().iter().filter(|p| p["origin"] == origin).cloned().collect()
    }

    #[test]
    fn headless_is_seen_in_the_user_agent_or_the_brands() {
        assert!(is_headless("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/131.0.0.0 Safari/537.36", ""));
        assert!(is_headless("Mozilla/5.0 Chrome/131", "\"HeadlessChrome\";v=\"131\""));
        assert!(!is_headless("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36", "\"Chromium\";v=\"131\""));
    }

    #[test]
    fn a_page_holds_its_streams_and_leaves_when_they_close() {
        let o = "https://test-a.wbsps.ca";
        let flow = add(Some("tab1".into()), Some("f1".into()), "flow", o.into(), true);
        let meters = add(Some("tab1".into()), None, "meters", o.into(), true);
        let other = add(None, Some("f2".into()), "flow", o.into(), false);
        let l = of(o);
        assert_eq!(l.len(), 2);
        let tab = l.iter().find(|p| p["headless"] == true).unwrap();
        assert_eq!(tab["streams"], json!({"flow": 1, "meters": 1}));
        assert!(tab["open_s"].as_u64().is_some());
        drop(flow);
        assert_eq!(of(o).iter().find(|p| p["headless"] == true).unwrap()["streams"], json!({"meters": 1}));
        drop(meters);
        drop(other);
        assert!(of(o).is_empty());
    }

    #[test]
    fn a_page_that_comes_back_keeps_its_first_time() {
        let o = "https://test-b.wbsps.ca";
        let s = add(Some("tab2".into()), None, "meters", o.into(), false);
        let since = of(o)[0]["since"].clone();
        drop(s);
        std::thread::sleep(Duration::from_millis(1100));
        let _s = add(Some("tab2".into()), None, "meters", o.into(), false);
        let l = of(o);
        assert_eq!(l[0]["since"], since);
        assert!(l[0]["open_s"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn computer_gets_the_pages_other_paths_do_not() {
        let body = serde_json::to_vec(&json!({"seen": true})).unwrap();
        let r = with_pages("/api/computer", Ok(crate::http::Reply::Json(200, body.clone()))).unwrap();
        let crate::http::Reply::Json(_, b) = r else { panic!("not JSON") };
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert!(v["pages"].is_array() && v["seen"] == true);
        let r = with_pages("/api/status", Ok(crate::http::Reply::Json(200, body.clone()))).unwrap();
        assert!(matches!(r, crate::http::Reply::Json(_, b) if b == body));
    }
}
