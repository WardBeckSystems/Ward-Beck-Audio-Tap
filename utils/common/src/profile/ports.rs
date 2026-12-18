// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ports of each profile (Tap #83): linux/tap-ports.tsv, the one table of the firewall rules and of the binds.
//!
//! Why: in the Full node profile the control ports (Ember+ 9000, NMOS 9012-9014, ST 2138 9015, RPC 9016, OSC 9017)
//! listened on every interface while the installer's firewall opened only RTSP. Now a profile opens a row in the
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
    /// the announce gate, when SNMP is installed
    Snmp,
    /// the Docker extras: lab
    Lab,
}

/// One row of the table. Why: the firewall and the binds read the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortRow {
    pub tier: Tier,
    /// udp, tcp, or rtp (UDP to 224.0.0.0/4)
    pub proto: &'static str,
    /// a port, or first-last
    pub port: &'static str,
    /// a socket of the Tap itself (else a container of the lab)
    pub tap: bool,
    /// the name a module gives to `bind_ip` ("-" for a container)
    pub service: &'static str,
    pub what: &'static str,
}

/// Gives the rows of the table, read one time. A line that is not a row panics (the tests read the same file).
/// Why: the firewall test, the binds and the docs read them.
pub fn rows() -> &'static [PortRow] {
    static R: OnceLock<Vec<PortRow>> = OnceLock::new();
    R.get_or_init(|| parse(PORTS_TSV).unwrap_or_else(|e| panic!("linux/tap-ports.tsv: {e}")))
}

/// Reads the rows of the TSV: blank lines and # comments pass; each row has 6 fields (the last may have spaces).
/// Why: rows() and the test of a bad row.
pub fn parse(text: &'static str) -> Result<Vec<PortRow>, String> {
    let mut v = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let mut rest = line.trim();
        if rest.is_empty() || rest.starts_with('#') {
            continue;
        }
        let at = |what: &str| format!("line {}: {what}", n + 1);
        let mut f = [""; 5];
        for x in f.iter_mut() {
            *x = field(&mut rest).ok_or_else(|| at("fewer than 6 fields"))?;
        }
        let [tier, proto, port, owner, service] = f;
        let tier = match tier {
            "listen" => Tier::Listen,
            "full" => Tier::Full,
            "snmp" => Tier::Snmp,
            "lab" => Tier::Lab,
            t => return Err(at(&format!("tier {t:?} is none of listen full snmp lab"))),
        };
        if !matches!(proto, "udp" | "tcp" | "rtp") {
            return Err(at(&format!("proto {proto:?} is none of udp tcp rtp")));
        }
        let tap = match owner {
            "tap" => true,
            "docker" => false,
            o => return Err(at(&format!("owner {o:?} is none of tap docker"))),
        };
        let what = rest.trim();
        if what.is_empty() {
            return Err(at("no description"));
        }
        v.push(PortRow { tier, proto, port, tap, service, what });
    }
    Ok(v)
}

/// Takes the next word off `rest`. Why: parse reads five words, then the description with its spaces.
fn field(rest: &mut &'static str) -> Option<&'static str> {
    let s = rest.trim_start();
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    *rest = &s[end..];
    (end > 0).then(|| &s[..end])
}

/// Tells if gates open a row of this tier: listen = receive, full and snmp = announce, lab = the Docker extras; the
/// loopback-only profile opens nothing. Why: the one rule of the firewall and of the binds.
pub fn tier_open(tier: Tier, g: &Gates, snmp: bool) -> bool {
    !g.loopback_only
        && match tier {
            Tier::Listen => g.receive,
            Tier::Full => g.announce,
            Tier::Snmp => g.announce && snmp,
            Tier::Lab => g.docker_extras,
        }
}

/// Gives the rows that the firewall opens for profile `p` (`snmp`: SNMP installed). Why: the tests compare
/// linux/tap-profile.sh with it, and the docs list it.
pub fn opened(p: Profile, snmp: bool) -> Vec<&'static PortRow> {
    let g = super::table(p);
    rows().iter().filter(|r| tier_open(r.tier, &g, snmp)).collect()
}

/// The rule of `lan`: the service has a row of the Tap, the profile opens it, and (for a full or snmp row) the
/// module announces (`announce`: the announce gate, the dry run and the module's escape). An unknown service: false.
/// Why: the tests check the rule for each profile.
pub fn lan_rule(service: &str, g: &Gates, announce: bool) -> bool {
    rows().iter().filter(|r| r.tap && r.service == service).any(|r| {
        let g = Gates { announce, ..*g };
        tier_open(r.tier, &g, true)
    })
}

/// Tells if the service serves every interface now: the current profile opens its row and the module announces
/// (`escape`, e.g. WBS_IS12_LIVE=1, announces anyway; a dry run does not). The loopback-only profile: never.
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

    /// The control ports of the Tap and the service each module asks for (the issue's list, and SNMP).
    const CONTROL: [(&str, &str, &str); 10] = [
        ("ember", "tcp", "9000"),
        ("rtsp-aes67", "tcp", "9010"),
        ("rtsp-discovery", "tcp", "9011"),
        ("nmos-node", "tcp", "9012"),
        ("nmos-is07", "tcp", "9013"),
        ("nmos-is12", "tcp", "9014"),
        ("st2138", "tcp", "9015"),
        ("rpc", "tcp", "9016"),
        ("osc", "udp", "9017"),
        ("snmp", "udp", "161"),
    ];

    #[test]
    fn the_table_reads() {
        assert!(rows().len() >= 20);
        for (s, proto, port) in CONTROL {
            assert!(rows().iter().any(|r| r.tap && r.service == s && r.proto == proto && r.port == port), "{s} {proto} {port}");
        }
        assert!(parse("full tcp 1 tap x\n").is_err(), "no description");
        assert!(parse("loud tcp 1 tap x what\n").is_err(), "bad tier");
        assert_eq!(parse("full tcp 1 tap x the what\n").unwrap()[0].what, "the what");
    }

    #[test]
    fn local_opens_nothing_listen_no_tcp() {
        assert!(opened(Profile::Local, true).is_empty());
        assert!(opened(Profile::Listen, true).iter().all(|r| r.proto != "tcp"));
        assert!(opened(Profile::Full, false).iter().all(|r| r.service != "snmp"));
        assert!(opened(Profile::Full, true).iter().any(|r| r.service == "snmp"));
        assert!(opened(Profile::Full, true).iter().all(|r| r.tap), "full opens no container port");
    }

    /// Tap #83, done when: for each profile, what binds every interface equals what the firewall opens.
    #[test]
    fn each_control_port_binds_what_its_profile_opens() {
        for p in Profile::ALL {
            let g = table(p);
            let open: BTreeSet<&str> = opened(p, true).iter().filter(|r| r.tap).map(|r| r.service).collect();
            let lan: BTreeSet<&str> = rows().iter().filter(|r| r.tap && lan_rule(r.service, &g, g.announce)).map(|r| r.service).collect();
            assert_eq!(lan, open, "{p:?}");
            for (s, _, _) in CONTROL {
                let want = matches!(p, Profile::Full | Profile::Lab);
                assert_eq!(lan_rule(s, &g, g.announce), want, "{p:?} {s}");
            }
        }
        // a dry run (announce off) keeps a full Tap's control ports on 127.0.0.1; local with announce forced: still
        let full = table(Profile::Full);
        assert!(!lan_rule("ember", &full, false));
        assert!(!lan_rule("ember", &table(Profile::Local), true));
        assert!(!lan_rule("no-such-service", &full, true));
    }

    /// The installer's firewall (linux/tap-profile.sh tap_fw_rules) opens exactly `opened` for each profile.
    #[cfg(unix)]
    #[test]
    fn the_installer_opens_what_the_binds_follow() {
        let sh = concat!(env!("CARGO_MANIFEST_DIR"), "/../../linux/tap-profile.sh");
        for p in Profile::ALL {
            for snmp in [true, false] {
                let out = std::process::Command::new("bash")
                    .args(["-c", &format!(". '{sh}' && tap_fw_rules {} {snmp}", p.name())])
                    .output()
                    .expect("bash");
                assert!(out.status.success(), "{p:?}: {}", String::from_utf8_lossy(&out.stderr));
                let got: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect();
                let want: Vec<String> = opened(p, snmp).iter().map(|r| format!("{} {}", r.proto, r.port)).collect();
                assert_eq!(got, want, "{p:?} snmp={snmp}");
            }
        }
    }

    #[test]
    fn bind_ip_follows_the_live_profile() {
        let _g = crate::profile::serial();
        let before = crate::profile::current();
        let dry = crate::dry_run();
        for p in Profile::ALL {
            crate::profile::set_unsaved(p);
            let lan = matches!(p, Profile::Full | Profile::Lab) && !dry;
            for (s, _, _) in CONTROL {
                let want = if lan { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST };
                assert_eq!(bind_ip(s, None), want, "{p:?} {s}");
            }
        }
        crate::profile::set_unsaved(before);
    }
}
