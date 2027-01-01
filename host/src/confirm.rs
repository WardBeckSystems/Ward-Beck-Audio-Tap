// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONFIRM ON THE TAP: a destructive request from a hosted web page waits until a person confirms it on the Tap's own
//! page (/tap/confirm).
//!
//! Why: the guard (wbs_common::guard) says which pages may talk to the Tap. A listed page with an XSS (cross-site
//! scripting) fault, or a taken-over host, could still stop the Tap, change its profile or install code.
//!
//! - **Held:** a POST that `description_of` names, with an Origin that is not a page of this computer. The answer is 428
//!   with `{"confirm": {"identifier", "page", "expires_seconds"}}`, and the request does not run.
//! - **Not held:** a program with no Origin (curl, the installers, a second start of the Tap), and a page that this
//!   computer serves (the Tap's own pages, the panel ports, a development server).
//! - **Refused:** the same request from an application of the Tap (`sent_by_the_tap`). The control protocols do not offer
//!   these routes (`endpoints` of their plugins), and LOGIC may not call them. A Companion plugin cannot call the Tap
//!   that runs it at all (apps/x-companions/node/guard.mjs).
//! - **Confirmed:** only by POST /api/confirm from /tap/confirm on the Tap port: the caller is on this computer, its
//!   Origin is the address it asks, and it gives the token of that one request. A hosted page cannot read the token,
//!   cannot send that Origin, and cannot put the page in a frame.
//! - The asking page reads the outcome with GET /api/confirm/<identifier>.
//! - **Limit:** a page of this computer is trusted. That includes a copy of the site that the Tap serves (the same
//!   address as /tap/confirm, so it can also confirm) and a panel port that serves files fetched from the web.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::server::Request;
use wbs_common::guard::{is_loopback, same_secret};

/// The page that confirms (host/web/confirm.html). It is built into the Tap, apart from /tap, which the XTM (Ward-Beck XTM console) replaces.
pub const PAGE: &str = include_str!("../web/confirm.html");

/// The headers of the page: no frame may hold it (a hosted page would put it under the mouse of the user), and it
/// loads nothing from another host.
pub const PAGE_HEADERS: [(&str, &str); 4] = [
    ("Content-Type", "text/html; charset=utf-8"),
    ("X-Frame-Options", "DENY"),
    ("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"),
    ("Cache-Control", "no-store"),
];

/// How long a request waits for a person, and how long its outcome stays readable after that.
const LIFE: Duration = Duration::from_secs(300);
/// The longest wait for the asking page to read an outcome, before the Tap restarts or stops (`wait_for_readers`).
const READ_WAIT: Duration = Duration::from_secs(3);
/// The most requests that wait at one time. Why: a hostile page must not grow the memory or bury the real request.
const MAXIMUM_WAITING: usize = 8;
/// The most entries that stay, waiting and finished together.
const MAXIMUM_ENTRIES: usize = 32;
/// The longest body that is held. Why: the page shows all of it, so that nothing that runs stays out of sight.
const MAXIMUM_BODY: usize = 8192;
/// The longest body of a restore of the settings (POST /api/settings). Why: a console file holds the state of each
/// application, which is far more than the choice that the other routes send.
const MAXIMUM_SETTINGS_BODY: usize = 2 << 20;
/// The most bytes of all the bodies that wait at one time. Why: the Tap's own page reads them all again and again.
const MAXIMUM_WAITING_BYTES: usize = 4 << 20;

/// Tells what a POST of `path` with `body` would do, when a person must confirm it. None: it runs at once.
///
/// Why: the routes that stop the Tap, restart it, change what it carries or bring in code. The reads and the harmless
/// choices of the same routes (status, check, later, never) stay free, because the pages send them on their own.
pub fn description_of(path: &str, body: &[u8]) -> Option<&'static str> {
    let fields = || serde_json::from_slice::<Map<String, Value>>(body).unwrap_or_default();
    match path {
        "/api/abandon" => Some("Stop the Audio Tap and restore the sound devices"),
        "/api/processes/upgrade" => Some("Restart the processes of the Audio Tap"),
        "/api/modules" => Some("Change which modules the Audio Tap carries"),
        "/api/settings" => Some("Overwrite the saved settings of the Audio Tap with a console file, and restart it"),
        "/api/profile" => Some("Change the install profile or TEST MODE"),
        "/api/companions" => match fields().get("do").and_then(Value::as_str) {
            Some("import") => Some("Download a companion plugin and install it"),
            Some("capture") => Some("Download and run every companion plugin to capture its face"),
            Some("remove") => Some("Remove a companion plugin and its settings"),
            _ => None,
        },
        "/api/site/update" => {
            let fields = fields();
            if fields.get("channel").is_some_and(Value::is_string) {
                return Some("Change the update channel of the site");
            }
            match fields.get("do").and_then(Value::as_str) {
                Some("now") => Some("Download a new site and put it in place"),
                Some("rollback") => Some("Put the earlier site back"),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The User-Agent of the requests that the applications of the Tap make: the default of their library for HTTP
/// (HyperText Transfer Protocol), and the name that some of them give.
const TAP_USER_AGENTS: [&str; 2] = ["ureq/", "ward-beck-audio-tap/"];

/// Tells if an application of the Tap made `request`. None of them has a reason to ask what `description_of` names.
///
/// Why: a page can type the address of a device (a vision mixer, a multiviewer …) in the Tap, and the Tap then sends its
/// commands there, from this computer and with no Origin. The address of the Tap itself would pass by the confirmation.
pub fn sent_by_the_tap(request: &Request) -> bool {
    request.header("User-Agent").is_some_and(|agent| TAP_USER_AGENTS.iter().any(|name| agent.to_ascii_lowercase().starts_with(name)))
}

/// Tells if `origin` is a page that this computer serves (http or https, a loopback name, any port).
pub fn page_of_this_computer(origin: &str) -> bool {
    let lowered = origin.to_ascii_lowercase();
    let Some(rest) = lowered.strip_prefix("http://").or_else(|| lowered.strip_prefix("https://")) else { return false };
    loopback_name(rest)
}

/// Tells if "host[:port]" names this computer by a loopback name.
fn loopback_name(host_and_port: &str) -> bool {
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| {
        host_and_port.strip_prefix(name).is_some_and(|port| port.is_empty() || port.strip_prefix(':').is_some_and(|digits| digits.parse::<u16>().is_ok()))
    })
}

/// Tells if the request comes from the Tap's own page: the caller is on this computer, asks a loopback name, and any
/// Origin it sends is that same address. `origin_needed`: a decision must name its Origin, which a browser always
/// does on a POST.
pub fn from_own_page(request: &Request, origin_needed: bool) -> bool {
    if !is_loopback(request.remote.map(|address| address.ip())) {
        return false;
    }
    let Some(host) = request.header("Host").map(str::to_ascii_lowercase).filter(|host| loopback_name(host)) else { return false };
    if request.header("Sec-Fetch-Site").is_some_and(|site| site != "same-origin" && site != "none") {
        return false;
    }
    match request.header("Origin") {
        Some(origin) => origin.eq_ignore_ascii_case(&format!("http://{host}")),
        None => !origin_needed,
    }
}

/// Where a held request stands.
#[derive(Debug, PartialEq)]
enum State {
    Waiting,
    Running,
    /// The status and body that the route answered.
    Done(u16, Vec<u8>),
    Refused,
}

/// One held request.
struct Held {
    identifier: String,
    token: String,
    origin: String,
    what: &'static str,
    path: String,
    query: String,
    request: Request,
    /// When it was made, and then when it was decided or finished: LIFE counts from here.
    since: Instant,
    /// Confirmed, and the asking page has not read the outcome.
    unread: bool,
    state: State,
}

/// The requests that wait, and the outcomes of the last ones.
#[derive(Default)]
pub struct Desk {
    entries: Vec<Held>,
}

/// The one desk of this Tap (the supervisor of a split Tap holds it).
pub static DESK: Mutex<Desk> = Mutex::new(Desk { entries: Vec::new() });

/// Gives the body as the page shows it: all of it, and JSON (JavaScript Object Notation) written again, so that what a
/// person reads is what the route reads (of a key that comes twice, the last value; no padding of spaces).
fn shown_body(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body).map_or_else(|_| String::from_utf8_lossy(body).into_owned(), |value| value.to_string())
}

/// Gives the names of the state files that a restore of the settings writes, for the Tap's own page: a person sees
/// them without reading the whole body. Empty for each other route.
fn state_file_names(path: &str, body: &[u8]) -> Vec<String> {
    if path != "/api/settings" {
        return Vec::new();
    }
    let value = serde_json::from_slice::<Value>(body).unwrap_or_default();
    value["files"].as_object().map(|files| files.keys().cloned().collect()).unwrap_or_default()
}

/// Gives a copy of a request, to run it later.
fn copy_of(request: &Request) -> Request {
    Request {
        method: request.method.clone(),
        url: request.url.clone(),
        http11: request.http11,
        headers: request.headers.clone(),
        remote: request.remote,
        body: request.body.clone(),
        body_error: request.body_error.clone(),
    }
}

/// Gives 128 random bits as hexadecimal text, or None when the system gives no randomness.
fn random_text() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Desk {
    /// Forgets what is older than LIFE. A request that runs now stays.
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|held| held.state == State::Running || now.saturating_duration_since(held.since) < LIFE);
    }

    /// Holds `request` and gives its identifier. The same request again, while it waits, keeps one entry.
    /// Err: the status and the reason.
    pub fn hold(&mut self, request: &Request, path: &str, query: &str, origin: &str, what: &'static str, now: Instant) -> Result<String, (u16, &'static str)> {
        self.prune(now);
        let longest = if path == "/api/settings" { MAXIMUM_SETTINGS_BODY } else { MAXIMUM_BODY };
        if request.body.len() > longest {
            return Err((413, "the request is too long to show on the Tap, so it cannot be confirmed"));
        }
        if let Some(held) = self.entries.iter().find(|held| held.state == State::Waiting && held.origin == origin && held.path == path && held.query == query && held.request.body == request.body) {
            return Ok(held.identifier.clone());
        }
        if self.entries.iter().filter(|held| held.state == State::Waiting).count() >= MAXIMUM_WAITING {
            return Err((429, "too many requests already wait on the Tap: confirm or refuse them first"));
        }
        let waiting_bytes: usize = self.entries.iter().filter(|held| held.state == State::Waiting).map(|held| held.request.body.len()).sum();
        if waiting_bytes + request.body.len() > MAXIMUM_WAITING_BYTES {
            return Err((429, "too much already waits on the Tap: confirm or refuse it first"));
        }
        if self.entries.len() >= MAXIMUM_ENTRIES {
            if let Some(oldest) = self.entries.iter().position(|held| matches!(held.state, State::Done(..) | State::Refused)) {
                self.entries.remove(oldest);
            }
        }
        let (Some(identifier), Some(token)) = (random_text(), random_text()) else {
            return Err((503, "this system gives no random numbers, so the request cannot be held"));
        };
        self.entries.push(Held { identifier: identifier.clone(), token, origin: origin.to_string(), what, path: path.to_string(), query: query.to_string(), request: copy_of(request), since: now, unread: false, state: State::Waiting });
        Ok(identifier)
    }

    /// The list for the Tap's own page, with the token of each request. The caller must have passed `from_own_page`.
    pub fn waiting(&mut self, now: Instant) -> Value {
        self.prune(now);
        let entries: Vec<Value> = self
            .entries
            .iter()
            .filter(|held| held.state == State::Waiting)
            .map(|held| {
                json!({
                    "identifier": held.identifier,
                    "token": held.token,
                    "origin": held.origin,
                    "what": held.what,
                    "path": held.path,
                    "body": shown_body(&held.request.body),
                    "files": state_file_names(&held.path, &held.request.body),
                    "expires_seconds": LIFE.saturating_sub(now.saturating_duration_since(held.since)).as_secs(),
                })
            })
            .collect();
        json!({ "waiting": entries })
    }

    /// The outcome of one request, for the page that asked (`asker` None: the Tap's own page). None: not there, or not
    /// this asker's.
    pub fn outcome(&mut self, identifier: &str, asker: Option<&str>, now: Instant) -> Option<Value> {
        self.prune(now);
        let held = self.entries.iter_mut().find(|held| held.identifier == identifier && asker.is_none_or(|origin| origin == held.origin))?;
        if asker.is_some() && matches!(held.state, State::Done(..)) {
            held.unread = false;
        }
        Some(match &held.state {
            State::Waiting => json!({"state": "waiting"}),
            State::Running => json!({"state": "running"}),
            State::Refused => json!({"state": "refused"}),
            State::Done(status, body) => json!({"state": "done", "status": status, "body": serde_json::from_slice::<Value>(body).unwrap_or(Value::Null)}),
        })
    }

    /// Takes a decision. With `approve`, gives the request to run, its path and query; it can be taken one time only.
    /// Err: the status and the reason.
    pub fn decide(&mut self, identifier: &str, token: &str, approve: bool, now: Instant) -> Result<Option<(Request, String, String)>, (u16, &'static str)> {
        self.prune(now);
        let held = self.entries.iter_mut().find(|held| held.identifier == identifier).ok_or((404, "no such request: it may have expired"))?;
        if !same_secret(token.as_bytes(), held.token.as_bytes()) {
            return Err((403, "wrong token"));
        }
        if held.state != State::Waiting {
            return Err((409, "this request is already decided"));
        }
        held.since = now;
        if !approve {
            held.state = State::Refused;
            held.request.body = Vec::new();
            return Ok(None);
        }
        held.state = State::Running;
        held.unread = true;
        let run = (copy_of(&held.request), held.path.clone(), held.query.clone());
        // It runs one time: the desk need not keep the body.
        held.request.body = Vec::new();
        Ok(Some(run))
    }

    /// Keeps the answer of a request that ran, readable for LIFE from now.
    pub fn finish(&mut self, identifier: &str, status: u16, body: Vec<u8>, now: Instant) {
        if let Some(held) = self.entries.iter_mut().find(|held| held.identifier == identifier) {
            held.state = State::Done(status, body);
            held.since = now;
        }
    }

    /// Tells if a confirmed request has an outcome that its asking page has not read yet.
    fn unread(&self) -> bool {
        self.entries.iter().any(|held| held.unread)
    }
}

/// Waits, at most READ_WAIT, until each asking page has read the outcome of its confirmed request. Returns at once when
/// there is none.
///
/// Why: the outcomes are in the memory of this process. A confirmed module choice runs the Tap again and a confirmed
/// ABANDON stops it: the page, which asks each second, must read "done" first, or it says that nothing changed.
pub fn wait_for_readers() {
    let end = Instant::now() + READ_WAIT;
    while Instant::now() < end && DESK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).unread() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A POST as the server reads it.
    fn post(headers: &[(&str, &str)], body: &str) -> Request {
        Request {
            method: "POST".into(),
            url: "/api/profile".into(),
            http11: true,
            headers: headers.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect(),
            remote: Some("127.0.0.1:50000".parse().unwrap()),
            body: body.as_bytes().to_vec(),
            body_error: None,
        }
    }

    #[test]
    fn destructive_requests_are_named_and_harmless_ones_are_not() {
        for (path, body) in [
            ("/api/abandon", ""),
            ("/api/processes/upgrade", ""),
            ("/api/modules", r#"{"modules":["router"]}"#),
            ("/api/settings", r#"{"files":{"router.json":{}}}"#),
            ("/api/profile", r#"{"profile":"full"}"#),
            ("/api/companions", r#"{"do":"import","module":"a"}"#),
            ("/api/site/update", r#"{"do":"now"}"#),
            ("/api/site/update", r#"{"channel":"nightly"}"#),
        ] {
            assert!(description_of(path, body.as_bytes()).is_some(), "{path} {body}");
        }
        for (path, body) in [("/api/companions", r#"{"do":"status"}"#), ("/api/site/update", r#"{"do":"later"}"#), ("/api/site/update", "not JSON"), ("/api/router", "{}")] {
            assert!(description_of(path, body.as_bytes()).is_none(), "{path} {body}");
        }
    }

    #[test]
    fn only_a_loopback_origin_is_a_page_of_this_computer() {
        for origin in ["http://127.0.0.1:8467", "http://localhost:5173", "https://[::1]", "HTTP://LOCALHOST"] {
            assert!(page_of_this_computer(origin), "{origin}");
        }
        for origin in ["https://xtm.wbsps.ca", "http://127.0.0.1.evil.example", "http://localhost.evil.example:80", "http://127.0.0.1:8467.evil.example", "null"] {
            assert!(!page_of_this_computer(origin), "{origin}");
        }
    }

    /// A listed page cannot pass for the Tap's own page, so it cannot read a token or confirm.
    #[test]
    fn a_hosted_page_is_not_the_own_page() {
        let host = ("Host", "127.0.0.1:8467");
        assert!(from_own_page(&post(&[host, ("Origin", "http://127.0.0.1:8467")], ""), true));
        assert!(from_own_page(&post(&[host], ""), false));
        assert!(!from_own_page(&post(&[host], ""), true));
        for origin in ["https://xtm.wbsps.ca", "http://127.0.0.1:5173", "http://localhost:8467", "null"] {
            assert!(!from_own_page(&post(&[host, ("Origin", origin)], ""), false), "{origin}");
        }
        assert!(!from_own_page(&post(&[host, ("Sec-Fetch-Site", "cross-site")], ""), false));
        assert!(!from_own_page(&post(&[("Host", "evil.example"), ("Origin", "http://evil.example")], ""), true));
        let mut other_computer = post(&[host, ("Origin", "http://127.0.0.1:8467")], "");
        other_computer.remote = Some("192.0.2.7:50000".parse().unwrap());
        assert!(!from_own_page(&other_computer, true));
    }

    #[test]
    fn a_request_runs_once_only_with_its_token() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let request = post(&[], r#"{"test_mode":true}"#);
        let identifier = desk.hold(&request, "/api/profile", "", "https://xtm.wbsps.ca", "Change", now).unwrap();
        assert_eq!(desk.hold(&request, "/api/profile", "", "https://xtm.wbsps.ca", "Change", now).unwrap(), identifier, "a retry is one entry");
        let token = desk.waiting(now)["waiting"][0]["token"].as_str().unwrap().to_string();
        assert_eq!(desk.decide(&identifier, "guess", true, now).err().map(|refusal| refusal.0), Some(403));
        let (held, path, _) = desk.decide(&identifier, &token, true, now).unwrap().unwrap();
        assert_eq!((path.as_str(), held.body), ("/api/profile", request.body.clone()));
        assert_eq!(desk.decide(&identifier, &token, true, now).err().map(|refusal| refusal.0), Some(409));
        desk.finish(&identifier, 200, br#"{"test_mode":true}"#.to_vec(), now);
        assert!(desk.unread(), "the asking page has not read it");
        assert!(desk.outcome(&identifier, None, now).is_some() && desk.unread(), "the Tap's own page is not the asker");
        assert_eq!(desk.outcome(&identifier, Some("https://xtm.wbsps.ca"), now).unwrap()["body"]["test_mode"], true);
        assert!(!desk.unread());
        assert!(desk.outcome(&identifier, Some("https://ward-beck.ca"), now).is_none(), "another page does not read it");
    }

    /// A request confirmed late, or one that runs long, keeps its outcome for the whole LIFE after it ends.
    #[test]
    fn an_outcome_stays_after_the_request_ends() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let identifier = desk.hold(&post(&[], "{}"), "/api/companions", "", "https://xtm.wbsps.ca", "Change", now).unwrap();
        let token = desk.waiting(now)["waiting"][0]["token"].as_str().unwrap().to_string();
        let late = now + LIFE - Duration::from_secs(1);
        desk.decide(&identifier, &token, true, late).unwrap();
        let ended = late + LIFE * 2;
        desk.finish(&identifier, 200, b"{}".to_vec(), ended);
        assert_eq!(desk.outcome(&identifier, None, ended + LIFE - Duration::from_secs(1)).unwrap()["state"], "done");
        assert!(desk.outcome(&identifier, None, ended + LIFE).is_none());
    }

    /// The page shows all that will run: no part is cut off, padding is gone and the last of two equal keys is shown.
    #[test]
    fn the_whole_body_is_shown() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let body = format!(r#"{}{{"do":"status","note":"{}","module":"first","do":"remove","module":"second"}}"#, " ".repeat(500), "a".repeat(500));
        desk.hold(&post(&[], &body), "/api/companions", "", "https://xtm.wbsps.ca", "Change", now).unwrap();
        let shown = desk.waiting(now)["waiting"][0]["body"].as_str().unwrap().to_string();
        assert!(shown.starts_with(r#"{"do":"remove""#) && shown.ends_with(r#""module":"second"}"#) && !shown.contains("first"), "{shown}");
        let too_long = post(&[], &"a".repeat(MAXIMUM_BODY + 1));
        assert_eq!(desk.hold(&too_long, "/api/modules", "", "https://xtm.wbsps.ca", "Change", now).err().map(|refusal| refusal.0), Some(413));
    }

    /// A console file is longer than the other bodies: it is held, its file names are listed, and the bytes that wait
    /// have a limit.
    #[test]
    fn a_console_file_is_held_up_to_its_own_limit() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        let body = |letter: &str, length: usize| post(&[], &format!(r#"{{"files":{{"faders.json":{{}},"router.json":{{"note":"{}"}}}}}}"#, letter.repeat(length)));
        let hold = |desk: &mut Desk, request: &Request| desk.hold(request, "/api/settings", "", "https://xtm.wbsps.ca", "Restore", now);
        let identifier = hold(&mut desk, &body("a", MAXIMUM_SETTINGS_BODY - 100)).unwrap();
        assert_eq!(desk.waiting(now)["waiting"][0]["files"], json!(["faders.json", "router.json"]));
        hold(&mut desk, &body("b", MAXIMUM_SETTINGS_BODY - 100)).unwrap();
        assert_eq!(hold(&mut desk, &body("c", MAXIMUM_SETTINGS_BODY - 100)).err().map(|refusal| refusal.0), Some(429));
        assert_eq!(hold(&mut desk, &body("d", MAXIMUM_SETTINGS_BODY)).err().map(|refusal| refusal.0), Some(413));
        let token = desk.waiting(now)["waiting"][0]["token"].as_str().unwrap().to_string();
        let (held, _, _) = desk.decide(&identifier, &token, true, now).unwrap().unwrap();
        assert!(held.body.len() > MAXIMUM_BODY, "the request that runs has the whole body");
        assert!(hold(&mut desk, &body("c", MAXIMUM_SETTINGS_BODY - 100)).is_ok(), "a decided request frees its bytes");
    }

    #[test]
    fn requests_expire_and_the_desk_has_a_limit() {
        let (mut desk, now) = (Desk::default(), Instant::now());
        for number in 0..MAXIMUM_WAITING {
            desk.hold(&post(&[], &number.to_string()), "/api/modules", "", "https://xtm.wbsps.ca", "Change", now).unwrap();
        }
        assert_eq!(desk.hold(&post(&[], "one more"), "/api/modules", "", "https://xtm.wbsps.ca", "Change", now).err().map(|refusal| refusal.0), Some(429));
        let first = desk.waiting(now)["waiting"][0].clone();
        assert_eq!(desk.decide(first["identifier"].as_str().unwrap(), first["token"].as_str().unwrap(), true, now + LIFE).err().map(|refusal| refusal.0), Some(404));
        assert!(desk.waiting(now + LIFE)["waiting"].as_array().unwrap().is_empty());
    }

    /// A port other than the Tap port (a panel port) gives no list and takes no decision, though the page on it
    /// names its own address as its Origin.
    #[test]
    fn only_the_tap_port_confirms() {
        use std::io::Read;
        use std::net::{TcpListener, TcpStream};
        for (method, origin_needed) in [("GET", false), ("POST", true)] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let mut client = TcpStream::connect(address).unwrap();
            let mut connection = crate::server::Connection::new(listener.accept().unwrap().0);
            let request = Request {
                method: method.into(),
                url: "/api/confirm".into(),
                http11: true,
                headers: vec![("Host".to_string(), address.to_string()), ("Origin".to_string(), format!("http://{address}"))],
                remote: Some(client.local_addr().unwrap()),
                body: b"{}".to_vec(),
                body_error: None,
            };
            assert!(from_own_page(&request, origin_needed));
            crate::http::handle(&mut connection, request, None);
            drop(connection);
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 403 "), "{method}: {answer}");
        }
    }
}
