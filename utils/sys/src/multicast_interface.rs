// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network interface that a multicast output is set to: the IPv4 (Internet Protocol version 4) interfaces of this
//! machine, and the reading of the setting's text.
//!
//! Why (Ward-Beck-Audio-Tap#122): on a machine with separate audio and lighting networks the system's own choice can
//! put the lighting on the audio network. The setting is an interface name or its address; "" leaves the choice to the
//! system. A setting that no interface matches is an error, never the system's choice.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// How long a found interface is kept before the system is asked again (an address can change or go).
const LOOK_AGAIN: Duration = Duration::from_secs(2);

/// Gives [(name, address)] of the network interfaces that have an IPv4 address, the loopback with them.
#[cfg(unix)]
pub fn version_4_interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut found = Vec::new();
    // SAFETY: getifaddrs gives a linked list that is only read here, and freeifaddrs frees it once. The address is
    // read as sockaddr_in only when its family says AF_INET.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut entry = list;
        while !entry.is_null() {
            let address = (*entry).ifa_addr;
            if !address.is_null() && i32::from((*address).sa_family) == libc::AF_INET {
                let name = std::ffi::CStr::from_ptr((*entry).ifa_name).to_string_lossy().into_owned();
                let internet_address = (*(address as *const libc::sockaddr_in)).sin_addr.s_addr;
                found.push((name, Ipv4Addr::from(u32::from_be(internet_address))));
            }
            entry = (*entry).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

/// Gives [(name, address)] of the network interfaces that have an IPv4 address, the loopback with them.
#[cfg(windows)]
pub fn version_4_interfaces() -> Vec<(String, Ipv4Addr)> {
    let mut found: Vec<(String, Ipv4Addr)> = apkaudio_ptp::net::list_interfaces()
        .unwrap_or_default()
        .into_iter()
        .map(|(name, _, _, address)| (name, address))
        .collect();
    found.push(("loopback".into(), Ipv4Addr::LOCALHOST));
    found
}

/// Gives the text of an interface setting as it is kept: trimmed, and "" for "system".
pub fn interface_setting(text: &str) -> String {
    let text = text.trim();
    if text.eq_ignore_ascii_case("system") { String::new() } else { text.to_string() }
}

/// Reads the setting against `interfaces`: "" = None (the system picks), else the address of the interface with that
/// name, or that address itself. An error names what this machine has.
pub fn find_interface(text: &str, interfaces: &[(String, Ipv4Addr)]) -> Result<Option<Ipv4Addr>, String> {
    let text = interface_setting(text);
    if text.is_empty() {
        return Ok(None);
    }
    let address: Option<Ipv4Addr> = text.parse().ok();
    interfaces
        .iter()
        .find(|(name, own_address)| name.eq_ignore_ascii_case(&text) || address == Some(*own_address))
        .map(|(_, own_address)| Some(*own_address))
        .ok_or_else(|| {
            let listed: Vec<String> = interfaces.iter().map(|(name, own_address)| format!("{name} {own_address}")).collect();
            format!("interface: this machine has no IPv4 interface {text}; it has {}", listed.join(", "))
        })
}

/// The interface of one send thread: what `find_interface` gave, asked again each two seconds or for a new text.
#[derive(Default)]
pub struct ChosenInterface {
    text: String,
    found: Option<(Instant, Result<Option<Ipv4Addr>, String>)>,
}

impl ChosenInterface {
    /// Gives the address for `text` at time `now`. Why: the send threads ask 44 times a second.
    pub fn address(&mut self, text: &str, now: Instant) -> Result<Option<Ipv4Addr>, String> {
        match &self.found {
            Some((found_at, found)) if self.text == text && now.saturating_duration_since(*found_at) < LOOK_AGAIN => found.clone(),
            _ => {
                let found = if interface_setting(text).is_empty() { Ok(None) } else { find_interface(text, &version_4_interfaces()) };
                self.text = text.to_string();
                self.found = Some((now, found.clone()));
                found
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty is the system's choice; a name or an address finds its interface; anything else is an error.
    #[test]
    fn setting_finds_its_interface() {
        let lighting = Ipv4Addr::new(10, 2, 0, 5);
        let interfaces = [("enp1s0".to_string(), Ipv4Addr::new(10, 1, 0, 5)), ("enp2s0".to_string(), lighting)];
        assert_eq!(find_interface("", &interfaces), Ok(None));
        assert_eq!(find_interface(" SYSTEM ", &interfaces), Ok(None));
        assert_eq!(find_interface("enp2s0", &interfaces), Ok(Some(lighting)));
        assert_eq!(find_interface("10.2.0.5", &interfaces), Ok(Some(lighting)));
        for text in ["enp9s0", "10.9.0.5"] {
            let message = find_interface(text, &interfaces).unwrap_err();
            assert!(message.contains(text) && message.contains("enp2s0 10.2.0.5"), "{message}");
        }
    }

    /// This machine lists its loopback.
    #[test]
    fn the_loopback_is_listed() {
        assert!(version_4_interfaces().iter().any(|(_, address)| *address == Ipv4Addr::LOCALHOST));
    }
}
