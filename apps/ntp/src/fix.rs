// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The runtime prompts for NTP: the commands that make the NRC the primary and that set the poll interval.
//!
//! Why a separate file: these prompts are one job. A change of the NTP servers needs sudo, so the Tap does not do it.
//! The Tap shows the commands and the user runs them ("UI runtime prompts"). `status()` in lib.rs puts one prompt in
//! the `fix` field.

use serde_json::{json, Value};

use crate::nrc::NRC_SERVERS;

/// The poll interval that the Tap wants from timesyncd, in seconds.
///
/// Why: the NTP log gets one receipt for each poll. A poll each 45 s keeps the log current.
pub const POLL_WANT_S: f64 = 45.0;

/// Gives the runtime prompt that makes timesyncd poll each 45 s. The user runs it, because it needs sudo.
///
/// Why: when the clock is steady, timesyncd polls less often (up to `max_now`). Then the NTP log gets few lines.
pub fn poll_fix(max_now: &str) -> Value {
    let want = POLL_WANT_S as u64;
    json!({
        "title": format!("Poll the NTP server every {want} s"),
        "why": format!("timesyncd backs off to {max_now} between polls once the clock is steady, so the NTP log only gets a line that often. \
                        Capping the poll interval at {want} s needs your password, so run this in a terminal."),
        "options": [{"label": "Permanently", "note": "saved as /etc/systemd/timesyncd.conf.d/poll.conf",
            "command": format!("sudo mkdir -p /etc/systemd/timesyncd.conf.d && printf '[Time]\\nPollIntervalMinSec=32\\nPollIntervalMaxSec={want}\\n' | sudo tee /etc/systemd/timesyncd.conf.d/poll.conf && sudo systemctl restart systemd-timesyncd")}],
    })
}

/// Gives the runtime prompt that sets the NRC as the NTP primary, for chrony or for timesyncd. The user runs it,
/// because it needs sudo.
///
/// Why: Canada's official time comes from the NRC. The clock must follow the NRC; the other servers are only
/// standbys. `iface` is the interface for the timesyncd "this session only" option.
pub fn nrc_fix(daemon: &str, iface: Option<&str>) -> Value {
    let servers = NRC_SERVERS.join(" ");
    let mut options = Vec::new();
    if daemon == "chrony" {
        // "prefer": chrony follows the NRC when the NRC answers. The other servers are only standbys.
        options.push(json!({"label": "This session only", "note": "until chrony restarts",
            "command": NRC_SERVERS.iter().map(|s| format!("sudo chronyc add server {s} iburst prefer")).collect::<Vec<_>>().join(" && ")}));
        options.push(json!({"label": "Permanently", "note": "saved as /etc/chrony/sources.d/nrc.sources (NRC preferred)",
            "command": format!("printf 'server %s iburst prefer\\n' {servers} | sudo tee /etc/chrony/sources.d/nrc.sources && sudo systemctl restart chrony")}));
    } else {
        if let Some(i) = iface {
            options.push(json!({"label": "This session only", "note": format!("link servers on {i}, gone at the next reboot"),
                "command": format!("sudo timedatectl ntp-servers {i} {servers}")}));
        }
        options.push(json!({"label": "Permanently", "note": "saved as /etc/systemd/timesyncd.conf.d/nrc.conf",
            "command": format!("sudo mkdir -p /etc/systemd/timesyncd.conf.d && printf '[Time]\\nNTP={servers}\\n' | sudo tee /etc/systemd/timesyncd.conf.d/nrc.conf && sudo systemctl restart systemd-timesyncd")}));
    }
    json!({
        "title": "Make the NRC the primary",
        "why": format!("Canada's official time comes from the National Research Council ({}): the clock should follow it, \
                        the other servers only stand in. Changing the NTP servers needs your password, so run one of these in a terminal.", NRC_SERVERS.join(", ")),
        "options": options,
    })
}
