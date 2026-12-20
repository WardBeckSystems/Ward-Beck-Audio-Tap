// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network helpers of the MXL (Media eXchange Layer) engine, the AES67 transmitters and the AoIP listener (crate wbs-net): the address
//! of this host and the RFC 7273 reference clock line of an SDP (Session Description Protocol).
//!
//! Why: these applications must not depend on each other. They share these helpers through this crate.
//!
//! - join.rs: the multicast join, behind the `receive` gate of the install profile.

mod join;
pub use join::{join_v4, refused};

use std::net::Ipv4Addr;
use std::sync::OnceLock;

/// Gives the primary IPv4 of this host (WBS_MXL_IP changes it), else 127.0.0.1.
/// Why: the SDPs and the multicast groups use the address of the host.
pub fn wbs_host_ip_lookup() -> String {
    if let Ok(configured) = std::env::var("WBS_MXL_IP") {
        let trimmed = configured.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("10.255.255.255:1")?; // A UDP (User Datagram Protocol) connect sends no packets.
            socket.local_addr()
        })
        .map(|address| address.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string())
}

/// Gives the host IPv4, found one time (Python: WBS_HOST_IP at import). Why: the address stays the same while the Tap runs.
pub fn wbs_host_ip() -> &'static str {
    static IP: OnceLock<String> = OnceLock::new();
    IP.get_or_init(wbs_host_ip_lookup)
}

/// Gives the IPv4 address of this host as an Ipv4Addr (loopback when there is none). Why: the group calculations.
pub fn host_v4() -> Ipv4Addr {
    wbs_host_ip().parse().unwrap_or(Ipv4Addr::LOCALHOST)
}

/// Gives the RFC 7273 reference clock: the PTP (Precision Time Protocol) leader (grandmaster identity and domain) when the listener hears one,
/// else "traceable". Why: each SDP of the Tap has an a=ts-refclk line.
pub fn refclk(leader: Option<(String, i64)>) -> String {
    match leader {
        Some((grandmaster, domain)) => format!("ptp=IEEE1588-2008:{}:{domain}", grandmaster.to_uppercase().replace(':', "-")),
        None => "ptp=IEEE1588-2008:traceable".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_clock_names_the_leader() {
        assert_eq!(refclk(Some(("00:07:f5:ff:fe:42:06:a2".into(), 44))), "ptp=IEEE1588-2008:00-07-F5-FF-FE-42-06-A2:44");
        assert_eq!(refclk(None), "ptp=IEEE1588-2008:traceable");
    }
}
