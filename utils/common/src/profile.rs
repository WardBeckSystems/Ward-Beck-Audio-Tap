// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The install profile (docs/INSTALL-PROFILES.md §2, Tap #6): what this Tap can do on the network.
//!
//! Why a separate file: the profile is one job. main.rs, the host and each plugin that receives, transmits or
//! announces read its gates. The UPSTREAM lamp is in profile/upstream.rs.
//!
//! There are four profiles. Each profile is a set of gates:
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
//! The ports each profile opens in the firewall, and so binds on every interface, are in linux/tap-ports.tsv
//! (profile/ports.rs, Tap #83): a control port binds 0.0.0.0 only in a profile that opens it (`bind_ip`).
//!
//! `loopback_only` forces the bind to 127.0.0.1, for all values of WBS_BIND (Local only). Listen binds 127.0.0.1 by
//! default, as all profiles do. A container can still set WBS_BIND.
//!
//! The source order (the first found wins): `--profile <p>` > `WBS_PROFILE` > `profile` in `tap.json` > `full`. The
//! Tap logs a bad value and asks the next source. `overrides.announce` / `overrides.transmit` in `tap.json` apply
//! after the table. The `WBS_*` switches of each item (`WBS_AES67_SAP=0`, `WBS_DISCOVERY_LIVE=1` …) stay final.
//!
//! `tap.json` (`config_path()`): Linux `${XDG_CONFIG_HOME:-~/.config}/ward-beck-audio-tap/`, macOS
//! `~/Library/Application Support/Ward-Beck Audio Tap/`, Windows `%APPDATA%\Ward-Beck Audio Tap\`. `WBS_CONFIG`
//! names a different file (tests, Docker).
//!
//! The live state: `init(args)` one time in main, then `current()`, `gates()`, `set()`. `set()` saves `tap.json` and
//! tells the watchers registered with `on_change`, so that transmitters and announcers stop at once.
//!
//! `lab` needs Linux (Tap #11): Docker host network and the MXL domain in /dev/shm. On another OS the flag, the
//! environment or the file that names `lab` gives `full`, the log says why, and /api/profile gives the reason as
//! `refused`. POST /api/profile `lab` gives the reason as an error and changes nothing.
//!
//! TEST MODE (Tap #10, plan item 11) is one more switch, in any profile: `WBS_TEST_MODE` > `test_mode` in `tap.json`
//! > off. While it is off, the test transmitters (tones on AES67, Bit Spitter, batch, arpeggio, DA outputs,
//! Discovery's wraps) stay off the wire, at boot too; their settings stay. `set_test_mode()` saves it and tells the
//! watchers (`Gates::test_signal`), so that they come back as they were left.

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, RwLock};

mod ports;
pub use ports::{bind_ip, lan, opened, rows as port_rows, PortRow, Tier};
mod upstream;
pub use upstream::{heard_self, upstream, upstream_of, UPSTREAM_WINDOW_S};

/// The four install profiles. Why: the installer and the user pick one; the gates follow from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Listen,
    Local,
    Full,
    Lab,
}

impl Profile {
    /// All profiles, in the order of the table. Why: parse and /api/profile list them.
    pub const ALL: [Profile; 4] = [Profile::Listen, Profile::Local, Profile::Full, Profile::Lab];

    /// Gives the name of the profile ("listen" …). Why: the JSON, tap.json and the log use it.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Listen => "listen",
            Profile::Local => "local",
            Profile::Full => "full",
            Profile::Lab => "lab",
        }
    }

    /// Parses "listen", "Listen ", "LOCAL" … Gives None for other text. Why: the flag, the environment and the file.
    pub fn parse(s: &str) -> Option<Profile> {
        let s = s.trim().to_ascii_lowercase();
        Profile::ALL.into_iter().find(|p| p.name() == s)
    }
}

/// The gates: what a profile allows. Why: each plugin asks one gate before it acts on the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gates {
    /// join multicast: AoIP/AES67 rx, SAP listen, mDNS browse, PTP sniff
    pub receive: bool,
    /// send media on the network: AES67 / ipMXL / DIST / batch / arpeggio / ANC
    pub transmit: bool,
    /// announce on the network: SAP send, RAVENNA/NMOS mDNS, RTSP 9010/9011, IS-07 :9013 / IS-12 :9014, toolkit registry
    pub announce: bool,
    /// bind 127.0.0.1, for all values of WBS_BIND
    pub loopback_only: bool,
    /// panel ports can fetch the XTM from the web when there is no site
    pub panel_fetch: bool,
    /// start the lab's Docker extras (NMOS toolkit, CBC stack)
    pub docker_extras: bool,
    /// TEST MODE (#11): the test transmitters can go on the wire. Not part of the table: `tap.json` or WBS_TEST_MODE.
    pub test_mode: bool,
}

impl Gates {
    /// Gives the gates as JSON. Why: /api/profile and /api/status show them.
    pub fn json(&self) -> Value {
        json!({
            "receive": self.receive, "transmit": self.transmit, "announce": self.announce,
            "loopback_only": self.loopback_only, "panel_fetch": self.panel_fetch, "docker_extras": self.docker_extras,
        })
    }

    /// Tells if the test transmitters can send: transmit is allowed and TEST MODE is on.
    /// Why: the watchers of the test transmitters compare it between the old and the new gates.
    pub fn test_signal(&self) -> bool {
        self.transmit && self.test_mode
    }
}

/// Gives the gates of profile `p`: the table of docs/INSTALL-PROFILES.md §2. Why: the one source of the table.
pub fn table(p: Profile) -> Gates {
    let (receive, transmit, announce, loopback_only, panel_fetch, docker_extras) = match p {
        Profile::Listen => (true, false, false, false, true, false),
        Profile::Local => (false, false, false, true, false, false),
        Profile::Full => (true, true, true, false, true, false),
        Profile::Lab => (true, true, true, false, true, true),
    };
    Gates { receive, transmit, announce, loopback_only, panel_fetch, docker_extras, test_mode: false }
}

/// The reason why `lab` is refused off Linux. Why: the log, /api/profile and POST /api/profile give the same text.
pub const LAB_NEEDS_LINUX: &str = "lab profile needs Linux (Docker host network, /dev/shm MXL)";

/// Gives the profile that this OS can run, and the reason when it is not `p`: `lab` off Linux gives `full`.
/// Why: the lab's Docker extras use the host network and /dev/shm, which only Linux has (Tap #11).
pub fn allowed(p: Profile, linux: bool) -> (Profile, Option<&'static str>) {
    if p == Profile::Lab && !linux {
        (Profile::Full, Some(LAB_NEEDS_LINUX))
    } else {
        (p, None)
    }
}

/// The source of the profile. Why: the log and /api/profile show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Flag,
    Env,
    File,
    Default,
    /// set while the Tap runs (POST /api/profile); also saved to the file
    Live,
}

impl Source {
    /// Gives the name of the source ("flag" …). Why: the JSON and the log use it.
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

/// The overrides of single gates in `tap.json` (null = the table decides). Why: a plant can open or close one gate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub announce: Option<bool>,
    pub transmit: Option<bool>,
}

/// `tap.json`: { "profile": "full", "test_mode": false, "site": null, "overrides": { "announce": null, "transmit": null } }.
/// When the Tap writes the file again, it keeps unknown keys as they were.
///
/// Why: the installers and the user keep the settings of the Tap in this one file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub profile: Option<String>,
    pub test_mode: bool,
    pub site: Option<String>,
    pub overrides: Overrides,
    pub rest: Map<String, Value>,
}

impl Config {
    /// Reads a config from JSON. Missing keys get the defaults. Why: load and the tests use it.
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

    /// Gives the config as JSON, with the unknown keys. Why: save writes it.
    pub fn to_json(&self) -> Value {
        let mut m = self.rest.clone();
        m.insert("profile".into(), json!(self.profile));
        m.insert("test_mode".into(), json!(self.test_mode));
        m.insert("site".into(), json!(self.site));
        m.insert("overrides".into(), json!({"announce": self.overrides.announce, "transmit": self.overrides.transmit}));
        Value::Object(m)
    }

    /// Reads the file, or gives the defaults when it is missing or not JSON (logged). Why: the start reads tap.json.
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

    /// Writes the file atomically: `<file>.tmp`, then a rename over the file. Why: a crash must not leave half a file.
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

/// Applies the overrides to the gates of the table. Why: the gates in force are the table, then the overrides.
pub fn apply(g: Gates, o: &Overrides) -> Gates {
    Gates { announce: o.announce.unwrap_or(g.announce), transmit: o.transmit.unwrap_or(g.transmit), ..g }
}

/// Picks the profile: `--profile` > `WBS_PROFILE` > the file > `full`. The function logs a value that names no
/// profile and goes to the next source. Why: the start of the Tap and the tests use the same order.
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

/// Gives the value of a flag: `--profile X` or `--profile=X`. Why: `--profile` and `--site` have both forms.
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

/// Gives the path of `tap.json` on this OS (WBS_CONFIG names the file itself; a test has its own, `wbs_log::test_folder`).
/// Why: load and save use it.
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("WBS_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(d) = wbs_log::test_folder() {
        return d.join("tap.json");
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

/// The live state: the profile, its source, the config and the path of the file. Why: one lock holds it.
struct Live {
    profile: Profile,
    source: Source,
    config: Config,
    path: PathBuf,
    /// TEST MODE in force: WBS_TEST_MODE, else `test_mode` of the file; a live set changes it.
    test_mode: bool,
    /// The reason why the profile asked for was not used (`lab` off Linux), or None.
    refused: Option<&'static str>,
}

/// Gives the gates in force of the live state: the table, the overrides, then TEST MODE.
/// Why: gates(), set() and the JSON give the same gates.
fn in_force(l: &Live) -> Gates {
    Gates { test_mode: l.test_mode, ..apply(table(l.profile), &l.config.overrides) }
}

/// Reads WBS_TEST_MODE: 1 / true / on, or 0 / false / off. Other text is logged and passed over.
/// Why: a container or a test rig sets TEST MODE with no file; it comes before the file.
pub fn test_mode_env(v: Option<&str>) -> Option<bool> {
    let v = v?.trim().to_ascii_lowercase();
    match v.as_str() {
        "" => None,
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => {
            wbs_log::warn("profile", &format!("WBS_TEST_MODE {v:?} is none of 1 0 true false on off: passed over"));
            None
        }
    }
}

/// Gives the live state. Without init, it loads without args. Why: tests and tools can read the gates.
fn live() -> &'static RwLock<Live> {
    static L: OnceLock<RwLock<Live>> = OnceLock::new();
    L.get_or_init(|| RwLock::new(load_live(&[])))
}

/// Loads the live state from the args, the environment and tap.json. Why: init and live call it.
fn load_live(args: &[String]) -> Live {
    let path = config_path();
    let config = Config::load(&path);
    let env = std::env::var("WBS_PROFILE").ok().filter(|v| !v.trim().is_empty());
    let (asked, source) = resolve(flag_value(args, "--profile"), env.as_deref(), config.profile.as_deref());
    let (profile, refused) = allowed(asked, cfg!(target_os = "linux"));
    let test_mode = test_mode_env(std::env::var("WBS_TEST_MODE").ok().as_deref()).unwrap_or(config.test_mode);
    Live { profile, source, config, path, test_mode, refused }
}

/// Reads the flag, the environment and `tap.json`, and logs the result (main, before the plugins start).
/// Why: the plugins read the gates when they start.
pub fn init(args: &[String]) {
    let l = load_live(args);
    if let Some(why) = l.refused {
        wbs_log::warn("profile", &format!("{why}: profile {} used", l.profile.name()));
    }
    wbs_log::info("profile", &format!("profile {} (from {}), TEST MODE {}, config {}", l.profile.name(), l.source.name(), if l.test_mode { "on" } else { "off" }, l.path.display()));
    *live().write().unwrap_or_else(|e| e.into_inner()) = l;
}

/// Reads the live state under the lock. Why: the getters below use it.
fn read<T>(f: impl FnOnce(&Live) -> T) -> T {
    f(&live().read().unwrap_or_else(|e| e.into_inner()))
}

/// Gives the current profile. Why: the messages and the JSON name it.
pub fn current() -> Profile {
    read(|l| l.profile)
}

/// Gives the source of the current profile. Why: /api/profile shows it.
pub fn source() -> Source {
    read(|l| l.source)
}

/// Gives the gates in force: the table of the current profile, then the overrides of `tap.json`.
/// Why: each plugin asks it before it acts on the network.
pub fn gates() -> Gates {
    read(in_force)
}

/// Gives a copy of the config. Why: site.rs reads `site` from it.
pub fn config() -> Config {
    read(|l| l.config.clone())
}

/// Gives the path of tap.json. Why: the status pages show it.
pub fn path() -> PathBuf {
    read(|l| l.path.clone())
}

/// Tells if TEST MODE is on. Why: the test transmitters (Tap #10, plan item 11) read it.
pub fn test_mode() -> bool {
    read(|l| l.test_mode)
}

/// Gives true for a flow of a test signal: the REF tones, the Bit Spitters (and the arpeggio), the batch and the Shepard tones.
/// Why: an AES67 transmitter of such a flow is a test transmitter, held while TEST MODE is off.
pub fn test_flow(flow_id: &str) -> bool {
    ["wbs-flow-ref-tone", "wbs-flow-bit-spitter", "wbs-flow-batch-", "wbs-flow-shepard-"].iter().any(|p| flow_id.starts_with(p))
}

/// A function that the Tap calls with (old, new) gates after a live change. Why: see on_change.
type Watcher = Box<dyn Fn(&Gates, &Gates) + Send + Sync>;

/// Gives the registered watchers. Why: set and set_unsaved call them.
fn watchers() -> &'static Mutex<Vec<Watcher>> {
    static W: OnceLock<Mutex<Vec<Watcher>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// Registers `f(old, new)`, which the Tap calls after each live change of the gates.
/// Why: transmitters stop and announcers send their goodbye at once.
pub fn on_change(f: impl Fn(&Gates, &Gates) + Send + Sync + 'static) {
    watchers().lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(f));
}

/// Tells if a change between these gates needs a restart of the Tap (the bind address) or the installer (the firewall).
/// Why: POST /api/profile tells the user.
pub fn restart_needed(old: &Gates, new: &Gates) -> bool {
    old.loopback_only != new.loopback_only || old.receive != new.receive
}

/// Switches the profile live: it saves `tap.json` and tells the watchers. Gives Ok(restart needed).
/// Why: POST /api/profile changes the profile without a restart.
pub fn set(p: Profile) -> Result<bool, String> {
    if let (_, Some(why)) = allowed(p, cfg!(target_os = "linux")) {
        return Err(why.into());
    }
    let (old, new, cfg, path) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = in_force(&l);
        l.profile = p;
        l.source = Source::Live;
        l.refused = None;
        l.config.profile = Some(p.name().into());
        (old, in_force(&l), l.config.clone(), l.path.clone())
    };
    cfg.save(&path)?;
    wbs_log::info("profile", &format!("profile {} set live, saved in {}", p.name(), path.display()));
    tell(&old, &new);
    Ok(restart_needed(&old, &new))
}

/// Switches the profile in this process only, with the OS rule of `allowed`. It saves nothing, and tells the watchers.
/// Why: the unit tests of the gated plugins.
pub fn set_unsaved(p: Profile) {
    let (old, new) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = in_force(&l);
        (l.profile, l.refused) = allowed(p, cfg!(target_os = "linux"));
        l.source = Source::Live;
        (old, in_force(&l))
    };
    tell(&old, &new);
}

/// Gives a lock that the tests take before they switch the profile or TEST MODE of the process.
/// Why: the tests of a crate run in parallel, and the live state is one for the whole process.
#[doc(hidden)]
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static S: Mutex<()> = Mutex::new(());
    S.lock().unwrap_or_else(|e| e.into_inner())
}

/// Calls each watcher with (old, new) when the gates changed. Why: set, set_unsaved and the TEST MODE setters.
fn tell(old: &Gates, new: &Gates) {
    if old != new {
        for w in watchers().lock().unwrap_or_else(|e| e.into_inner()).iter() {
            w(old, new);
        }
    }
}

/// Sets TEST MODE live, saves it in `tap.json` and tells the watchers: the held test transmitters start again as they
/// were left, or stop at once (their settings stay).
///
/// Why: POST /api/profile {test_mode}; the setting stays after a restart.
pub fn set_test_mode(on: bool) -> Result<(), String> {
    let (old, new, cfg, path) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = in_force(&l);
        l.config.test_mode = on;
        l.test_mode = on;
        (old, in_force(&l), l.config.clone(), l.path.clone())
    };
    cfg.save(&path)?;
    wbs_log::info("profile", &format!("TEST MODE {} set live, saved in {}", if on { "on" } else { "off" }, path.display()));
    tell(&old, &new);
    Ok(())
}

/// Sets TEST MODE in this process only. It saves nothing, and tells the watchers.
/// Why: the unit tests of the test transmitters.
pub fn set_test_mode_unsaved(on: bool) {
    let (old, new) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        let old = in_force(&l);
        l.test_mode = on;
        (old, in_force(&l))
    };
    tell(&old, &new);
}

/// Saves one more key of `tap.json` (kept with the unknown keys), e.g. `site_update` of the site self-update.
/// Why: a plugin keeps a small setting in the one settings file of the Tap, beside the profile.
pub fn set_key(key: &str, value: Value) -> Result<(), String> {
    let (cfg, path) = {
        let mut l = live().write().unwrap_or_else(|e| e.into_inner());
        l.config.rest.insert(key.into(), value);
        (l.config.clone(), l.path.clone())
    };
    cfg.save(&path)
}

/// Tells if the Tap can listen on the network: join multicast groups, browse Bonjour, sniff PTP (off in `local`).
/// Why: each listener asks it before it joins or browses.
pub fn receive() -> bool {
    gates().receive
}

/// Gives the reason why a listener cannot start now, or None when it can. Why: the listeners show it to the user.
pub fn refuse_receive() -> Option<String> {
    if receive() {
        None
    } else {
        Some(format!("profile {}: not listening on the network", current().name()))
    }
}

/// Gives the reason why a transmitter cannot start now, or None when it can. Why: each transmitter asks it.
pub fn refuse_transmit() -> Option<String> {
    if gates().transmit {
        None
    } else {
        Some(format!("profile {}: no transmitters", current().name()))
    }
}

/// The reason that the XTM keys show (yellow dot alarm) while TEST MODE holds a test transmitter.
/// Why: one text for each plugin and the XTM.
pub const TEST_MODE_OFF: &str = "TEST MODE off";

/// Gives TEST_MODE_OFF while TEST MODE is off, or None. Why: Discovery's wraps announce no media of their own, so
/// only TEST MODE holds them (the announce gate does the rest).
pub fn refuse_test_mode() -> Option<String> {
    (!test_mode()).then(|| TEST_MODE_OFF.to_string())
}

/// Gives the reason why a test transmitter (tones, Bit Spitter, batch, arpeggio, DA outputs) cannot start now, or
/// None when it can: first the transmit gate of the profile, then TEST MODE.
///
/// Why: each test transmitter asks it where the other transmitters ask refuse_transmit().
pub fn refuse_test_signal() -> Option<String> {
    refuse_transmit().or_else(refuse_test_mode)
}

/// Tells if the Tap can announce itself (SAP, mDNS, RTSP, NMOS nodes).
///
/// - The gate of the profile (with the override) decides first.
/// - WBS_DRY_RUN keeps a test Tap quiet, as before.
/// - `escape` (WBS_DISCOVERY_LIVE, WBS_IS07_LIVE …) =1 is final and allows the announcement.
///
/// Why: each announcer asks it with its own escape.
pub fn announce_with(escape: Option<&str>) -> bool {
    announce_rule(gates().announce, crate::dry_run(), escape.and_then(|k| std::env::var(k).ok()).as_deref() == Some("1"))
}

/// Tells if the Tap can announce, as announce_with() with no escape. Why: the announcers without an escape.
pub fn announce() -> bool {
    announce_with(None)
}

/// The rule of announce_with: an escape is final, else the gate and not a dry run. Why: the tests check the rule alone.
pub fn announce_rule(gate: bool, dry_run: bool, escape: bool) -> bool {
    escape || (gate && !dry_run)
}

/// Gives the reason why the Tap does not announce now, or None. Why: the status pages and the UPSTREAM lamp show it.
pub fn quiet_reason() -> Option<String> {
    if !gates().announce {
        Some(format!("profile {}: no announcements", current().name()))
    } else if crate::dry_run() {
        Some("WBS_DRY_RUN: no announcements".into())
    } else {
        None
    }
}

/// Gives {name, source, gates, upstream}. Why: /api/status and /api/diagnostics show it.
pub fn summary() -> Value {
    let mut v = read(|l| json!({"name": l.profile.name(), "source": l.source.name(), "gates": in_force(l).json(), "test_mode": l.test_mode, "refused": l.refused}));
    v["announce"] = json!(announce());
    v["upstream"] = upstream();
    v
}

/// Gives the answer of GET /api/profile. Why: the profile card of the XTM.
pub fn json() -> Value {
    let v = read(|l| {
        json!({
            "profile": l.profile.name(),
            "source": l.source.name(),
            "gates": in_force(l).json(),
            "test_mode": l.test_mode,
            "config_path": l.path.display().to_string(),
            "refused": l.refused,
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

    /// A test never opens the live flows, the user's tap.json or the Tap's log and settings (Tap #64).
    #[test]
    fn a_test_has_its_own_places() {
        let d = wbs_log::test_folder().expect("this is a test");
        assert!(d.starts_with(std::env::temp_dir()) && d.ends_with(std::process::id().to_string()));
        for (var, p) in [("WBS_CONFIG", config_path()), ("WBS_LOG_FILE", wbs_log::log_path()), ("WBS_SHM_BASE", crate::shm_base().into())] {
            assert!(std::env::var_os(var).is_some() || p.starts_with(&d), "{var}: {}", p.display());
        }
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
    fn local_listens_to_nothing() {
        let _g = serial();
        set_unsaved(Profile::Local);
        assert!(!receive());
        assert_eq!(refuse_receive().as_deref(), Some("profile local: not listening on the network"));
        set_unsaved(Profile::Listen);
        assert!(receive() && refuse_receive().is_none());
        set_unsaved(Profile::Full);
        assert!(receive());
    }

    #[test]
    fn test_mode_env_and_reasons() {
        assert_eq!(test_mode_env(Some("1")), Some(true));
        assert_eq!(test_mode_env(Some(" ON ")), Some(true));
        assert_eq!(test_mode_env(Some("false")), Some(false));
        assert_eq!(test_mode_env(Some("maybe")), None);
        assert_eq!(test_mode_env(Some("")), None);
        assert_eq!(test_mode_env(None), None);
        assert!(test_flow("wbs-flow-ref-tone") && test_flow("wbs-flow-ref-tone-low") && test_flow("wbs-flow-bit-spitter-arp"));
        assert!(test_flow("wbs-flow-batch-239-255") && !test_flow("wbs-flow-master-stereo") && !test_flow("wbs-rack-m466-2"));
        let g = Gates { test_mode: true, ..table(Profile::Full) };
        assert!(g.test_signal());
        assert!(!Gates { transmit: false, ..g }.test_signal(), "listen: no test signal with TEST MODE on");
        assert!(!table(Profile::Lab).test_signal(), "the table never turns TEST MODE on");
    }

    #[test]
    fn test_mode_holds_and_tells_the_watchers() {
        use std::sync::atomic::{AtomicU8, Ordering};
        let _g = serial();
        static SEEN: AtomicU8 = AtomicU8::new(0);
        on_change(|old, new| {
            if old.test_signal() != new.test_signal() {
                SEEN.store(if new.test_signal() { 2 } else { 1 }, Ordering::SeqCst);
            }
        });
        set_unsaved(Profile::Full);
        set_test_mode_unsaved(false);
        assert_eq!(refuse_test_signal().as_deref(), Some(TEST_MODE_OFF));
        assert_eq!(refuse_test_mode().as_deref(), Some(TEST_MODE_OFF));
        set_test_mode_unsaved(true);
        assert_eq!(SEEN.load(Ordering::SeqCst), 2, "on: the watchers start the test transmitters");
        assert!(refuse_test_signal().is_none() && test_mode());
        assert_eq!(summary()["test_mode"], true);
        set_test_mode_unsaved(false);
        assert_eq!(SEEN.load(Ordering::SeqCst), 1, "off: the watchers stop them");
        assert!(!gates().test_mode);
    }

    #[test]
    fn lab_needs_linux() {
        assert_eq!(allowed(Profile::Lab, false), (Profile::Full, Some(LAB_NEEDS_LINUX)));
        assert_eq!(allowed(Profile::Lab, true), (Profile::Lab, None));
        for p in [Profile::Listen, Profile::Local, Profile::Full] {
            assert_eq!(allowed(p, false), (p, None), "{p:?}");
        }
    }

    /// Off Linux, the live switch to `lab` gives `full`, and /api/profile tells why.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn lab_refused_off_linux() {
        let _g = serial();
        set_unsaved(Profile::Lab);
        assert_eq!(current(), Profile::Full);
        assert_eq!(json()["refused"], LAB_NEEDS_LINUX);
        assert_eq!(set(Profile::Lab), Err(LAB_NEEDS_LINUX.to_string()));
        set_unsaved(Profile::Full);
    }

    /// On Linux, `lab` is the lab, with nothing refused.
    #[cfg(target_os = "linux")]
    #[test]
    fn lab_runs_on_linux() {
        let _g = serial();
        set_unsaved(Profile::Lab);
        assert_eq!(current(), Profile::Lab);
        assert!(gates().docker_extras && json()["refused"].is_null());
        set_unsaved(Profile::Full);
    }

    #[test]
    fn restart_only_for_bind_or_receive() {
        assert!(!restart_needed(&table(Profile::Full), &table(Profile::Listen)));
        assert!(restart_needed(&table(Profile::Full), &table(Profile::Local)));
        assert!(!restart_needed(&table(Profile::Full), &table(Profile::Lab)));
    }
}
