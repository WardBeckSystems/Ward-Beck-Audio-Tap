// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The installers agree with the tables and lists that the Tap is built with.
//!
//! Why: wbs-common is in the submodule core/ and cannot read the installers, which are in this repository.

use std::collections::BTreeSet;
use wbs_common::guard::LOCAL_NETWORK_ACCESS_HOSTS;

/// The installers give local-network access to the same hosts as the guard answers, no more and no fewer.
#[test]
fn installers_name_the_same_hosts() {
    let wanted: BTreeSet<&str> = LOCAL_NETWORK_ACCESS_HOSTS.into_iter().collect();
    for (installer, text, start) in [
        ("linux/install.sh", include_str!("../../linux/install.sh"), "BROWSER_POLICY_JSON="),
        ("macos/install.sh", include_str!("../../macos/install.sh"), "SITES=("),
    ] {
        let line = text.lines().find(|line| line.trim_start().starts_with(start)).expect(installer);
        let given: BTreeSet<&str> = line.split("https://").skip(1).map(|rest| rest.split(['"', ' ', ')']).next().unwrap_or("")).collect();
        assert_eq!(given, wanted, "{installer}");
    }
}

/// The installer's firewall (linux/tap-profile.sh tap_firewall_rules) opens exactly `opened` for each profile.
#[cfg(unix)]
#[test]
fn the_installer_opens_what_the_binds_follow() {
    use wbs_common::profile::{opened, Profile};
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../linux/tap-profile.sh");
    for profile in Profile::ALL {
        for snmp in [true, false] {
            let output = std::process::Command::new("bash")
                .args(["-c", &format!(". '{script}' && tap_firewall_rules {} {snmp}", profile.name())])
                .env_remove("TAP_PORTS")
                .output()
                .expect("bash");
            assert!(output.status.success(), "{profile:?}: {}", String::from_utf8_lossy(&output.stderr));
            let got: Vec<String> = String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect();
            let want: Vec<String> = opened(profile, snmp).iter().map(|row| format!("{} {}", row.protocol, row.port)).collect();
            assert_eq!(got, want, "{profile:?} snmp={snmp}");
        }
    }
}
