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
//!   - the hosts that serve the XTM console (`LOCAL_NETWORK_ACCESS_HOSTS`, over https; exact names, no other subdomain),
//!   - each page from this machine (`http://127.0.0.1:*`, `localhost`, `[::1]`: the dashboard, the M7880 / M7886
//!     panel ports, a development server),
//!   - the extra origins in `WBS_ALLOW_ORIGINS` (comma-separated, `https://example.com` or `https://*.example.com`).
//!
//!   A different origin gets 403. Its preflight gets no CORS (Cross-Origin Resource Sharing) headers, so the browser stops it before it sends the request.
//! - **No Origin.** curl, scripts, plugins and the XTM (Ward-Beck XTM console)'s COPY CURL send no Origin. The guard allows
//!   it. (A browser always sends `Origin` on a cross-site POST, stream or WebSocket.) A missing Origin does not say
//!   where the caller is: the next rule does.
//! - **Peer (the Tap port and the panel ports).** A caller on this machine (a loopback address) needs no token. Each
//!   other caller must give `WBS_API_TOKEN`: `Authorization: Bearer <token>`, or `Authorization: Basic` with the token
//!   as the password (a browser asks for it). With no `WBS_API_TOKEN`, no other machine gets an answer (`peer_allowed`).
//! - **Host (DNS (Domain Name System) rebinding).** A hostile name that resolves to 127.0.0.1 makes the browser think that it is the same
//!   origin. Thus the `Host` must be 127.0.0.1, localhost, [::1], the `WBS_BIND` address, or one of `WBS_ALLOW_HOSTS`.
//! - **CORS headers** echo the origin of the request (never `*`), with `Vary: Origin`.
//! - **Control peers (every control protocol).** RPC, OSC, IS-12, IS-07, IS-05, ST 2138, Ember+, AES70 and MOS (Media
//!   Object Server) take a write only from this machine, from an address in `WBS_CONTROL_PEERS` (addresses or
//!   `address/prefix` blocks, comma-separated), or, on the protocols that are HTTP (Hypertext Transfer Protocol), from a
//!   caller that gives `WBS_API_TOKEN` (`control_write_allowed`). With the variable not set, no other machine writes.
//!   Reads stay open.
//!
//! **The node ports** (IS-07 :9013, IS-12 :9014, DISCOVERY's NMOS (Networked Media Open Specifications) node :9012, ST 2138 :9015) are open to the
//! LAN (local area network), for
//! controllers that are programs and send no Origin. `node_may_write` is their rule for a web page:
//!
//! - *Reads, NMOS:* `Access-Control-Allow-Origin: *` stays, on every answer, also on an error. IS-04, IS-05 and IS-07
//!   say that "all NMOS APIs MUST implement valid CORS HTTP headers in responses to all requests", so that a control
//!   page hosted elsewhere can read a node, and they require an answer to the preflight of `staged` and `bulk`.
//! - *Writes, NMOS* (PATCH `staged`, POST `bulk`): the same paragraph calls the `*` headers "very relaxed and possibly
//!   not suitable for a production deployment": no text says that every page in the world must be able to write. Any page
//!   that the user visits could switch a receiver of the Tap. Thus a write with the Origin of an unknown page gets 403. A
//!   control page of the plant is one line in `WBS_ALLOW_ORIGINS`. The preflight still names the methods of the API (Application Programming
//!   Interface) (the AMWA (Advanced Media Workflow Association) test suite checks them); the write itself is refused. The suite sends `Origin: null`, as a sandboxed
//!   frame of a hostile page does: `WBS_ALLOW_ORIGINS=null` lets it write, on these ports only, for a test run.
//! - *IS-12* is a WebSocket: CORS does not cover it, the specification asks for nothing, and its session writes. An
//!   unknown page gets 403 at the upgrade.
//! - *IS-07* has a WebSocket too. It writes nothing, but CORS does not cover it and the NMOS paragraph is about HTTP
//!   responses: an unknown page gets 403 at the upgrade. The HTTP reads of the Events API stay open, as above.
//! - *ST 2138* requires no CORS, and its values hold the answer of each GET of the Tap, which the Tap port gives to
//!   known pages only: an unknown page gets no CORS headers and no write.
//!
//! The guard logs each refusal one time for each origin (or host), with the path of the request.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock, RwLock};

/// The hosts that serve the XTM console: each bare domain and its `www`, and xtm.wbsps.ca. The installers give the
/// same hosts local-network access (linux/install.sh, macos/install.sh: LocalNetworkAccessAllowedForUrls). Exact names,
/// over https: no other subdomain.
///
/// Why: the browser lets these pages reach the Tap, so the Tap must answer them too. Each name here can control the Tap,
/// so one XSS (cross-site scripting) or subdomain takeover on it gives that control (security audit 2026-12-24, M2):
/// the list holds no name that does not serve the console. A plant adds its own with `WBS_ALLOW_ORIGINS`.
pub const LOCAL_NETWORK_ACCESS_HOSTS: [&str; 19] = [
    "wbsps.ca",
    "www.wbsps.ca",
    "xtm.wbsps.ca",
    "ward-beck.ca",
    "www.ward-beck.ca",
    "ward-beck.com",
    "www.ward-beck.com",
    "mccurdyradio.com",
    "www.mccurdyradio.com",
    "mccurdyradio.ca",
    "www.mccurdyradio.ca",
    "mediaexchangelayer.com",
    "www.mediaexchangelayer.com",
    // LEITCHclocks.com, served with the XTM (user, 2026-12-17: "it is part of the family now")
    "leitchclocks.com",
    "www.leitchclocks.com",
    "leitchtechnology.com",
    "www.leitchtechnology.com",
    "leitchtechnology.ca",
    "www.leitchtechnology.ca",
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
    /// WBS_API_TOKEN: the secret that a caller from another machine gives. None: no other machine is answered.
    pub token: Option<String>,
}

/// Reads the comma-separated list in `variable`, in lower case, without a trailing `/`. Why: the policy reads two lists.
fn list(variable: &str) -> Vec<String> {
    std::env::var(variable)
        .unwrap_or_default()
        .split(',')
        .map(|item| item.trim().trim_end_matches('/').to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Gives the policy from the environment. It reads the environment one time.
/// Why: the server checks each request against it, and the environment does not change while the Tap runs.
pub fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    POLICY.get_or_init(|| Policy {
        origins: list("WBS_ALLOW_ORIGINS"),
        hosts: list("WBS_ALLOW_HOSTS"),
        bind: std::env::var("WBS_BIND").ok().map(|bind| bind.trim().to_ascii_lowercase()).filter(|bind| !bind.is_empty()).unwrap_or_else(|| "127.0.0.1".into()),
        token: std::env::var("WBS_API_TOKEN").ok().map(|token| token.trim().to_string()).filter(|token| !token.is_empty()),
    })
}

/// Tells if `address` is 127.0.0.1, ::1 or ::ffff:127.0.0.1. No address is not loopback.
/// Why: only this machine calls with no token, and only this machine can POST /api/profile.
pub fn is_loopback(address: Option<IpAddr>) -> bool {
    match address {
        Some(IpAddr::V4(address)) => address.is_loopback(),
        Some(IpAddr::V6(address)) => address.is_loopback() || address.to_ipv4_mapped().is_some_and(|mapped| mapped.is_loopback()),
        None => false,
    }
}

/// Tells if a caller at `peer` can use the Tap port: it is on this machine, or `authorization` (the Authorization
/// header) gives the token of the policy.
///
/// Why: with WBS_BIND on the LAN (local area network), a program on any machine could send `Host: 127.0.0.1` and no
/// Origin, and then had full control, /api/abandon included (security audit 2026-12-24, H7). Origin and Host are
/// text that the caller writes; the address of the socket is not.
pub fn peer_allowed(peer: Option<IpAddr>, authorization: Option<&str>, policy: &Policy) -> bool {
    is_loopback(peer) || policy.token.as_deref().zip(authorization).is_some_and(|(token, authorization)| gives_token(authorization, token))
}

/// Tells if a caller on another machine names this machine by a loopback name in `host` (the Host header). A name that
/// `WBS_ALLOW_HOSTS` lists is allowed: a bridge-network container sees the Docker gateway as the peer while the browser
/// of the same computer says 127.0.0.1.
///
/// Why: a loopback name is true only from this machine, so from any other address the request is not what it says
/// (security audit 2026-12-24, H7).
pub fn borrowed_loopback_name(peer: Option<IpAddr>, host: Option<&str>, policy: &Policy) -> bool {
    !is_loopback(peer)
        && host.and_then(split_host).is_some_and(|(name, _)| LOOPBACK.contains(&name.as_str()) && !policy.hosts.iter().any(|extra_host| extra_host.trim_start_matches('[').trim_end_matches(']') == name))
}

/// Tells if the Authorization header gives `token`: `Bearer <token>`, or `Basic` with any user name and the token as
/// the password. Why: a script sends the first; a browser can send only the second without a change to the page.
fn gives_token(authorization: &str, token: &str) -> bool {
    let Some((scheme, credentials)) = authorization.trim().split_once(' ') else { return false };
    let credentials = credentials.trim();
    if scheme.eq_ignore_ascii_case("Bearer") {
        return same_secret(credentials.as_bytes(), token.as_bytes());
    }
    if !scheme.eq_ignore_ascii_case("Basic") {
        return false;
    }
    let Some(decoded) = decode_base64(credentials) else { return false };
    let Some(colon) = decoded.iter().position(|&byte| byte == b':') else { return false };
    same_secret(&decoded[colon + 1..], token.as_bytes())
}

/// One entry of `WBS_CONTROL_PEERS`: an address, and how many of its leading bits a caller must share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerBlock {
    address: IpAddr,
    prefix_length: u32,
}

impl PeerBlock {
    /// Reads "192.168.1.20", "192.168.1.0/24" or "fd00::/8". None: not an address or not a prefix of it.
    /// Why: a plant names one controller, or its whole control network.
    pub fn parse(text: &str) -> Option<PeerBlock> {
        let (address_text, prefix_text) = match text.trim().split_once('/') {
            Some((address_text, prefix_text)) => (address_text, Some(prefix_text)),
            None => (text.trim(), None),
        };
        let address: IpAddr = address_text.trim_start_matches('[').trim_end_matches(']').parse().ok()?;
        let width = if address.is_ipv4() { 32 } else { 128 };
        let prefix_length = match prefix_text {
            Some(prefix_text) => prefix_text.parse().ok().filter(|length| *length <= width)?,
            None => width,
        };
        Some(PeerBlock { address, prefix_length })
    }

    /// Tells if `peer` is in the block. An IPv4 caller on an IPv6 socket (::ffff:a.b.c.d) counts as IPv4.
    pub fn holds(&self, peer: IpAddr) -> bool {
        match (self.address, peer.to_canonical()) {
            (IpAddr::V4(block), IpAddr::V4(peer)) => self.prefix_length == 0 || (u32::from(block) ^ u32::from(peer)) >> (32 - self.prefix_length) == 0,
            (IpAddr::V6(block), IpAddr::V6(peer)) => self.prefix_length == 0 || (u128::from(block) ^ u128::from(peer)) >> (128 - self.prefix_length) == 0,
            _ => false,
        }
    }
}

/// Reads the value of `WBS_CONTROL_PEERS` (None: not set, no address listed). An entry that does not read is left out
/// and logged, so a mistake closes and never opens.
/// Why: `control_peers` reads the environment with it, and `set_control_peers` takes the same text.
fn read_control_peers(value: Option<&str>) -> Vec<PeerBlock> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && !entry.eq_ignore_ascii_case("loopback"))
        .filter_map(|entry| {
            let block = PeerBlock::parse(entry);
            if block.is_none() {
                wbs_log::warn("control", &format!("WBS_CONTROL_PEERS: {entry} is not an address or address/prefix: left out"));
            }
            block
        })
        .collect()
}

/// The other machines that may write, read one time from `WBS_CONTROL_PEERS`. Why: each write asks for it.
fn control_peers() -> &'static RwLock<Vec<PeerBlock>> {
    static CONTROL_PEERS: OnceLock<RwLock<Vec<PeerBlock>>> = OnceLock::new();
    CONTROL_PEERS.get_or_init(|| {
        let value = std::env::var_os("WBS_CONTROL_PEERS").map(|value| value.to_string_lossy().into_owned());
        RwLock::new(read_control_peers(value.as_deref()))
    })
}

/// Sets the list as `WBS_CONTROL_PEERS` would (None: not set). Why: each control protocol's test lists an address in the
/// running test process.
pub fn set_control_peers(value: Option<&str>) {
    *control_peers().write().unwrap_or_else(|poisoned| poisoned.into_inner()) = read_control_peers(value);
}

/// The rule of `control_write_allowed`, with the list and the token given. Why: the tests give their own.
fn control_rule(peer: Option<IpAddr>, authorization: Option<&str>, blocks: &[PeerBlock], policy: &Policy) -> bool {
    peer_allowed(peer, authorization, policy) || peer.is_some_and(|peer| blocks.iter().any(|block| block.holds(peer)))
}

/// Tells if a control protocol can take a write from the caller at `peer`. `authorization` is the Authorization header
/// of an HTTP caller (None on the other protocols). This machine always can; another machine only when it is listed in
/// `WBS_CONTROL_PEERS` or gives the token.
///
/// Why: a control port that the profile serves on the LAN (local area network) took a write from any machine (security
/// audit 2026-12-24, H5), so control from the network is off until the plant names its controllers. The address of the
/// socket is what the caller cannot choose on a TCP (Transmission Control Protocol) connection. A UDP (User Datagram
/// Protocol) sender (OSC) can forge its address: the list does not stop an attacker who does.
pub fn control_write_allowed(peer: Option<IpAddr>, authorization: Option<&str>) -> bool {
    let blocks = control_peers().read().unwrap_or_else(|poisoned| poisoned.into_inner());
    control_rule(peer, authorization, &blocks, policy())
}

/// The reason that a protocol gives to a caller that `control_write_allowed` refuses. Why: each protocol says the same.
pub const CONTROL_PEER_REFUSAL: &str = "this address may not write (WBS_CONTROL_PEERS)";

/// Compares two secrets in a time that does not depend on where they differ. Why: a caller must not learn the token
/// one byte at a time.
pub fn same_secret(given: &[u8], wanted: &[u8]) -> bool {
    given.len() == wanted.len() && given.iter().zip(wanted).fold(0u8, |difference, (first, second)| difference | (first ^ second)) == 0
}

/// Writes `contents` to a new file that only the owner can read (mode 0600), then puts it in the place of `path`.
/// Windows has no file mode: there the folder of the user's profile keeps other users out.
///
/// Why: a secret must not be readable by another user at any moment, also not between a write and a change of the mode;
/// and a stop in the middle of a write keeps the old file.
pub fn write_private(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("json.new");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options.open(&temporary)?.write_all(contents.as_bytes())?;
    std::fs::rename(&temporary, path)
}

/// Decodes standard base64 (with or without `=` padding), or None. Why: the Basic credentials of a browser.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut decoded = Vec::new();
    let (mut pending, mut pending_bit_count) = (0u32, 0);
    for character in text.trim_end_matches('=').bytes() {
        let six_bits = match character {
            b'A'..=b'Z' => character - b'A',
            b'a'..=b'z' => character - b'a' + 26,
            b'0'..=b'9' => character - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        pending = (pending << 6) | u32::from(six_bits);
        pending_bit_count += 6;
        if pending_bit_count >= 8 {
            pending_bit_count -= 8;
            decoded.push((pending >> pending_bit_count) as u8);
        }
    }
    Some(decoded)
}

/// Splits "scheme://host[:port]" → (scheme, host, port). IPv6 hosts come without their brackets.
/// Why: the guard compares the parts, not the text. None for an origin with a path or user information.
fn split_origin(origin: &str) -> Option<(String, String, Option<u16>)> {
    let lowered = origin.trim().to_ascii_lowercase();
    let (scheme, rest) = lowered.split_once("://")?;
    if rest.is_empty() || rest.contains('/') || rest.contains('@') {
        return None;
    }
    let (host, port) = split_host(rest)?;
    Some((scheme.to_string(), host, port))
}

/// Splits "host[:port]" or "[IPv6 address]:port" → (host, port). Why: the Origin and the Host checks both need the bare host.
fn split_host(host_and_port: &str) -> Option<(String, Option<u16>)> {
    let host_and_port = host_and_port.trim().to_ascii_lowercase();
    if let Some(bracketed) = host_and_port.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port_text) => Some(port_text.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        return Some((host.to_string(), port));
    }
    match host_and_port.rsplit_once(':') {
        Some((host, port_text)) if !host.contains(':') => Some((host.to_string(), Some(port_text.parse().ok()?))),
        Some(_) => Some((host_and_port.clone(), None)), // a bare IPv6 address
        None => Some((host_and_port.clone(), None)),
    }
}

/// Tells if `host` is `domain` or one of its subdomains. Why: a plain suffix test lets "evilwbsps.ca" through.
fn under(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.'))
}

/// Tells if a page from `origin` can talk to the Tap. Why: this is the Origin check of the guard.
pub fn origin_allowed(origin: &str, policy: &Policy) -> bool {
    let Some((scheme, host, port)) = split_origin(origin) else { return false };
    if (scheme == "http" || scheme == "https") && LOOPBACK.contains(&host.as_str()) {
        return true;
    }
    if scheme == "https" && LOCAL_NETWORK_ACCESS_HOSTS.contains(&host.as_str()) {
        return true;
    }
    policy.origins.iter().any(|extra| {
        let Some((extra_scheme, extra_host, extra_port)) = split_origin(extra) else { return false };
        if extra_scheme != scheme || extra_port != port {
            return false;
        }
        match extra_host.strip_prefix("*.") {
            Some(domain) => host != domain && under(&host, domain),
            None => extra_host == host,
        }
    })
}

/// Tells if the `Host` header names this machine (not a hostile name that resolves to it).
///
/// Why: this check stops DNS rebinding. A missing Host (HTTP (Hypertext Transfer Protocol)/1.0 from a script) is allowed, because each browser
/// sends one.
pub fn host_allowed(host: Option<&str>, policy: &Policy) -> bool {
    let Some(host_header) = host else { return true };
    let Some((name, _)) = split_host(host_header) else { return false };
    let bind = policy.bind.trim_start_matches('[').trim_end_matches(']');
    LOOPBACK.contains(&name.as_str())
        || (bind != "0.0.0.0" && bind != "::" && name == bind)
        || policy.hosts.iter().any(|extra_host| extra_host.trim_start_matches('[').trim_end_matches(']') == name)
}

/// The name of this machine (`<hostname>`, lower case, no domain), or None. It is allowed bare and as `<hostname>.local`.
///
/// Why: a LAN controller, or one that found a module port by Bonjour, may name the machine so. A rebinding page needs a
/// name in public DNS that it owns; a single-label name and `.local` are not served by public DNS.
fn machine_name() -> Option<&'static str> {
    static MACHINE_NAME: OnceLock<Option<String>> = OnceLock::new();
    MACHINE_NAME.get_or_init(|| {
        #[cfg(unix)]
        let host_name = {
            let mut name_buffer = [0u8; 256];
            // SAFETY: the buffer is writable for its length; gethostname writes a NUL-terminated name into it.
            let result_code = unsafe { libc::gethostname(name_buffer.as_mut_ptr().cast(), name_buffer.len()) };
            if result_code != 0 {
                return None;
            }
            let end = name_buffer.iter().position(|&byte| byte == 0).unwrap_or(name_buffer.len());
            String::from_utf8_lossy(&name_buffer[..end]).trim().to_ascii_lowercase()
        };
        #[cfg(not(unix))]
        let host_name = std::env::var("COMPUTERNAME").unwrap_or_default().trim().to_ascii_lowercase();
        let host_name = host_name.split('.').next().unwrap_or("").to_string();
        (!host_name.is_empty() && host_name != "localhost").then_some(host_name)
    })
    .as_deref()
}

/// Tells if the `Host` names this machine on a module port that a caller reached at the address `local` (the address
/// of the accepted socket: 127.0.0.1, or a LAN address when the port is served on every interface).
///
/// Allowed: no Host (a script), the names of `host_allowed`, the address `local` itself, and the machine's own name
/// (`<hostname>`, `<hostname>.local`).
///
/// Why: a module port (OSC (Open Sound Control) :9017, RPC (Remote Procedure Call) :9016, ST 2138 :9015) answers reads with no Origin, so it must check the Host
/// even then, or a DNS-rebinding page reads it (business case audit 2026-12-18, F4; Ward-Beck-Audio-Tap#72). A LAN
/// controller names the machine by its address, which is `local`.
pub fn host_allowed_at(host: Option<&str>, local: &str) -> bool {
    let module_policy = Policy { bind: local.to_ascii_lowercase(), ..policy().clone() };
    host_allowed(host, &module_policy) || host.and_then(split_host).zip(machine_name()).is_some_and(|((host_name, _), machine)| host_name == machine || host_name.strip_suffix(".local") == Some(machine))
}

/// The guard's verdict on a module port reached at `local`: the Host is checked on every request (`host_allowed_at`),
/// with or without an Origin; then the Origin as `check` does.
///
/// Why: OSC and RPC used to allow each request with no Origin before any Host check (#72).
pub fn check_at(method: &str, origin: Option<&str>, host: Option<&str>, local: &str) -> Verdict {
    if !host_allowed_at(host, local) {
        return Verdict::Refuse(format!("host {}", host.unwrap_or("")));
    }
    let module_policy = Policy { bind: local.to_ascii_lowercase(), ..policy().clone() };
    // the Host is checked above, by the wider rule of a module port
    check(method, origin, None, &module_policy)
}

/// Tells if a request with this Origin and Host may write on a node port (NMOS, ST 2138), or open an IS-12 session.
///
/// - No Origin: a program, not a page.
/// - A page that the Tap port answers (`origin_allowed`), or `null` when `WBS_ALLOW_ORIGINS` names it.
/// - The node's own address as the Origin: the WebSocket libraries of controllers send it. Only an IP (Internet Protocol) address or a name
///   that `host_allowed` knows, because a hostile name that resolves to the node is its own origin too (DNS rebinding).
///
/// Why: the file comment, "The node ports".
pub fn node_may_write(origin: Option<&str>, host: Option<&str>, policy: &Policy) -> bool {
    let Some(origin_text) = origin else { return true };
    if origin_allowed(origin_text, policy) || (origin_text.trim() == "null" && policy.origins.iter().any(|extra| extra == "null")) {
        return true;
    }
    let own = split_origin(origin_text).map(|(_, host_name, port)| (host_name, port));
    own.is_some() && own == host.and_then(split_host) && (own.is_some_and(|(host_name, _)| host_name.parse::<std::net::IpAddr>().is_ok()) || host_allowed(host, policy))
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
    let mut headers = vec![("Vary".to_string(), "Origin".to_string())];
    if let Some(allowed_origin) = origin {
        headers.push(("Access-Control-Allow-Origin".into(), allowed_origin.trim().to_string()));
        headers.push(("Access-Control-Allow-Methods".into(), "GET, POST, OPTIONS".into()));
        headers.push((
            "Access-Control-Allow-Headers".into(),
            "Content-Type, Cache-Control, Access-Control-Request-Private-Network, Authorization, X-WBS-Client".into(),
        ));
        headers.push(("Access-Control-Allow-Private-Network".into(), "true".into()));
    }
    headers
}

/// Checks one request: its method, Origin and Host. Why: the server calls it before it routes each request.
pub fn check(method: &str, origin: Option<&str>, host: Option<&str>, policy: &Policy) -> Verdict {
    if !host_allowed(host, policy) {
        return Verdict::Refuse(format!("host {}", host.unwrap_or("")));
    }
    match origin {
        None => Verdict::Allow(cors_headers(None)),
        Some(allowed_origin) if origin_allowed(allowed_origin, policy) => Verdict::Allow(cors_headers(Some(allowed_origin))),
        Some(_) if method.eq_ignore_ascii_case("OPTIONS") => Verdict::Preflight,
        Some(allowed_origin) => Verdict::Refuse(format!("origin {allowed_origin}")),
    }
}

/// Logs a refusal, one time for each origin or host on each port (the callers end the path with " on the RPC port"…).
/// Why: the user must see why a page cannot reach the Tap. A page that polls must not fill the log. One process can
/// serve several ports (WBS_PROCESSES=one), and a refusal on the RPC port must not hide one on the Tap port.
pub fn log_refusal(why: &str, method: &str, path: &str, ip: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let key = format!("{why} on {}", path.rsplit_once(" on the ").map_or("the Tap port", |(_, port)| port));
    let first = SEEN.get_or_init(Default::default).lock().map(|mut seen| seen.insert(key)).unwrap_or(true);
    if first {
        wbs_log::error("http", &format!("refused {method} {path} from {ip}: {why} is not a Ward-Beck page (WBS_ALLOW_ORIGINS / WBS_ALLOW_HOSTS to add one); further refusals for it are not logged"));
    }
}

/// Logs that a caller from another machine gave no good token, one time for each address. A caller with a token that
/// is not set cannot get in, so the line names the variable.
/// Why: the user must see why another machine cannot reach the Tap. A page that polls must not fill the log.
pub fn log_peer_refusal(method: &str, path: &str, ip: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let first = SEEN.get_or_init(Default::default).lock().map(|mut seen| seen.insert(ip.to_string())).unwrap_or(true);
    if first {
        let why = if policy().token.is_some() { "no token, or a wrong one" } else { "WBS_API_TOKEN is not set" };
        wbs_log::error("http", &format!("refused {method} {path} from {ip}: another machine, {why}; further refusals for it are not logged"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default policy: loopback bind, no extra origins or hosts.
    fn default_policy() -> Policy {
        Policy { bind: "127.0.0.1".into(), ..Default::default() }
    }

    /// A loopback Host name is taken only from a loopback peer, unless WBS_ALLOW_HOSTS names it (security audit H7).
    #[test]
    fn loopback_names_only_from_loopback_peers() {
        let policy = default_policy();
        let elsewhere = Some("192.0.2.7".parse().unwrap());
        for host in ["127.0.0.1", "127.0.0.1:8467", "localhost:8467", "[::1]:8467"] {
            assert!(borrowed_loopback_name(elsewhere, Some(host), &policy), "{host}");
            assert!(!borrowed_loopback_name(Some("127.0.0.1".parse().unwrap()), Some(host), &policy), "{host}");
        }
        assert!(!borrowed_loopback_name(elsewhere, Some("192.0.2.1:8467"), &policy));
        assert!(!borrowed_loopback_name(elsewhere, None, &policy));
        let bridge = Policy { hosts: vec!["127.0.0.1".into()], ..default_policy() };
        assert!(!borrowed_loopback_name(elsewhere, Some("127.0.0.1:8467"), &bridge));
        assert!(borrowed_loopback_name(elsewhere, Some("localhost:8467"), &bridge));
    }

    #[test]
    fn ward_beck_pages_are_allowed() {
        let policy = default_policy();
        for origin in [
            "https://xtm.wbsps.ca",
            "https://wbsps.ca",
            "https://ward-beck.ca",
            "https://www.ward-beck.com",
            "https://mccurdyradio.com",
            "https://www.mccurdyradio.ca",
            "https://mediaexchangelayer.com",
            "https://leitchclocks.com",
            "https://www.leitchtechnology.com",
            "https://leitchtechnology.ca",
            "HTTPS://XTM.WBSPS.CA",
        ] {
            assert!(origin_allowed(origin, &policy), "{origin}");
        }
    }

    /// M2: a name that does not serve the console gets 403 on the Tap port, also under a listed domain.
    #[test]
    fn unlisted_subdomains_get_403() {
        let policy = default_policy();
        for origin in [
            "https://evil.wbsps.ca",
            "https://a.xtm.wbsps.ca",
            "https://xtm.ward-beck.ca",
            "https://shop.mccurdyradio.com",
            "https://wardbecksystems.github.io",
            "https://apk.audio",
            "https://like.audio",
            "https://xtm.like.audio",
        ] {
            for method in ["GET", "POST"] {
                let verdict = check(method, Some(origin), Some("127.0.0.1:8467"), &policy);
                assert_eq!(verdict, Verdict::Refuse(format!("origin {origin}")), "{method} {origin}");
            }
            assert_eq!(check("OPTIONS", Some(origin), Some("127.0.0.1:8467"), &policy), Verdict::Preflight, "{origin}");
            assert!(!node_may_write(Some(origin), Some("192.168.1.5:9014"), &policy), "{origin}");
        }
        // the user adds one
        let added = Policy { origins: vec!["https://evil.wbsps.ca".into()], ..policy };
        assert!(origin_allowed("https://evil.wbsps.ca", &added));
    }

    /// The installers give local-network access to the same hosts as the guard answers, no more and no fewer.
    #[test]
    fn installers_name_the_same_hosts() {
        let wanted: std::collections::BTreeSet<&str> = LOCAL_NETWORK_ACCESS_HOSTS.into_iter().collect();
        for (installer, text, start) in [
            ("linux/install.sh", include_str!("../../../linux/install.sh"), "BROWSER_POLICY_JSON="),
            ("macos/install.sh", include_str!("../../../macos/install.sh"), "SITES=("),
        ] {
            let line = text.lines().find(|line| line.trim_start().starts_with(start)).expect(installer);
            let given: std::collections::BTreeSet<&str> = line
                .split("https://")
                .skip(1)
                .map(|rest| rest.split(['"', ' ', ')']).next().unwrap_or(""))
                .collect();
            assert_eq!(given, wanted, "{installer}");
        }
    }

    #[test]
    fn this_machine_is_allowed() {
        let policy = default_policy();
        for origin in ["http://127.0.0.1:8467", "http://127.0.0.1:7881", "http://localhost:5173", "http://[::1]:8467", "http://localhost"] {
            assert!(origin_allowed(origin, &policy), "{origin}");
        }
    }

    #[test]
    fn other_pages_are_refused() {
        let policy = default_policy();
        for origin in [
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
            assert!(!origin_allowed(origin, &policy), "{origin}");
        }
    }

    #[test]
    fn extra_origins() {
        let policy = Policy {
            origins: vec!["https://studio.example".into(), "https://*.plant.example".into(), "http://10.0.0.5:8080".into()],
            ..default_policy()
        };
        assert!(origin_allowed("https://studio.example", &policy));
        assert!(origin_allowed("https://a.plant.example", &policy));
        assert!(!origin_allowed("https://plant.example", &policy), "*. is the subdomains only");
        assert!(origin_allowed("http://10.0.0.5:8080", &policy));
        assert!(!origin_allowed("http://10.0.0.5:8081", &policy), "the port is part of an origin");
        assert!(!origin_allowed("http://studio.example", &policy), "so is the scheme");
    }

    #[test]
    fn host_check_stops_rebinding() {
        let policy = default_policy();
        for host in ["127.0.0.1:8467", "localhost:8467", "[::1]:8467", "127.0.0.1:7881", "localhost"] {
            assert!(host_allowed(Some(host), &policy), "{host}");
        }
        assert!(host_allowed(None, &policy), "a script without Host");
        for host in ["evil.example:8467", "127.0.0.1.evil.example:8467", "192.168.1.5:8467", "[::1"] {
            assert!(!host_allowed(Some(host), &policy), "{host}");
        }
        let bound = Policy { bind: "192.168.1.5".into(), hosts: vec!["tap.plant.example".into()], ..policy.clone() };
        assert!(host_allowed(Some("192.168.1.5:8467"), &bound));
        assert!(host_allowed(Some("tap.plant.example:8467"), &bound));
        let any = Policy { bind: "0.0.0.0".into(), ..policy };
        assert!(!host_allowed(Some("0.0.0.0:8467"), &any), "0.0.0.0 is not a name to answer to");
    }

    /// The node ports: a program and a known page write, an unknown page and a rebound name do not.
    #[test]
    fn node_writes() {
        let policy = default_policy();
        let lan = Some("192.168.1.5:9014");
        for origin in [None, Some("https://xtm.wbsps.ca"), Some("http://localhost:5173"), Some("http://192.168.1.5:9014")] {
            assert!(node_may_write(origin, lan, &policy), "{origin:?}");
        }
        assert!(node_may_write(Some("http://[fe80::1]:9014"), Some("[fe80::1]:9014"), &policy));
        for origin in ["https://evil.example", "null", "", "http://192.168.1.5:8080", "http://192.168.1.6:9014"] {
            assert!(!node_may_write(Some(origin), lan, &policy), "{origin}");
        }
        assert!(!node_may_write(Some("http://evil.example:9014"), Some("evil.example:9014"), &policy), "DNS rebinding");
        assert!(!node_may_write(Some("http://evil.example"), None, &policy));
        let test = Policy { origins: vec!["null".into()], ..policy };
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
        if let Some(machine) = machine_name() {
            assert!(host_allowed_at(Some(&format!("{machine}.local:9017")), "192.168.1.5"), "{machine}");
            assert!(host_allowed_at(Some(&format!("{machine}:9016")), "127.0.0.1"), "{machine}");
            assert!(!host_allowed_at(Some(&format!("{machine}.rebound.example")), "127.0.0.1"), "{machine}");
        }
        assert!(matches!(check_at("GET", None, Some("rebound.example"), "127.0.0.1"), Verdict::Refuse(_)));
        assert_eq!(check_at("GET", None, Some("127.0.0.1:9017"), "127.0.0.1"), Verdict::Allow(cors_headers(None)));
        assert!(matches!(check_at("GET", Some("https://xtm.wbsps.ca"), Some("192.168.1.5:9016"), "192.168.1.5"), Verdict::Allow(_)));
        assert!(matches!(check_at("POST", Some("https://evil.example"), Some("127.0.0.1:9016"), "127.0.0.1"), Verdict::Refuse(_)));
        assert_eq!(check_at("OPTIONS", Some("https://evil.example"), Some("127.0.0.1:9016"), "127.0.0.1"), Verdict::Preflight);
    }

    /// The peer rule: this machine needs no token; each other machine needs the right one (H7).
    #[test]
    fn peers() {
        let without = default_policy();
        let with = Policy { token: Some("s3cret".into()), ..default_policy() };
        let other = Some("192.168.1.20".parse().unwrap());
        for this_machine in ["127.0.0.1", "127.0.0.2", "::1", "::ffff:127.0.0.1"] {
            assert!(peer_allowed(Some(this_machine.parse().unwrap()), None, &without), "{this_machine}");
        }
        assert!(!peer_allowed(other, None, &without));
        assert!(!peer_allowed(other, Some("Bearer s3cret"), &without), "no WBS_API_TOKEN: no other machine");
        assert!(!peer_allowed(other, Some("Bearer "), &without));
        assert!(!peer_allowed(None, None, &with), "no address is not this machine");
        assert!(peer_allowed(other, Some("Bearer s3cret"), &with));
        assert!(peer_allowed(other, Some("bearer  s3cret"), &with));
        assert!(peer_allowed(other, Some("Basic YW55OnMzY3JldA=="), &with), "any:s3cret");
        assert!(peer_allowed(other, Some("Basic OnMzY3JldA"), &with), ":s3cret, no padding");
        for wrong in ["", "s3cret", "Bearer s3cre", "Bearer s3cret2", "Bearer S3CRET", "Digest s3cret", "Basic s3cret", "Basic czNjcmV0", "Basic YW55Ondyb25n", "Basic ****"] {
            assert!(!peer_allowed(other, Some(wrong), &with), "{wrong}");
        }
    }

    /// The control peer rule: this machine, a listed address and a token holder write; nobody else does (H5).
    #[test]
    fn control_peers_rule() {
        let policy = Policy { token: Some("s3cret".into()), ..default_policy() };
        let address = |text: &str| Some(text.parse::<IpAddr>().unwrap());
        let unset = read_control_peers(None);
        assert!(!control_rule(address("192.168.1.20"), None, &unset, &policy), "not set: no other machine");
        assert!(control_rule(address("127.0.0.1"), None, &unset, &policy), "not set: this machine");
        let blocks = read_control_peers(Some("loopback, 10.0.0.7, 192.168.5.0/24, fd00::/8, nonsense, 10.0.0.0/40"));
        assert_eq!(blocks.len(), 3);
        for allowed in ["127.0.0.1", "::1", "10.0.0.7", "192.168.5.200", "::ffff:10.0.0.7", "fd12::1"] {
            assert!(control_rule(address(allowed), None, &blocks, &policy), "{allowed}");
        }
        for refused in ["10.0.0.8", "192.168.6.1", "fe80::1"] {
            assert!(!control_rule(address(refused), None, &blocks, &policy), "{refused}");
            assert!(!control_rule(address(refused), Some("Bearer wrong"), &blocks, &policy), "{refused}");
            assert!(control_rule(address(refused), Some("Bearer s3cret"), &blocks, &policy), "{refused}");
        }
        assert!(!control_rule(None, None, &blocks, &policy), "no address is not this machine");
        assert!(read_control_peers(Some("")).is_empty());
        assert!(control_rule(address("10.9.9.9"), None, &[PeerBlock::parse("0.0.0.0/0").unwrap()], &policy));
    }

    #[test]
    fn verdicts() {
        let policy = default_policy();
        // curl: no Origin, a loopback Host.
        assert_eq!(check("POST", None, Some("127.0.0.1:8467"), &policy), Verdict::Allow(vec![("Vary".into(), "Origin".into())]));
        // The XTM: the guard echoes its origin, never *.
        match check("POST", Some("https://xtm.wbsps.ca"), Some("127.0.0.1:8467"), &policy) {
            Verdict::Allow(headers) => {
                assert!(headers.contains(&("Access-Control-Allow-Origin".into(), "https://xtm.wbsps.ca".into())));
                assert!(headers.contains(&("Access-Control-Allow-Private-Network".into(), "true".into())));
                assert!(headers.contains(&("Vary".into(), "Origin".into())));
                assert!(!headers.iter().any(|(_, other)| other == "*"));
            }
            other => panic!("{other:?}"),
        }
        // A hostile page: the guard refuses its POST and sends a bare preflight.
        assert!(matches!(check("POST", Some("https://evil.example"), Some("127.0.0.1:8467"), &policy), Verdict::Refuse(_)));
        assert!(matches!(check("GET", Some("https://evil.example"), Some("127.0.0.1:8467"), &policy), Verdict::Refuse(_)));
        assert_eq!(check("OPTIONS", Some("https://evil.example"), Some("127.0.0.1:8467"), &policy), Verdict::Preflight);
        // DNS rebinding: a request that looks allowed, to a hostile name.
        assert!(matches!(check("POST", None, Some("evil.example:8467"), &policy), Verdict::Refuse(_)));
        assert!(matches!(check("GET", Some("http://evil.example:8467"), Some("evil.example:8467"), &policy), Verdict::Refuse(_)));
    }
}

/// The unit test of `write_private`.
#[cfg(all(test, unix))]
mod private_file_tests {
    use super::write_private;
    use std::os::unix::fs::PermissionsExt;

    /// Checks that a new file and an old file that everyone could read both end with mode 0600.
    #[test]
    fn the_file_is_for_the_owner_only() {
        let folder = std::env::temp_dir().join(format!("wbs-private-file-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("secret.json");
        let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        write_private(&path, "first").unwrap();
        assert_eq!(mode(), 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "second").unwrap();
        assert_eq!((mode(), std::fs::read_to_string(&path).unwrap().as_str()), (0o600, "second"));
        std::fs::remove_dir_all(&folder).ok();
    }
}
