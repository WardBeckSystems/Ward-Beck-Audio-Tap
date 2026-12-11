// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The install profile (docs/INSTALL-PROFILES.md §2, Tap #6): what this Tap may do on the network.
//!
//! One profile of four, each a set of gates:
//!
//! | gate          | listen | local | full | lab |
//! |---------------|--------|-------|------|-----|
//! | receive       | yes    | no    | yes  | yes |
//! | transmit      | no     | no    | yes  | yes |
//! | announce      | no     | no    | yes  | yes |
//! | loopback_only | no     | yes   | no   | no  |
//! | panel_fetch   | yes    | no    | yes  | yes |
//! | docker_extras | no     | no    | no   | yes |
//!
//! `loopback_only` forces the bind to 127.0.0.1 whatever WBS_BIND says (Local only). Listen binds 127.0.0.1 by
//! default like every profile; a container may still set WBS_BIND.
//!
//! Where it comes from, first found wins: `--profile <p>` > `WBS_PROFILE` > `profile` in `tap.json` > `full`. A bad
//! value is logged and the next source is asked. `overrides.announce` / `overrides.transmit` in `tap.json` apply after
//! the table. The existing `WBS_*` switches of each item (`WBS_AES67_SAP=0`, `WBS_DISCOVERY_LIVE=1` …) stay final.
//!
//! `tap.json` (`config_path()`): Linux `${XDG_CONFIG_HOME:-~/.config}/ward-beck-audio-tap/`, macOS
//! `~/Library/Application Support/Ward-Beck Audio Tap/`, Windows `%APPDATA%\Ward-Beck Audio Tap\`; `WBS_CONFIG`
//! names another file (tests, Docker).
//!
//! The live state: `init(args)` once in main, then `current()`, `gates()`, `set()` (saves `tap.json` and tells the
//! watchers registered with `on_change`, so transmitters and announcers stop at once).

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Listen,
    Local,
    Full,
    Lab,
}

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::Listen, Profile::Local, Profile::Full, Profile::Lab];

    pub fn name(self) -> &'static str {
        match self {
            Profile::Listen => "listen",
            Profile::Local => "local",
            Profile::Full => "full",
            Profile::Lab => "lab",
        }
    }

    /// "listen", "Listen ", "LOCAL" …; None for anything else.
    pub fn parse(s: &str) -> Option<Profile> {
        let s = s.trim().to_ascii_lowercase();
        Profile::ALL.into_iter().find(|p| p.name() == s)
    }
}

/// What a profile allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gates {
    /// join multicast: AoIP/AES67 rx, SAP listen, mDNS browse, PTP sniff
    pub receive: bool,
    /// put media on the wire: AES67 / ipMXL / DIST / batch / arpeggio / ANC
    pub transmit: bool,
    /// tell the network: SAP send, RAVENNA/NMOS mDNS, RTSP 9010/9011, IS-07 :9013 / IS-12 :9014, toolkit registry
    pub announce: bool,
    /// bind 127.0.0.1 whatever WBS_BIND says
    pub loopback_only: bool,
    /// panel ports may fetch the XTM from the web when there is no site
    pub panel_fetch: bool,
    /// start the lab's Docker extras (NMOS toolkit, CBC stack)
    pub docker_extras: bool,
}

impl Gates {
    pub fn json(&self) -> Value {
        json!({
            "receive": self.receive, "transmit": self.transmit, "announce": self.announce,
            "loopback_only": self.loopback_only, "panel_fetch": self.panel_fetch, "docker_extras": self.docker_extras,
        })
    }
}

/// The table of docs/INSTALL-PROFILES.md §2.
pub fn table(p: Profile) -> Gates {
    let (receive, transmit, announce, loopback_only, panel_fetch, docker_extras) = match p {
        Profile::Listen => (true, false, false, false, true, false),
        Profile::Local => (false, false, false, true, false, false),
        Profile::Full => (true, true, true, false, true, false),
        Profile::Lab => (true, true, true, false, true, true),
    };
    Gates { receive, transmit, announce, loopback_only, panel_fetch, docker_extras }
}

/// Where the profile came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Flag,
    Env,
    File,
    Default,
    /// set while running (POST /api/profile); also saved to the file
    Live,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Flag => "flag",
            Source::Env => "env",
            Source::File => "file",
            Source::Default => "default",
            Source::Live => "live",
        }
    }
}

/// Per-item overrides in `tap.json` (null = the table decides).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub announce: Option<bool>,
    pub transmit: Option<bool>,
}

/// `tap.json`: { "profile": "full", "test_mode": false, "site": null, "overrides": { "announce": null, "transmit": null } }.
/// Unknown keys are kept as they were when the file is written again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub profile: Option<String>,
    pub test_mode: bool,
    pub site: Option<String>,
    pub overrides: Overrides,
    pub rest: Map<String, Value>,
}

impl Config {
    pub fn from_json(v: &Value) -> Config {
        let o = v.as_object().cloned().unwrap_or_default();
        let ov = &v["overrides"];
        Config {
            profile: v["profile"].as_str().map(str::to_string),
            test_mode: v["test_mode"].as_bool().unwrap_or(false),
            site: v["site"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string),
            overrides: Overrides { announce: ov["announce"].as_bool(), transmit: ov["transmit"].as_bool() },
            rest: o,
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = self.rest.clone();
        m.insert("profile".into(), json!(self.profile));
        m.insert("test_mode".into(), json!(self.test_mode));
        m.insert("site".into(), json!(self.site));
        m.insert("overrides".into(), json!({"announce": self.overrides.announce, "transmit": self.overrides.transmit}));
        Value::Object(m)
    }

    /// The file, or the defaults when it is missing or not JSON (logged).
    pub fn load(path: &std::path::Path) -> Config {
        match std::fs::read_to_string(path) {
            Ok(t) => match serde_json::from_str::<Value>(&t) {
                Ok(v) => Config::from_json(&v),
                Err(e) => {
                    wbs_log::warn("profile", &format!("{}: not JSON ({e}); defaults used", path.display()));
                    Config::default()
                }
            },
            Err(_) => Config::default(),
        }
    }

    /// Write atomically: `<file>.tmp`, then rename over the file.
    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(&self.to_json()).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text + "\n").map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The table, then the overrides.
pub fn apply(g: Gates, o: &Overrides) -> Gates {
    Gates { announce: o.announce.unwrap_or(g.announce), transmit: o.transmit.unwrap_or(g.transmit), ..g }
}

/// `--profile` > `WBS_PROFILE` > the file > `full`. A value that names no profile is logged and passed over.
pub fn resolve(flag: Option<&str>, env: Option<&str>, file: Option<&str>) -> (Profile, Source) {
    for (v, src) in [(flag, Source::Flag), (env, Source::Env), (file, Source::File)] {
        let Some(v) = v else { continue };
        match Profile::parse(v) {
            Some(p) => return (p, src),
            None => wbs_log::warn("profile", &format!("{} profile {v:?} is none of listen local full lab: passed over", src.name())),
        }
    }
    (Profile::Full, Source::Default)
}

/// `--profile X` or `--profile=X`.
pub fn flag_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let eq = format!("{name}=");
    args.iter().enumerate().find_map(|(i, a)| {
        if a == name {
            args.get(i + 1).map(String::as_str)
        } else {
            a.strip_prefix(&eq)
        }
    })
}

/// `tap.json`'s folder on this OS (WBS_CONFIG names the file itself).
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("WBS_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(home).join("Ward-Beck Audio Tap")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Ward-Beck Audio Tap")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("ward-beck-audio-tap")
    };
    dir.join("tap.json")
}

struct Live {
    profile: Profile,
    source: Source,
    config: Config,
    path: PathBuf,
}

fn live() -> &'static RwLock<Live> {
    static L: OnceLock<RwLock<Live>> = OnceLock::new();
    L.get_or_init(|| RwLock::new(load_live(&[])))
}

fn load_live(args: &[String]) -> Live {
    let path = config_path();
    let config = Config::load(&path);
    let env = std::env::var("WBS_PROFILE").ok().filter(|v| !v.trim().is_empty());
    let (profile, source) = resolve(flag_value(args, "--profile"), env.as_deref(), config.profile.as_deref());
    Live { profile, source, config, path }
}

/// Read the flag, the environment and `tap.json` (main, before the plugins start).
pub fn init(args: &[String]) {
    let l = load_live(args);
    wbs_log::info("profile", &format!("profile {} (from {}), config {}", l.profile.name(), l.source.name(), l.path.display()));
    *live().write().unwrap_or_else(|e| e.into_inner()) = l;
}

fn read<T>(f: impl FnOnce(&Live) -> T) -> T {
    f(&live().read().unwrap_or_else(|e| e.into_inner()))
}

pub fn current() -> Profile {
    read(|l| l.profile)
}

pub fn source() -> Source {
    read(|l| l.source)
}

/// The table for the current profile, then `tap.json`'s overrides.
pub fn gates() -> Gates {
    read(|l| apply(table(l.profile), &l.config.overrides))
}

pub fn config() -> Config {
    read(|l| l.config.clone())
}

pub fn path() -> PathBuf {
    read(|l| l.path.clone())
}

pub fn test_mode() -> bool {
    read(|l| l.config.test_mode)
}

type Watcher = Box<dyn Fn(&Gates, &Gates) + Send + Sync>;

fn watchers() -> &'static Mutex<Vec<Watcher>> {
    static W: OnceLock<Mutex<Vec<Watcher>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// Call `f(old, new)` after every live change of the gates (transmitters stop, announcers say goodbye …).
pub fn on_change(f: impl Fn(&Gates, &Gates) + Send + Sync + 'static) {
    watchers().lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(f));
}

/// A change between these gates needs the Tap started again (the bind address) or the installer (the firewall).
pub fn restart_needed(old: &Gates, new: &Gates) -> bool {
    old.loopback_only != new.loopback_only || old.receive != new.receive
}

/// Switch the profile live: saved to `tap.json` and the watchers told. Ok(restart needed).
pub fn set(p: Profile) -> Result<bool, String> {
    let (old, new, cfg, path) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = apply(table(l.profile), &l.config.overrides);
        l.profile = p;
        l.source = Source::Live;
        l.config.profile = Some(p.name().into());
        (old, apply(table(p), &l.config.overrides), l.config.clone(), l.path.clone())
    };
    cfg.save(&path)?;
    wbs_log::info("profile", &format!("profile {} set live, saved in {}", p.name(), path.display()));
    if old != new {
        for w in watchers().lock().unwrap_or_else(|e| e.into_inner()).iter() {
            w(&old, &new);
        }
    }
    Ok(restart_needed(&old, &new))
}

/// Switch the profile in this process only, nothing saved, the watchers told (unit tests of the gated plugins).
pub fn set_unsaved(p: Profile) {
    let (old, new) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = apply(table(l.profile), &l.config.overrides);
        l.profile = p;
        l.source = Source::Live;
        (old, apply(table(p), &l.config.overrides))
    };
    if old != new {
        for w in watchers().lock().unwrap_or_else(|e| e.into_inner()).iter() {
            w(&old, &new);
        }
    }
}

/// TEST MODE (#11 builds on it): kept in `tap.json`.
pub fn set_test_mode(on: bool) -> Result<(), String> {
    let (cfg, path) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        l.config.test_mode = on;
        (l.config.clone(), l.path.clone())
    };
    cfg.save(&path)
}

/// Why a transmitter may not start now, or None when it may.
pub fn refuse_transmit() -> Option<String> {
    if gates().transmit {
        None
    } else {
        Some(format!("profile {}: no transmitters", current().name()))
    }
}

/// May the Tap announce itself (SAP, mDNS, RTSP, NMOS nodes)? The profile's gate (with the override); WBS_DRY_RUN
/// keeps a test Tap quiet as before; `escape` (WBS_DISCOVERY_LIVE, WBS_IS07_LIVE …) =1 is final and lets it speak.
pub fn announce_with(escape: Option<&str>) -> bool {
    announce_rule(gates().announce, crate::dry_run(), escape.and_then(|k| std::env::var(k).ok()).as_deref() == Some("1"))
}

/// announce_with() with no module escape.
pub fn announce() -> bool {
    announce_with(None)
}

/// The rule behind announce_with: an escape is final, else the gate and not a dry run.
pub fn announce_rule(gate: bool, dry_run: bool, escape: bool) -> bool {
    escape || (gate && !dry_run)
}

/// Why the Tap stays quiet now, or None (for the status pages).
pub fn quiet_reason() -> Option<String> {
    if !gates().announce {
        Some(format!("profile {}: no announcements", current().name()))
    } else if crate::dry_run() {
        Some("WBS_DRY_RUN: no announcements".into())
    } else {
        None
    }
}

// ── UPSTREAM: the Tap hears itself (owner, 2026-12-11: "hear itself and filter itself out. hearing itself green
// lights upstream") ──

/// Two SAP intervals (30 s each) and a little: one lost announcement is forgiven.
pub const UPSTREAM_WINDOW_S: f64 = 65.0;

fn heard() -> &'static Mutex<Vec<(&'static str, std::time::Instant)>> {
    static H: OnceLock<Mutex<Vec<(&'static str, std::time::Instant)>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

/// The Tap heard its own announcement come back ("sap", "ravenna", "nmos"): the network path works. The listener
/// that heard it keeps it out of its list of what is out there.
pub fn heard_self(kind: &'static str) {
    let mut h = heard().lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    match h.iter_mut().find(|(k, _)| *k == kind) {
        Some(e) => e.1 = now,
        None => h.push((kind, now)),
    }
}

/// The UPSTREAM lamp from what was heard: (kind, seconds ago) of each kind, the announcing state and its reason.
pub fn upstream_of(heard: &[(&str, f64)], announcing: bool, quiet: Option<String>) -> Value {
    let fresh = heard.iter().filter(|(_, age)| *age <= UPSTREAM_WINDOW_S).min_by(|a, b| a.1.total_cmp(&b.1));
    let lit = fresh.is_some();
    let reason = if lit {
        None
    } else if !announcing {
        Some(format!("{}: nothing announced, nothing to hear back", quiet.unwrap_or_else(|| "quiet".into())))
    } else {
        match heard.iter().map(|(_, a)| *a).reduce(f64::min) {
            Some(age) => Some(format!("own announcement not heard back for {age:.0} s")),
            None => Some("own announcement not heard back yet".into()),
        }
    };
    let mut by_kind = Map::new();
    for (k, age) in heard {
        by_kind.insert((*k).into(), json!((age * 10.0).round() / 10.0));
    }
    json!({"lit": lit, "by": fresh.map(|(k, _)| *k), "heard_s_ago": by_kind, "reason": reason, "window_s": UPSTREAM_WINDOW_S})
}

/// GET: {lit, by, heard_s_ago: {sap, ravenna, nmos}, reason}: green when the Tap heard itself lately.
pub fn upstream() -> Value {
    let h: Vec<(&str, f64)> = heard().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, t)| (*k, t.elapsed().as_secs_f64())).collect();
    upstream_of(&h, announce(), quiet_reason())
}

/// {name, source, gates, upstream}: what /api/status and /api/diagnostics show.
pub fn summary() -> Value {
    let mut v = read(|l| json!({"name": l.profile.name(), "source": l.source.name(), "gates": apply(table(l.profile), &l.config.overrides).json()}));
    v["announce"] = json!(announce());
    v["upstream"] = upstream();
    v
}

/// GET /api/profile.
pub fn json() -> Value {
    let v = read(|l| {
        json!({
            "profile": l.profile.name(),
            "source": l.source.name(),
            "gates": apply(table(l.profile), &l.config.overrides).json(),
            "test_mode": l.config.test_mode,
            "config_path": l.path.display().to_string(),
            "profiles": Profile::ALL.iter().map(|p| p.name()).collect::<Vec<_>>(),
        })
    });
    let mut v = v;
    v["announce"] = json!(announce());
    v["upstream"] = upstream();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for p in Profile::ALL {
            assert_eq!(Profile::parse(p.name()), Some(p));
        }
        assert_eq!(Profile::parse(" LISTEN "), Some(Profile::Listen));
        assert_eq!(Profile::parse("loud"), None);
    }

    #[test]
    fn gates_follow_the_docs_table() {
        // (receive, transmit, announce, loopback_only, panel_fetch, docker_extras)
        let want = [
            (Profile::Listen, (true, false, false, false, true, false)),
            (Profile::Local, (false, false, false, true, false, false)),
            (Profile::Full, (true, true, true, false, true, false)),
            (Profile::Lab, (true, true, true, false, true, true)),
        ];
        for (p, (r, t, a, l, f, d)) in want {
            let g = table(p);
            assert_eq!((g.receive, g.transmit, g.announce, g.loopback_only, g.panel_fetch, g.docker_extras), (r, t, a, l, f, d), "{p:?}");
        }
    }

    #[test]
    fn precedence_flag_env_file_default() {
        assert_eq!(resolve(Some("lab"), Some("listen"), Some("local")), (Profile::Lab, Source::Flag));
        assert_eq!(resolve(None, Some("listen"), Some("local")), (Profile::Listen, Source::Env));
        assert_eq!(resolve(None, None, Some("local")), (Profile::Local, Source::File));
        assert_eq!(resolve(None, None, None), (Profile::Full, Source::Default));
        assert_eq!(resolve(Some("listen"), None, None), (Profile::Listen, Source::Flag));
        assert_eq!(resolve(Some("local"), None, Some("lab")), (Profile::Local, Source::Flag));
        assert_eq!(resolve(None, Some("lab"), None), (Profile::Lab, Source::Env));
    }

    #[test]
    fn a_bad_value_falls_through() {
        assert_eq!(resolve(Some("bogus"), Some("listen"), Some("local")), (Profile::Listen, Source::Env));
        assert_eq!(resolve(Some("bogus"), Some("nope"), Some("local")), (Profile::Local, Source::File));
        assert_eq!(resolve(None, Some("nope"), Some("x")), (Profile::Full, Source::Default));
    }

    #[test]
    fn overrides_apply_after_the_table() {
        let listen = table(Profile::Listen);
        let g = apply(listen, &Overrides { announce: Some(true), transmit: None });
        assert!(g.announce && !g.transmit && g.receive);
        let g = apply(table(Profile::Full), &Overrides { announce: Some(false), transmit: Some(false) });
        assert!(!g.announce && !g.transmit);
        assert_eq!(apply(listen, &Overrides::default()), listen);
    }

    #[test]
    fn flag_forms() {
        let a: Vec<String> = ["--no-browser", "--profile", "listen"].iter().map(|s| s.to_string()).collect();
        assert_eq!(flag_value(&a, "--profile"), Some("listen"));
        let a: Vec<String> = ["--profile=lab"].iter().map(|s| s.to_string()).collect();
        assert_eq!(flag_value(&a, "--profile"), Some("lab"));
        assert_eq!(flag_value(&[], "--profile"), None);
    }

    #[test]
    fn config_round_trips_and_keeps_unknown_keys() {
        let v = json!({"profile": "listen", "test_mode": true, "site": "/opt/site", "overrides": {"announce": true, "transmit": null}, "x": 1});
        let c = Config::from_json(&v);
        assert_eq!(c.profile.as_deref(), Some("listen"));
        assert!(c.test_mode);
        assert_eq!(c.site.as_deref(), Some("/opt/site"));
        assert_eq!(c.overrides, Overrides { announce: Some(true), transmit: None });
        let back = c.to_json();
        assert_eq!(back["x"], 1);
        assert_eq!(back["profile"], "listen");
        let dir = std::env::temp_dir().join(format!("wbs-profile-test-{}", std::process::id()));
        let f = dir.join("tap.json");
        c.save(&f).unwrap();
        assert_eq!(Config::load(&f), Config::from_json(&back));
        std::fs::write(&f, "not json").unwrap();
        assert_eq!(Config::load(&f), Config::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn announce_rule_table() {
        // (gate, dry_run, escape) -> announce
        assert!(announce_rule(true, false, false), "full");
        assert!(!announce_rule(false, false, false), "listen");
        assert!(!announce_rule(true, true, false), "full + DRY_RUN stays quiet");
        assert!(!announce_rule(false, true, false), "listen + DRY_RUN");
        assert!(announce_rule(true, true, true), "the module's *_LIVE escape is final");
        assert!(announce_rule(false, false, true), "an env switch beats the profile");
    }

    #[test]
    fn upstream_lamp() {
        let lit = upstream_of(&[("sap", 12.0), ("ravenna", 300.0)], true, None);
        assert_eq!((lit["lit"].as_bool(), lit["by"].as_str()), (Some(true), Some("sap")));
        assert!(lit["reason"].is_null());
        let stale = upstream_of(&[("sap", 90.0)], true, None);
        assert_eq!(stale["lit"], false);
        assert!(stale["reason"].as_str().unwrap().contains("90 s"));
        let never = upstream_of(&[], true, None);
        assert!(never["reason"].as_str().unwrap().contains("not heard back yet"));
        let quiet = upstream_of(&[], false, Some("profile listen: no announcements".into()));
        assert_eq!(quiet["lit"], false);
        assert!(quiet["reason"].as_str().unwrap().starts_with("profile listen"));
    }

    #[test]
    fn restart_only_for_bind_or_receive() {
        assert!(!restart_needed(&table(Profile::Full), &table(Profile::Listen)));
        assert!(restart_needed(&table(Profile::Full), &table(Profile::Local)));
        assert!(!restart_needed(&table(Profile::Full), &table(Profile::Lab)));
    }
}
