// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pages connected to the Tap: each page's origin, headless or not, connected since, and its open streams.
//!
//! Why a separate file: the table of pages is one job, apart from the routes (http.rs) and the streams (stream.rs).
//! XTM.WBSps.ca#102: in the review, three headless Chromes that another session forgot ran for 7 hours. They used approximately
//! 180 percent CPU (Central Processing Unit) and 4 gigabytes, and held the Tap's flows and meter streams. The CM444 COMPUTER showed threads, but no pages.
//!
//! - http.rs (`to_stream`) and racks/forward.rs (`tunnel`) call `open` for each long-lived stream. The stream thread
//!   holds the `Open` until the stream ends.
//! - A page is known by the `page=` of its stream URL (Uniform Resource Locator) (the XTM (Ward-Beck XTM console) sends one id for each tab). A flow without `page=` is
//!   known by its `id=`. Another stream without `page=` is a page of its own.
//! - http.rs (`do_get`) adds `pages` to the answer of GET /api/computer (`with_pages`). Thus the list is the list of
//!   the process that the pages connect to, also when CM444 runs in a rack process.
//! - GET /api/sound?clients=1 also gets `pages`: the pages connected now. A page is connected while it holds a stream,
//!   or for 15 seconds after it asked GET /api/sound?page=<id> (the XTM asks each 5 seconds while its tab shows), so a
//!   page that shows no live meter counts too. The list of GET /api/computer stays the pages with a stream.
//! - No IP (Internet Protocol) addresses: the guard lets only Ward-Beck origins in, and the list shows only these origins.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::server::Request;

/// A page with no stream open stays in the table this long (not listed). Why: a stream that opens again (a lost
/// connection, a tab that shows again) keeps its page's "connected since".
const KEEP: Duration = Duration::from_secs(60);

/// A page that asked for the sound server's state is connected for this long. Why: the XTM asks each 5 seconds.
const ASKED: Duration = Duration::from_secs(15);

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
    /// The last time that the page asked GET /api/sound?page=.
    asked: Option<Instant>,
}

/// Gives the table of pages, by page key. Why: the stream threads and the API (Application Programming Interface) share it through one lock.
fn table() -> &'static Mutex<HashMap<String, Page>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Page>>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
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
        let mut pages = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(page) = pages.get_mut(&self.key) {
            if let Some(stream_count) = page.open.get_mut(self.kind) {
                *stream_count = stream_count.saturating_sub(1);
                if *stream_count == 0 {
                    page.open.remove(self.kind);
                }
            }
            if page.open.is_empty() {
                page.gone = Some(Instant::now());
            }
        }
    }
}

/// Gives the value of `name=` in a query, if it has one (at most 64 bytes). Why: the page key comes from the stream URL.
fn query_value(query: &str, name: &str) -> Option<String> {
    let value = query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))?;
    let value = wbs_plugin::reply::unquote_plus(value);
    (!value.is_empty() && value.len() <= 64).then_some(value)
}

/// Tells if a page is a headless browser, from its User-Agent (or its Sec-CH-UA brands).
///
/// Why: a headless Chrome that a test left running is the page that an operator must find. Chrome and Chromium in
/// headless mode give "HeadlessChrome"; other tools give "Headless".
pub(crate) fn is_headless(user_agent: &str, client_hint_brands: &str) -> bool {
    [user_agent, client_hint_brands].iter().any(|text| text.to_ascii_lowercase().contains("headless"))
}

/// Gives the origin to list for a request: its Origin header, else "this Tap's page".
///
/// Why: the Tap's own page (same origin) sends no Origin. The Host header can be an IP address, and the list shows
/// no IP addresses.
fn origin_name(request: &Request) -> String {
    match request.header("Origin").map(str::trim) {
        Some(origin) if !origin.is_empty() && origin != "null" => origin.chars().filter(|character| !character.is_control()).take(80).collect(),
        _ => "this Tap's page".into(),
    }
}

/// Records a stream of a page that opens. Gives the `Open` that the stream thread holds, or `None` for a path that is
/// not a page stream, and in a rack process (the supervisor keeps the table).
///
/// Why: http.rs and racks/forward.rs call it when they move a stream to its own thread.
pub(crate) fn open(request: &Request) -> Option<Open> {
    if crate::racks::rack().is_some() {
        return None;
    }
    let (path, query) = crate::http::split_target(&request.url);
    let kind = KINDS.iter().find(|(prefix, _)| if prefix.ends_with('/') { path.starts_with(prefix) } else { path == *prefix })?.1;
    let user_agent = request.header("User-Agent").unwrap_or("");
    let client_hint_brands = request.header("Sec-CH-UA").unwrap_or("");
    Some(add(query_value(&query, "page"), (kind == "flow").then(|| query_value(&query, "id")).flatten(), kind, origin_name(request), is_headless(user_agent, client_hint_brands)))
}

/// Adds one stream of `kind` to the page `page` (else the flow `flow`, else a page of its own). Why: `open` calls it;
/// the tests call it without a request.
fn add(page: Option<String>, flow: Option<String>, kind: &'static str, origin: String, headless: bool) -> Open {
    static STREAM_NUMBER: AtomicU64 = AtomicU64::new(0);
    let key = page
        .map(|page_id| format!("page {page_id}"))
        .or_else(|| flow.map(|flow_id| format!("flow {flow_id}")))
        .unwrap_or_else(|| format!("stream {}", STREAM_NUMBER.fetch_add(1, Ordering::Relaxed)));
    let now = Instant::now();
    let mut pages = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    drop_old(&mut pages, now);
    let entry = pages.entry(key.clone()).or_insert_with(|| Page { origin, headless, first: now, since: wbs_log::timestamp(), open: BTreeMap::new(), gone: None, asked: None });
    *entry.open.entry(kind).or_insert(0) += 1;
    entry.gone = None;
    Open { key, kind }
}

/// Removes each page that holds no stream and was not seen for a time. Why: the table must not grow.
fn drop_old(pages: &mut HashMap<String, Page>, now: Instant) {
    let recent = |time: Option<Instant>| time.is_some_and(|at| now.duration_since(at) < KEEP);
    pages.retain(|_, kept| !kept.open.is_empty() || recent(kept.gone) || recent(kept.asked));
}

/// Records that the page of this request asked for the state of the sound server (GET /api/sound?page=).
///
/// Why: http.rs calls it, so a page with no stream open is counted too.
pub(crate) fn asked(request: &Request) {
    if crate::racks::rack().is_some() {
        return;
    }
    let (path, query) = crate::http::split_target(&request.url);
    let Some(page_id) = query_value(&query, "page").filter(|_| path == "/api/sound") else { return };
    let user_agent = request.header("User-Agent").unwrap_or("");
    let client_hint_brands = request.header("Sec-CH-UA").unwrap_or("");
    note(&page_id, origin_name(request), is_headless(user_agent, client_hint_brands));
}

/// Notes one question of the page `page_id`. Why: `asked` calls it; the tests call it without a request.
fn note(page_id: &str, origin: String, headless: bool) {
    let now = Instant::now();
    let mut pages = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    drop_old(&mut pages, now);
    let entry = pages.entry(format!("page {page_id}")).or_insert_with(|| Page { origin, headless, first: now, since: wbs_log::timestamp(), open: BTreeMap::new(), gone: None, asked: None });
    entry.asked = Some(now);
}

/// Gives the pages connected now, the oldest first: those with a stream open and those that asked a short time ago.
///
/// Why: GET /api/sound?clients=1 says how many users are connected to the Tap.
fn connected() -> Value {
    let pages = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    listed(pages.values().filter(|page| !page.open.is_empty() || page.asked.is_some_and(|at| at.elapsed() < ASKED)).collect())
}

/// Gives the JSON (JavaScript Object Notation) list of `pages`, the oldest first.
fn listed(mut pages: Vec<&Page>) -> Value {
    pages.sort_by_key(|page| page.first);
    Value::Array(pages.iter().map(|page| json!({"origin": page.origin, "headless": page.headless, "open_s": page.first.elapsed().as_secs(), "since": page.since, "streams": page.open})).collect())
}

/// Gives the pages with a stream open, the oldest first: origin, headless, open_s (seconds), since (wall time) and
/// the open streams by kind.
///
/// Why: `with_pages` adds it to GET /api/computer; the CM444 face lists it ("3 pages, 2 headless, open 7 h", the face's own text).
pub(crate) fn list() -> Value {
    let pages = table().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    listed(pages.values().filter(|page| !page.open.is_empty()).collect())
}

/// Adds `pages` to the JSON answer of GET /api/computer (`list`) and of GET /api/sound?clients=1 (`connected`). Other
/// paths and other answers stay as they are.
///
/// Why: the table is in the process that the pages connect to (the supervisor), and CM444 can run in a rack process.
/// http.rs (`do_get`) calls it for each GET, so the plain GET and the flow both get the list.
pub(crate) fn with_pages(path: &str, query: &str, result: crate::http::RouteResult) -> crate::http::RouteResult {
    let pages: fn() -> Value = match path {
        "/api/computer" => list,
        "/api/sound" if query_value(query, "clients").is_some() => connected,
        _ => return result,
    };
    if crate::racks::rack().is_some() {
        return result;
    }
    // A split Tap gets the answer of a rack as bytes with their headers (racks/forward.rs `to_reply`), one process as
    // JSON. Why both: with JSON only, a split Tap listed no pages.
    let body = match &result {
        Ok(crate::http::Reply::Json(_, body)) => body,
        Ok(crate::http::Reply::Raw(_, _, body)) => body,
        _ => return result,
    };
    let Ok(mut answer) = serde_json::from_slice::<Value>(body) else { return result };
    let Some(object) = answer.as_object_mut() else { return result };
    object.insert("pages".into(), pages());
    let joined = answer.to_string().into_bytes();
    result.map(|reply| match reply {
        crate::http::Reply::Raw(status, headers, _) => crate::http::Reply::Raw(status, headers, joined),
        crate::http::Reply::Json(status, _) => crate::http::Reply::Json(status, joined),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives the listed pages of `origin`. Why: other tests of this crate can add pages to the same table.
    fn of(origin: &str) -> Vec<Value> {
        list().as_array().unwrap().iter().filter(|page| page["origin"] == origin).cloned().collect()
    }

    #[test]
    fn headless_is_seen_in_the_user_agent_or_the_brands() {
        assert!(is_headless("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/131.0.0.0 Safari/537.36", ""));
        assert!(is_headless("Mozilla/5.0 Chrome/131", "\"HeadlessChrome\";v=\"131\""));
        assert!(!is_headless("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36", "\"Chromium\";v=\"131\""));
    }

    #[test]
    fn a_page_holds_its_streams_and_leaves_when_they_close() {
        let origin = "https://test-a.wbsps.ca";
        let flow = add(Some("tab1".into()), Some("f1".into()), "flow", origin.into(), true);
        let meters = add(Some("tab1".into()), None, "meters", origin.into(), true);
        let other = add(None, Some("f2".into()), "flow", origin.into(), false);
        let listed = of(origin);
        assert_eq!(listed.len(), 2);
        let tab = listed.iter().find(|page| page["headless"] == true).unwrap();
        assert_eq!(tab["streams"], json!({"flow": 1, "meters": 1}));
        assert!(tab["open_s"].as_u64().is_some());
        drop(flow);
        assert_eq!(of(origin).iter().find(|page| page["headless"] == true).unwrap()["streams"], json!({"meters": 1}));
        drop(meters);
        drop(other);
        assert!(of(origin).is_empty());
    }

    #[test]
    fn a_page_that_comes_back_keeps_its_first_time() {
        let origin = "https://test-b.wbsps.ca";
        let stream = add(Some("tab2".into()), None, "meters", origin.into(), false);
        let since = of(origin)[0]["since"].clone();
        drop(stream);
        std::thread::sleep(Duration::from_millis(1100));
        let _stream = add(Some("tab2".into()), None, "meters", origin.into(), false);
        let listed = of(origin);
        assert_eq!(listed[0]["since"], since);
        assert!(listed[0]["open_s"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn a_page_that_asked_is_connected_but_not_on_the_computer_list() {
        let origin = "https://test-c.wbsps.ca";
        note("tab3", origin.into(), false);
        note("tab3", origin.into(), false);
        assert!(of(origin).is_empty());
        let asked: Vec<Value> = connected().as_array().unwrap().iter().filter(|page| page["origin"] == origin).cloned().collect();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0]["streams"], json!({}));
    }

    #[test]
    fn computer_gets_the_pages_other_paths_do_not() {
        let body = serde_json::to_vec(&json!({"seen": true})).unwrap();
        let reply = with_pages("/api/computer", "", Ok(crate::http::Reply::Json(200, body.clone()))).unwrap();
        let crate::http::Reply::Json(_, answer_body) = reply else { panic!("not JSON") };
        let answer: Value = serde_json::from_slice(&answer_body).unwrap();
        assert!(answer["pages"].is_array() && answer["seen"] == true);
        let reply = with_pages("/api/status", "", Ok(crate::http::Reply::Json(200, body.clone()))).unwrap();
        assert!(matches!(reply, crate::http::Reply::Json(_, answer_body) if answer_body == body));
        // A rack's answer, as a split Tap gets it: bytes with their headers.
        let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        let reply = with_pages("/api/sound", "clients=1", Ok(crate::http::Reply::Raw(200, headers.clone(), body))).unwrap();
        let crate::http::Reply::Raw(200, kept, joined) = reply else { panic!("not the rack's kind of answer") };
        assert_eq!(kept, headers);
        assert!(serde_json::from_slice::<Value>(&joined).unwrap()["pages"].is_array());
    }
}
