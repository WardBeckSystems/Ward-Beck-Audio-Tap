// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multicast join of each listener of the Tap (Tap #9): it asks the `receive` gate of the install profile first.
//!
//! Why a separate file: the join is one job. The AoIP listener, the Discovery SAP (Session Announcement Protocol) listener, the network receivers and
//! the ANC (Ancillary data) receiver call it in place of `join_multicast_v4*`. In the profile `local`, no join gets to the network.

use socket2::{InterfaceIndexOrAddress, Socket};
use std::io;
use std::net::Ipv4Addr;

/// Gives the error of a refused join, or None when the profile lets the Tap listen.
/// Why: join_v4 and the tests use the same text.
pub fn refused() -> Option<io::Error> {
    if wbs_common::profile::receive() {
        None
    } else {
        let profile_name = wbs_common::profile::current().name();
        Some(io::Error::new(io::ErrorKind::Unsupported, format!("profile {profile_name}: no multicast")))
    }
}

/// Joins `group` on the interface `interface`: an interface index, or an interface address (`UNSPECIFIED` = the system
/// picks). Gives an error, and joins nothing, when the profile does not let the Tap listen (`local`).
///
/// Why: each multicast join of the Tap goes through this one gate. The callers already log a failed join and go on.
pub fn join_v4(socket: &Socket, group: &Ipv4Addr, interface: InterfaceIndexOrAddress) -> io::Result<()> {
    if let Some(refusal) = refused() {
        return Err(refusal);
    }
    match interface {
        InterfaceIndexOrAddress::Address(address) => socket.join_multicast_v4(group, &address),
        index => socket.join_multicast_v4_n(group, &index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use socket2::{Domain, Protocol, Type};
    use wbs_common::profile::{self, Profile};

    #[test]
    fn local_refuses_each_join() {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
        let group: Ipv4Addr = "239.255.255.255".parse().unwrap();
        profile::set_unsaved(Profile::Local);
        let refusal = join_v4(&socket, &group, InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED)).unwrap_err();
        assert_eq!(refusal.kind(), io::ErrorKind::Unsupported);
        assert_eq!(refusal.to_string(), "profile local: no multicast");
        assert!(join_v4(&socket, &group, InterfaceIndexOrAddress::Index(1)).is_err());
        profile::set_unsaved(Profile::Listen);
        assert!(refused().is_none(), "listen receives");
        profile::set_unsaved(Profile::Full);
        assert!(refused().is_none(), "full receives");
    }
}
