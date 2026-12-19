// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The guard: it decides which callers can talk to the Tap.
//!
//! Why: the business case audit 2026-12-10, finding 1.1: "any web page can POST to :8467, /api/abandon included".
//! Why here: the Tap port (host/src/http.rs) and the remote procedure port (modules/RPC.WBSps.ca) answer web pages by
//! the same rule (Tap #53). host/src/main.rs (the self-test) uses it too.
//!
//! The Tap binds to loopback. But a web page in the user's browser is on loopback too. Thus the guard checks each
//! request:
//!
//! - **Origin.** A browser always names the page that sends a cross-site request (`Origin`). A page cannot change
//!   it. The Tap answers only Ward-Beck pages:
//!   - the domains that the installers give local-network access (`LNA_DOMAINS`, over https, with their subdomains),
//!   - each page from this machine (`http://127.0.0.1:*`, `localhost`, `[::1]`: the dashboard, the M7880 / M7886
//!     panel ports, a dev server),
//!   - the extra origins in `WBS_ALLOW_ORIGINS` (comma-separated, `https://example.com` or `https://*.example.com`).
//!
//!   A different origin gets 403. Its preflight gets no CORS headers, so the browser stops it before it sends the request.
//! - **No Origin.** curl, scripts, plugins and the XTM's COPY CURL send no Origin. This is a process on this machine,
//!   so the guard allows it. (A browser always sends `Origin` on a cross-site POST, stream or WebSocket.)
//! - **Host (DNS rebinding).** A hostile name that resolves to 127.0.0.1 makes the browser think that it is the same
//!   origin. Thus the `Host` must be 127.0.0.1, localhost, [::1], the `WBS_BIND` address, or one of `WBS_ALLOW_HOSTS`.
//! - **CORS headers** echo the origin of the request (never `*`), with `Vary: Origin`.
//!
//! **The node ports** (IS-07 :9013, IS-12 :9014, DISCOVERY's NMOS node :9012, ST 2138 :9015) are open to the LAN, for
//! controllers that are programs and send no Origin. `node_may_write` is their rule for a web page:
//!
//! - *Reads, NMOS:* `Access-Control-Allow-Origin: *` stays, on every answer, also on an error. IS-04, IS-05 and IS-07
//!   say that "all NMOS APIs MUST implement valid CORS HTTP headers in responses to all requests", so that a control
//!   page hosted elsewhere can read a node, and they require an answer to the preflight of `staged` and `bulk`.
//! - *Writes, NMOS* (PATCH `staged`, POST `bulk`): the same paragraph calls the `*` headers "very relaxed and possibly
//!   not suitable for a production deployment": no text says that every page in the world must be able to write. Any page
//!   that the user visits could switch a receiver of the Tap. Thus a write with the Origin of an unknown page gets 403. A
//!   control page of the plant is one line in `WBS_ALLOW_ORIGINS`. The preflight still names the methods of the API
//!   (the AMWA test suite checks them); the write itself is refused. The suite sends `Origin: null`, as a sandboxed
//!   frame of a hostile page does: `WBS_ALLOW_ORIGINS=null` lets it write, on these ports only, for a test run.
//! - *IS-12* is a WebSocket: CORS does not cover it, the specification asks for nothing, and its session writes. An
//!   unknown page gets 403 at the upgrade. The IS-07 WebSocket has no command that writes: it stays open.
//! - *ST 2138* requires no CORS, and its values hold the answer of each GET of the Tap, which the Tap port gives to
//!   known pages only: an unknown page gets no CORS headers and no write.
//!
//! The guard logs each refusal one time for each origin (or host), with the path of the request.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// The domains that the installers give local-network access (linux/install.sh, windows/install.ps1,
/// macos/install.sh: LocalNetworkAccessAllowedForUrls), each with its subdomains, over https.
///
/// Why: the browser lets these pages reach the Tap, so the Tap must answer them too.
pub const LNA_DOMAINS: [&str; 12] = [
    "wbsps.ca",
    "ward-beck.ca",
    "ward-beck.com",
    "wardbecksystems.github.io",
    "apk.audio",
    "like.audio",
    "mccurdyradio.com",
    "mccurdyradio.ca",
    "mediaexchangelayer.com",
    // LEITCHclocks.com, served with the XTM (user, 2026-12-17: "it is part of the family now")
    "leitchclocks.com",
    "leitchtechnology.com",
    "leitchtechnology.ca",
];

/// The names of this machine. Why: a page or a Host with one of these names is local.
const LOOPBACK: [&str; 3] = ["127.0.0.1", "localhost", "::1"];

/// The settings that the checks use: the extra origins and hosts, and the bind address.
///
/// Why: a plant can add its own origins and hosts in the environment. The tests make their own policy.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    /// `https://example.com`, `https://*.example.com`, `http://192.168.1.5:8080` (from WBS_ALLOW_ORIGINS)
    pub origins: Vec<String>,
    /// Extra host names that the Tap answers to (from WBS_ALLOW_HOSTS)
    pub hosts: Vec<String>,
    /// WBS_BIND (default 127.0.0.1)
    pub bind: String,
}

/// Reads the comma-separated list in `var`, in lower case, without a trailing `/`. Why: the policy reads two lists.
fn list(var: &str) -> Vec<String> {
    std::env::var(var)
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Gives the policy from the environment. It reads the environment one time.
/// Why: the server checks each request against it, and the environment does not change while the Tap runs.
pub fn policy() -> &'static Policy {
    static P: OnceLock<Policy> = OnceLock::new();
    P.get_or_init(|| Policy {
        origins: list("WBS_ALLOW_ORIGINS"),
        hosts: list("WBS_ALLOW_HOSTS"),
        bind: std::env::var("WBS_BIND").ok().map(|b| b.trim().to_ascii_lowercase()).filter(|b| !b.is_empty()).unwrap_or_else(|| "127.0.0.1".into()),
    })
}

/// Splits "scheme://host[:port]" → (scheme, host, port). IPv6 hosts come without their brackets.
/// Why: the guard compares the parts, not the text. None for an origin with a path or user info.
fn split_origin(origin: &str) -> Option<(String, String, Option<u16>)> {
    let o = origin.trim().to_ascii_lowercase();
    let (scheme, rest) = o.split_once("://")?;
    if rest.is_empty() || rest.contains('/') || rest.contains('@') {
        return None;
    }
    let (host, port) = split_host(rest)?;
    Some((scheme.to_string(), host, port))
}

/// Splits "host[:port]" or "[v6]:port" → (host, port). Why: the Origin and the Host checks both need the bare host.
fn split_host(hp: &str) -> Option<(String, Option<u16>)> {
    let hp = hp.trim().to_ascii_lowercase();
    if let Some(r) = hp.strip_prefix('[') {
        let (h, after) = r.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        return Some((h.to_string(), port));
    }
    match hp.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Some((h.to_string(), Some(p.parse().ok()?))),
        Some(_) => Some((hp.clone(), None)), // a bare IPv6 address
        None => Some((hp.clone(), None)),
    }
}

/// Tells if `host` is `domain` or one of its subdomains. Why: a plain suffix test lets "evilwbsps.ca" through.
fn under(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|h| h.ends_with('.'))
}

/// Tells if a page from `origin` can talk to the Tap. Why: this is the Origin check of the guard.
pub fn origin_allowed(origin: &str, p: &Policy) -> bool {
    let Some((scheme, host, port)) = split_origin(origin) else { return false };
    if (scheme == "http" || scheme == "https") && LOOPBACK.contains(&host.as_str()) {
        return true;
    }
    if scheme == "https" && LNA_DOMAINS.iter().any(|d| under(&host, d)) {
        return true;
    }
    p.origins.iter().any(|e| {
        let Some((es, eh, ep)) = split_origin(e) else { return false };
        if es != scheme || ep != port {
            return false;
        }
        match eh.strip_prefix("*.") {
            Some(d) => host != d && under(&host, d),
            None => eh == host,
        }
    })
}

/// Tells if the `Host` header names this machine (not a hostile name that resolves to it).
///
/// Why: this check stops DNS rebinding. A missing Host (HTTP/1.0 from a script) is allowed, because each browser
/// sends one.
pub fn host_allowed(host: Option<&str>, p: &Policy) -> bool {
    let Some(h) = host else { return true };
    let Some((name, _)) = split_host(h) else { return false };
    let bind = p.bind.trim_start_matches('[').trim_end_matches(']');
    LOOPBACK.contains(&name.as_str())
        || (bind != "0.0.0.0" && bind != "::" && name == bind)
        || p.hosts.iter().any(|x| x.trim_start_matches('[').trim_end_matches(']') == name)
}

/// The name of this machine (`<hostname>`, lower case, no domain), or None. It is allowed bare and as `<hostname>.local`.
///
/// Why: a LAN controller, or one that found a module port by Bonjour, may name the machine so. A rebinding page needs a
/// name in public DNS that it owns; a single-label name and `.local` are not served by public DNS.
fn machine_name() -> Option<&'static str> {
    static N: OnceLock<Option<String>> = OnceLock::new();
    N.get_or_init(|| {
        #[cfg(unix)]
        let h = {
            let mut buf = [0u8; 256];
            // SAFETY: the buffer is writable for its length; gethostname writes a NUL-terminated name into it.
            let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
            if rc != 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).trim().to_ascii_lowercase()
        };
        #[cfg(not(unix))]
        let h = std::env::var("COMPUTERNAME").unwrap_or_default().trim().to_ascii_lowercase();
        let h = h.split('.').next().unwrap_or("").to_string();
        (!h.is_empty() && h != "localhost").then_some(h)
    })
    .as_deref()
}

/// Tells if the `Host` names this machine on a module port that a caller reached at the address `local` (the address
/// of the accepted socket: 127.0.0.1, or a LAN address when the port is served on every interface).
///
/// Allowed: no Host (a script), the names of `host_allowed`, the address `local` itself, and the machine's own name
/// (`<hostname>`, `<hostname>.local`).
///
/// Why: a module port (OSC :9017, RPC :9016, ST 2138 :9015) answers reads with no Origin, so it must check the Host
/// even then, or a DNS-rebinding page reads it (business case audit 2026-12-18, F4; Ward-Beck-Audio-Tap#72). A LAN
/// controller names the machine by its address, which is `local`.
pub fn host_allowed_at(host: Option<&str>, local: &str) -> bool {
    let p = Policy { bind: local.to_ascii_lowercase(), ..policy().clone() };
    host_allowed(host, &p) || host.and_then(split_host).zip(machine_name()).is_some_and(|((h, _), m)| h == m || h.strip_suffix(".local") == Some(m))
}

/// The guard's verdict on a module port reached at `local`: the Host is checked on every request (`host_allowed_at`),
/// with or without an Origin; then the Origin as `check` does.
///
/// Why: OSC and RPC used to allow each request with no Origin before any Host check (#72).
pub fn check_at(method: &str, origin: Option<&str>, host: Option<&str>, local: &str) -> Verdict {
    if !host_allowed_at(host, local) {
        return Verdict::Refuse(format!("host {}", host.unwrap_or("")));
    }
    let p = Policy { bind: local.to_ascii_lowercase(), ..policy().clone() };
    // the Host is checked above, by the wider rule of a module port
    check(method, origin, None, &p)
}

/// Tells if a request with this Origin and Host may write on a node port (NMOS, ST 2138), or open an IS-12 session.
///
/// - No Origin: a program, not a page.
/// - A page that the Tap port answers (`origin_allowed`), or `null` when `WBS_ALLOW_ORIGINS` names it.
/// - The node's own address as the Origin: the WebSocket libraries of controllers send it. Only an IP address or a name
///   that `host_allowed` knows, because a hostile name that resolves to the node is its own origin too (DNS rebinding).
///
/// Why: the file comment, "The node ports".
pub fn node_may_write(origin: Option<&str>, host: Option<&str>, p: &Policy) -> bool {
    let Some(o) = origin else { return true };
    if origin_allowed(o, p) || (o.trim() == "null" && p.origins.iter().any(|x| x == "null")) {
        return true;
    }
    let own = split_origin(o).map(|(_, h, port)| (h, port));
    own.is_some() && own == host.and_then(split_host) && (own.is_some_and(|(h, _)| h.parse::<std::net::IpAddr>().is_ok()) || host_allowed(host, p))
}

/// The decision for one request. Why: the server answers, refuses, or sends a bare preflight from it.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    /// Answer it, with these CORS headers.
    Allow(Vec<(String, String)>),
    /// A preflight from a page that is not allowed: 204 with no CORS headers, so the browser stops there.
    Preflight,
    /// 403: the reason, for the log.
    Refuse(String),
}

/// Gives the CORS headers for an allowed origin. A request without an origin gets only `Vary`.
/// Why: the browser needs these headers to give the answer to the page.
pub fn cors_headers(origin: Option<&str>) -> Vec<(String, String)> {
    let mut h = vec![("Vary".to_string(), "Origin".to_string())];
    if let Some(o) = origin {
        h.push(("Access-Control-Allow-Origin".into(), o.trim().to_string()));
        h.push(("Access-Control-Allow-Methods".into(), "GET, POST, OPTIONS".into()));
        h.push((
            "Access-Control-Allow-Headers".into(),
            "Content-Type, Cache-Control, Access-Control-Request-Private-Network, Authorization, X-WBS-Client".into(),
        ));
        h.push(("Access-Control-Allow-Private-Network".into(), "true".into()));
    }
    h
}

/// Checks one request: its method, Origin and Host. Why: the server calls it before it routes each request.
pub fn check(method: &str, origin: Option<&str>, host: Option<&str>, p: &Policy) -> Verdict {
    if !host_allowed(host, p) {
        return Verdict::Refuse(format!("host {}", host.unwrap_or("")));
    }
    match origin {
        None => Verdict::Allow(cors_headers(None)),
        Some(o) if origin_allowed(o, p) => Verdict::Allow(cors_headers(Some(o))),
        Some(_) if method.eq_ignore_ascii_case("OPTIONS") => Verdict::Preflight,
        Some(o) => Verdict::Refuse(format!("origin {o}")),
    }
}

/// Logs a refusal, one time for each origin or host on each port (the callers end the path with " on the RPC port"…).
/// Why: the user must see why a page cannot reach the Tap. A page that polls must not fill the log. One process can
/// serve several ports (WBS_PROCESSES=one), and a refusal on the RPC port must not hide one on the Tap port.
pub fn log_refusal(why: &str, method: &str, path: &str, ip: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let key = format!("{why} on {}", path.rsplit_once(" on the ").map_or("the Tap port", |(_, port)| port));
    let first = SEEN.get_or_init(Default::default).lock().map(|mut s| s.insert(key)).unwrap_or(true);
    if first {
        wbs_log::error("http", &format!("refused {method} {path} from {ip}: {why} is not a Ward-Beck page (WBS_ALLOW_ORIGINS / WBS_ALLOW_HOSTS to add one); further refusals for it are not logged"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default policy: loopback bind, no extra origins or hosts.
    fn p() -> Policy {
        Policy { bind: "127.0.0.1".into(), ..Default::default() }
    }

    #[test]
    fn ward_beck_pages_are_allowed() {
        let p = p();
        for o in [
            "https://xtm.wbsps.ca",
            "https://wbsps.ca",
            "https://ward-beck.ca",
            "https://www.ward-beck.com",
            "https://wardbecksystems.github.io",
            "https://apk.audio",
            "https://xtm.like.audio",
            "https://mccurdyradio.com",
            "https://www.mccurdyradio.ca",
            "https://mediaexchangelayer.com",
            "https://leitchclocks.com",
            "https://www.leitchtechnology.com",
            "https://leitchtechnology.ca",
            "HTTPS://XTM.WBSPS.CA",
        ] {
            assert!(origin_allowed(o, &p), "{o}");
        }
    }

    #[test]
    fn this_machine_is_allowed() {
        let p = p();
        for o in ["http://127.0.0.1:8467", "http://127.0.0.1:7881", "http://localhost:5173", "http://[::1]:8467", "http://localhost"] {
            assert!(origin_allowed(o, &p), "{o}");
        }
    }

    #[test]
    fn other_pages_are_refused() {
        let p = p();
        for o in [
            "https://evil.example",
            "http://xtm.wbsps.ca",          // not https
            "https://wbsps.ca.evil.example", // a suffix trick
            "https://evilwbsps.ca",          // not a subdomain
            "https://xtm.wbsps.ca@evil.example",
            "null",
            "",
            "file://",
            "http://127.0.0.1.evil.example:8467",
            "http://192.168.1.5:8467",
        ] {
            assert!(!origin_allowed(o, &p), "{o}");
        }
    }

    #[test]
    fn extra_origins() {
        let p = Policy {
            origins: vec!["https://studio.example".into(), "https://*.plant.example".into(), "http://10.0.0.5:8080".into()],
            ..p()
        };
        assert!(origin_allowed("https://studio.example", &p));
        assert!(origin_allowed("https://a.plant.example", &p));
        assert!(!origin_allowed("https://plant.example", &p), "*. is the subdomains only");
        assert!(origin_allowed("http://10.0.0.5:8080", &p));
        assert!(!origin_allowed("http://10.0.0.5:8081", &p), "the port is part of an origin");
        assert!(!origin_allowed("http://studio.example", &p), "so is the scheme");
    }

    #[test]
    fn host_check_stops_rebinding() {
        let p = p();
        for h in ["127.0.0.1:8467", "localhost:8467", "[::1]:8467", "127.0.0.1:7881", "localhost"] {
            assert!(host_allowed(Some(h), &p), "{h}");
        }
        assert!(host_allowed(None, &p), "a script without Host");
        for h in ["evil.example:8467", "127.0.0.1.evil.example:8467", "192.168.1.5:8467", "[::1"] {
            assert!(!host_allowed(Some(h), &p), "{h}");
        }
        let bound = Policy { bind: "192.168.1.5".into(), hosts: vec!["tap.plant.example".into()], ..p.clone() };
        assert!(host_allowed(Some("192.168.1.5:8467"), &bound));
        assert!(host_allowed(Some("tap.plant.example:8467"), &bound));
        let any = Policy { bind: "0.0.0.0".into(), ..p };
        assert!(!host_allowed(Some("0.0.0.0:8467"), &any), "0.0.0.0 is not a name to answer to");
    }

    /// The node ports: a program and a known page write, an unknown page and a rebound name do not.
    #[test]
    fn node_writes() {
        let p = p();
        let lan = Some("192.168.1.5:9014");
        for o in [None, Some("https://xtm.wbsps.ca"), Some("http://localhost:5173"), Some("http://192.168.1.5:9014")] {
            assert!(node_may_write(o, lan, &p), "{o:?}");
        }
        assert!(node_may_write(Some("http://[fe80::1]:9014"), Some("[fe80::1]:9014"), &p));
        for o in ["https://evil.example", "null", "", "http://192.168.1.5:8080", "http://192.168.1.6:9014"] {
            assert!(!node_may_write(Some(o), lan, &p), "{o}");
        }
        assert!(!node_may_write(Some("http://evil.example:9014"), Some("evil.example:9014"), &p), "DNS rebinding");
        assert!(!node_may_write(Some("http://evil.example"), None, &p));
        let test = Policy { origins: vec!["null".into()], ..p };
        assert!(node_may_write(Some("null"), lan, &test) && !origin_allowed("null", &test), "the AMWA suite: the node ports only");
    }

    /// A module port: the Host is checked without an Origin too; the address the caller reached is allowed.
    #[test]
    fn module_port_host_check() {
        assert!(host_allowed_at(Some("127.0.0.1:9017"), "127.0.0.1"));
        assert!(host_allowed_at(None, "127.0.0.1"));
        assert!(host_allowed_at(Some("192.168.1.5:9017"), "192.168.1.5"), "the bound LAN address");
        assert!(host_allowed_at(Some("[fe80::1]:9017"), "fe80::1"));
        assert!(!host_allowed_at(Some("rebound.example"), "127.0.0.1"));
        assert!(!host_allowed_at(Some("rebound.example:9015"), "192.168.1.5"));
        assert!(!host_allowed_at(Some("192.168.1.6:9017"), "192.168.1.5"), "another machine's address");
        if let Some(m) = machine_name() {
            assert!(host_allowed_at(Some(&format!("{m}.local:9017")), "192.168.1.5"), "{m}");
            assert!(host_allowed_at(Some(&format!("{m}:9016")), "127.0.0.1"), "{m}");
            assert!(!host_allowed_at(Some(&format!("{m}.rebound.example")), "127.0.0.1"), "{m}");
        }
        assert!(matches!(check_at("GET", None, Some("rebound.example"), "127.0.0.1"), Verdict::Refuse(_)));
        assert_eq!(check_at("GET", None, Some("127.0.0.1:9017"), "127.0.0.1"), Verdict::Allow(cors_headers(None)));
        assert!(matches!(check_at("GET", Some("https://xtm.wbsps.ca"), Some("192.168.1.5:9016"), "192.168.1.5"), Verdict::Allow(_)));
        assert!(matches!(check_at("POST", Some("https://evil.example"), Some("127.0.0.1:9016"), "127.0.0.1"), Verdict::Refuse(_)));
        assert_eq!(check_at("OPTIONS", Some("https://evil.example"), Some("127.0.0.1:9016"), "127.0.0.1"), Verdict::Preflight);
    }

    #[test]
    fn verdicts() {
        let p = p();
        // curl: no Origin, a loopback Host.
        assert_eq!(check("POST", None, Some("127.0.0.1:8467"), &p), Verdict::Allow(vec![("Vary".into(), "Origin".into())]));
        // The XTM: the guard echoes its origin, never *.
        match check("POST", Some("https://xtm.wbsps.ca"), Some("127.0.0.1:8467"), &p) {
            Verdict::Allow(h) => {
                assert!(h.contains(&("Access-Control-Allow-Origin".into(), "https://xtm.wbsps.ca".into())));
                assert!(h.contains(&("Access-Control-Allow-Private-Network".into(), "true".into())));
                assert!(h.contains(&("Vary".into(), "Origin".into())));
                assert!(!h.iter().any(|(_, v)| v == "*"));
            }
            v => panic!("{v:?}"),
        }
        // A hostile page: the guard refuses its POST and sends a bare preflight.
        assert!(matches!(check("POST", Some("https://evil.example"), Some("127.0.0.1:8467"), &p), Verdict::Refuse(_)));
        assert!(matches!(check("GET", Some("https://evil.example"), Some("127.0.0.1:8467"), &p), Verdict::Refuse(_)));
        assert_eq!(check("OPTIONS", Some("https://evil.example"), Some("127.0.0.1:8467"), &p), Verdict::Preflight);
        // DNS rebinding: a request that looks allowed, to a hostile name.
        assert!(matches!(check("POST", None, Some("evil.example:8467"), &p), Verdict::Refuse(_)));
        assert!(matches!(check("GET", Some("http://evil.example:8467"), Some("evil.example:8467"), &p), Verdict::Refuse(_)));
    }
}
