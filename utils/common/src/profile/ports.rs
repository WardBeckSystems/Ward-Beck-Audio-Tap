// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ports of each profile (Tap #83): linux/tap-ports.tsv, the one table of the firewall rules and of the binds.
//!
//! Why: in the Full node profile the control ports (Ember+ 9000, NMOS (Networked Media Open Specifications) 9012-9014,
//! ST 2138 9015, RPC (Remote Procedure Call) 9016, OSC (Open Sound Control) 9017)
//! listened on every interface while the installer's firewall opened only RTSP (Real Time Streaming Protocol). Now a profile opens a row in the
//! firewall (linux/tap-profile.sh reads the same file), and a control port binds every interface only in a profile
//! that opens its row; else it binds 127.0.0.1. Each module asks `bind_ip("<service>", escape)`.

use super::{announce_with, gates, Gates, Profile};
use std::net::Ipv4Addr;
use std::sync::OnceLock;

/// The table, built into the Tap. Why: the installer and the Tap read the same rows.
pub const PORTS_TSV: &str = include_str!("../../../../linux/tap-ports.tsv");

/// The least profile that opens a row. Why: the profiles nest (local < listen < full < lab).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    /// the receive gate: listen, full, lab
    Listen,
    /// the announce gate: full, lab
    Full,
    /// the announce gate, when SNMP (Simple Network Management Protocol) is installed
    Snmp,
    /// the Docker extras: lab
    Lab,
    /// listed, and opened in the firewall by no profile
    Never,
    /// opened by no profile now, and still closed on a change and by the uninstaller
    Retired,
}

/// One row of the table. Why: the firewall and the binds read the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortRow {
    pub tier: Tier,
    /// udp, tcp, or rtp (UDP (User Datagram Protocol) to 224.0.0.0/4)
    pub protocol: &'static str,
    /// a port, or first-last
    pub port: &'static str,
    /// a socket of the Tap itself (else a container of the lab)
    pub tap: bool,
    /// the name a module gives to `bind_ip`, or the name of the container's application
    pub service: &'static str,
    /// the address that the socket takes (the legend of the table: profile, loopback, wbs-bind, group, host, asked, every)
    pub bind: &'static str,
    /// who may call (the legend of the table)
    pub callers: &'static str,
    pub what: &'static str,
}

/// Gives the rows of the table, read one time. A line that is not a row panics (the tests read the same file).
/// Why: the firewall test, the binds and the documentation read them.
pub fn rows() -> &'static [PortRow] {
    static ROWS: OnceLock<Vec<PortRow>> = OnceLock::new();
    ROWS.get_or_init(|| parse(PORTS_TSV).unwrap_or_else(|reason| panic!("linux/tap-ports.tsv: {reason}")))
}

/// The words before the description of a row (tier, protocol, port, owner, service, bind, callers). Why: the
/// description is the rest of the line.
const WORD_COLUMNS: usize = 7;

/// The values of the bind and callers columns. Why: a value with a typing error must not pass.
const BINDS: [&str; 7] = ["profile", "loopback", "wbs-bind", "group", "host", "asked", "every"];
const CALLERS: [&str; 8] = ["any", "control", "token", "secret", "community", "session", "application", "unfiltered"];

/// Reads the rows of the TSV (tab-separated values): blank lines and # comments pass; each row has WORD_COLUMNS words and
/// then its description, which may have spaces.
/// Why: rows() and the test of a bad row.
pub fn parse(text: &'static str) -> Result<Vec<PortRow>, String> {
    let mut parsed = Vec::new();
    for (line_index, line) in text.lines().enumerate() {
        let mut rest = line.trim();
        if rest.is_empty() || rest.starts_with('#') {
            continue;
        }
        let at = |what: &str| format!("line {}: {what}", line_index + 1);
        let mut fields = [""; WORD_COLUMNS];
        for slot in fields.iter_mut() {
            *slot = field(&mut rest).ok_or_else(|| at("fewer than 8 fields"))?;
        }
        let [tier, protocol, port, owner, service, bind, callers] = fields;
        let tier = match tier {
            "listen" => Tier::Listen,
            "full" => Tier::Full,
            "snmp" => Tier::Snmp,
            "lab" => Tier::Lab,
            "never" => Tier::Never,
            "retired" => Tier::Retired,
            other => return Err(at(&format!("tier {other:?} is none of listen full snmp lab never retired"))),
        };
        if !matches!(protocol, "udp" | "tcp" | "rtp") {
            return Err(at(&format!("proto {protocol:?} is none of udp tcp rtp")));
        }
        let tap = match owner {
            "tap" => true,
            "docker" => false,
            other => return Err(at(&format!("owner {other:?} is none of tap docker"))),
        };
        if !BINDS.contains(&bind) {
            return Err(at(&format!("bind {bind:?} is none of {}", BINDS.join(" "))));
        }
        if !CALLERS.contains(&callers) {
            return Err(at(&format!("callers {callers:?} is none of {}", CALLERS.join(" "))));
        }
        if tap && matches!(tier, Tier::Full | Tier::Snmp) && bind != "profile" {
            return Err(at("a full or snmp row of the Tap binds by the profile"));
        }
        let what = rest.trim();
        if what.is_empty() {
            return Err(at("no description"));
        }
        parsed.push(PortRow { tier, protocol, port, tap, service, bind, callers, what });
    }
    Ok(parsed)
}

/// Takes the next word off `rest`. Why: parse reads the words, then the description with its spaces.
fn field(rest: &mut &'static str) -> Option<&'static str> {
    let trimmed = rest.trim_start();
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    *rest = &trimmed[end..];
    (end > 0).then(|| &trimmed[..end])
}

/// Tells if gates open a row of this tier: listen = receive, full and snmp = announce, lab = the Docker extras; the
/// loopback-only profile opens nothing. Why: the one rule of the firewall and of the binds.
pub fn tier_open(tier: Tier, gates: &Gates, snmp: bool) -> bool {
    !gates.loopback_only
        && match tier {
            Tier::Listen => gates.receive,
            Tier::Full => gates.announce,
            Tier::Snmp => gates.announce && snmp,
            Tier::Lab => gates.docker_extras,
            Tier::Never | Tier::Retired => false,
        }
}

/// Gives the rows that the firewall opens for `profile` (`snmp`: SNMP installed). Why: the tests compare
/// linux/tap-profile.sh with it, and the documentation lists it.
pub fn opened(profile: Profile, snmp: bool) -> Vec<&'static PortRow> {
    let profile_gates = super::table(profile);
    rows().iter().filter(|row| tier_open(row.tier, &profile_gates, snmp)).collect()
}

/// The rule of `lan`: the service has a row of the Tap, the profile opens it, and (for a full or snmp row) the
/// module announces (`announce`: the announce gate, the dry run and the module's escape). An unknown service: false.
/// Why: the tests check the rule for each profile.
pub fn lan_rule(service: &str, gates: &Gates, announce: bool) -> bool {
    rows().iter().filter(|row| row.tap && row.service == service).any(|row| {
        let announced_gates = Gates { announce, ..*gates };
        tier_open(row.tier, &announced_gates, true)
    })
}

/// Tells if the service serves every interface now: the current profile opens its row and the module announces
/// (`escape`, for example WBS_IS12_LIVE=1, announces anyway; a dry run does not). The loopback-only profile: never.
/// Why: each control port binds from it, so that what binds 0.0.0.0 is what the firewall opens.
pub fn lan(service: &str, escape: Option<&str>) -> bool {
    lan_rule(service, &gates(), announce_with(escape))
}

/// Gives the address that the service binds: 0.0.0.0 when `lan`, else 127.0.0.1. Why: the modules' binds.
pub fn bind_ip(service: &str, escape: Option<&str>) -> Ipv4Addr {
    if lan(service, escape) {
        Ipv4Addr::UNSPECIFIED
    } else {
        Ipv4Addr::LOCALHOST
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::table;
    use std::collections::BTreeSet;

    /// Gives the control ports of the Tap (service, protocol, port): its rows of the full and snmp tiers. Why: the tests
    /// below hold for every one, MOS (Media Object Server) too, and a new row is in them without a second list.
    fn control() -> Vec<(&'static str, &'static str, &'static str)> {
        rows().iter().filter(|row| row.tap && matches!(row.tier, Tier::Full | Tier::Snmp)).map(|row| (row.service, row.protocol, row.port)).collect()
    }

    #[test]
    fn the_table_reads() {
        assert!(rows().len() >= 20);
        let services: BTreeSet<&str> = control().iter().map(|(service, _, _)| *service).collect();
        for service in ["ember", "rtsp-aes67", "rtsp-discovery", "nmos-node", "nmos-is07", "nmos-is12", "st2138", "rpc", "osc", "aes70", "mos", "snmp"] {
            assert!(services.contains(service), "{service} has no full or snmp row");
        }
        assert_eq!(parse("never udp any tap x asked unfiltered what\n").unwrap()[0].tier, Tier::Never);
        for profile in Profile::ALL {
            assert!(opened(profile, true).iter().all(|row| !matches!(row.tier, Tier::Never | Tier::Retired)), "{profile:?}");
        }
        assert!(parse("full tcp 1 tap x profile control\n").is_err(), "no description");
        assert!(parse("loud tcp 1 tap x profile control what\n").is_err(), "bad tier");
        assert!(parse("full tcp 1 tap x all control what\n").is_err(), "bad bind");
        assert!(parse("full tcp 1 tap x profile everyone what\n").is_err(), "bad callers");
        assert!(parse("full tcp 1 tap x every control what\n").is_err(), "a full row binds by the profile");
        assert_eq!(parse("full tcp 1 tap x profile control the what\n").unwrap()[0].what, "the what");
    }

    /// A row that says `loopback` is opened by no profile and binds 127.0.0.1 in each.
    #[test]
    fn a_loopback_row_is_never_opened() {
        for row in rows().iter().filter(|row| row.bind == "loopback") {
            assert!(Profile::ALL.iter().all(|profile| !opened(*profile, true).contains(&row)), "{}", row.service);
        }
    }

    #[test]
    fn local_opens_nothing_listen_no_tcp() {
        assert!(opened(Profile::Local, true).is_empty());
        assert!(opened(Profile::Listen, true).iter().all(|row| row.protocol != "tcp"));
        assert!(opened(Profile::Full, false).iter().all(|row| row.service != "snmp"));
        assert!(opened(Profile::Full, true).iter().any(|row| row.service == "snmp"));
        assert!(opened(Profile::Full, true).iter().all(|row| row.tap), "full opens no container port");
    }

    /// Tap #83, done when: for each profile, what binds every interface equals what the firewall opens.
    #[test]
    fn each_control_port_binds_what_its_profile_opens() {
        for profile in Profile::ALL {
            let profile_gates = table(profile);
            let open: BTreeSet<&str> = opened(profile, true).iter().filter(|row| row.tap).map(|row| row.service).collect();
            let lan: BTreeSet<&str> = rows().iter().filter(|row| row.tap && lan_rule(row.service, &profile_gates, profile_gates.announce)).map(|row| row.service).collect();
            assert_eq!(lan, open, "{profile:?}");
            for (service, _, _) in control() {
                let want = matches!(profile, Profile::Full | Profile::Lab);
                assert_eq!(lan_rule(service, &profile_gates, profile_gates.announce), want, "{profile:?} {service}");
            }
        }
        // a dry run (announce off) keeps a full Tap's control ports on 127.0.0.1; local with announce forced: still
        let full = table(Profile::Full);
        assert!(!lan_rule("ember", &full, false));
        assert!(!lan_rule("ember", &table(Profile::Local), true));
        assert!(!lan_rule("no-such-service", &full, true));
    }

    /// The installer's firewall (linux/tap-profile.sh tap_firewall_rules) opens exactly `opened` for each profile.
    #[cfg(unix)]
    #[test]
    fn the_installer_opens_what_the_binds_follow() {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../linux/tap-profile.sh");
        for profile in Profile::ALL {
            for snmp in [true, false] {
                let out = std::process::Command::new("bash")
                    .args(["-c", &format!(". '{script}' && tap_firewall_rules {} {snmp}", profile.name())])
                    .output()
                    .expect("bash");
                assert!(out.status.success(), "{profile:?}: {}", String::from_utf8_lossy(&out.stderr));
                let got: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect();
                let want: Vec<String> = opened(profile, snmp).iter().map(|row| format!("{} {}", row.protocol, row.port)).collect();
                assert_eq!(got, want, "{profile:?} snmp={snmp}");
            }
        }
    }

    /// Security audit M1: with nothing asked for, no control port binds every interface.
    #[test]
    fn the_default_profile_keeps_the_control_ports_on_this_machine() {
        let (profile, _) = crate::profile::resolve(None, None, None);
        let default_gates = table(profile);
        for (service, _, _) in control() {
            assert!(!lan_rule(service, &default_gates, default_gates.announce), "{service}");
        }
        assert!(opened(profile, true).iter().all(|row| row.protocol != "tcp"), "the firewall opens no TCP port");
    }

    #[test]
    fn bind_ip_follows_the_live_profile() {
        let _serial = crate::profile::serial();
        let before = crate::profile::current();
        let dry = crate::dry_run();
        for profile in Profile::ALL {
            crate::profile::set_unsaved(profile);
            let lan = matches!(profile, Profile::Full | Profile::Lab) && !dry;
            for (service, _, _) in control() {
                let want = if lan { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
                assert_eq!(bind_ip(service, None), want, "{profile:?} {service}");
            }
        }
        crate::profile::set_unsaved(before);
    }
}
