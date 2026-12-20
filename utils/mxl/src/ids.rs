// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Ward-Beck Test Signal UUIDs, made from the host's IPv4 address.
//!
//! Why a separate file: the ids are not part of the ring format. lib.rs re-exports them. Users: the generators and
//! the MXL application, when they name the Test Signals domain and its flows.

use super::*;

pub use wbs_net::{wbs_host_ip, wbs_host_ip_lookup};

/// Makes a Ward-Beck Test Signal UUID: "25030", then each IPv4 octet as 3 digits with zeros in front, then the
/// instance number with zeros in front (32 digits in total). An address that is not IPv4 gives 127.0.0.1.
///
/// Example: 192.168.1.50, instance 1 -> 25030192-1680-0105-0000-000000000001
///
/// Why: each Tap gives its test signals ids that are different from those of each other Tap on the network.
pub fn wbs_uuid(instance: u64, ip: &str) -> String {
    let mut octets: Vec<&str> = ip.split('.').collect();
    let ok = octets.len() == 4
        && octets.iter().all(|o| !o.is_empty() && o.chars().all(|c| c.is_ascii_digit()) && o.parse::<u64>().map(|v| v <= 255).unwrap_or(false));
    if !ok {
        octets = vec!["127", "0", "0", "1"];
    }
    let ip_digits: String = octets.iter().map(|o| format!("{:03}", o.parse::<u64>().unwrap_or(0))).collect();
    let tail_len = 32 - WBS_UUID_PREFIX.len() - ip_digits.len();
    let inst = format!("{:0w$}", instance, w = tail_len);
    let inst = &inst[inst.len() - tail_len..];
    let d = format!("{}{}{}", WBS_UUID_PREFIX, ip_digits, inst);
    format!("{}-{}-{}-{}-{}", &d[0..8], &d[8..12], &d[12..16], &d[16..20], &d[20..32])
}

/// Gives the UUID of the Test Signals domain (instance 0). Why: the domain folder and the API name the domain with it.
pub fn wbs_test_signals_domain_id() -> String {
    wbs_uuid(0, wbs_host_ip())
}
