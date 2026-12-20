// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The host's mDNS name and its short name.
//!
//! Why a separate file: the host name is not SDP (Session Description Protocol), SAP (Session Announcement Protocol)
//! or RTSP (Real Time Streaming Protocol). lib.rs re-exports these functions; the mDNS
//! announcements (Discovery, NMOS (Networked Media Open Specifications) nodes, Distribution) and the session ids of wrapped streams use them.

/// Gives this host's mDNS name, for example "studio-pc.local.".
///
/// The name is the first label of the host name. Each character that is not a letter or a digit becomes a dash.
/// The name is "ward-beck-tap.local." when the host name is empty.
///
/// Why: each mDNS service that the Tap announces needs a host name that is legal in DNS (Domain Name System).
pub fn mdns_host() -> String {
    let raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let label: String = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() { character } else { '-' })
        .collect();
    let label = label.trim_matches('-');
    format!("{}.local.", if label.is_empty() { "ward-beck-tap" } else { label })
}

/// Gives the host's name without ".local.".
///
/// Why: the session ids of wrapped streams are hashed from this name, and the faces show it.
pub fn host_name() -> String {
    mdns_host().trim_end_matches(".local.").to_string()
}
