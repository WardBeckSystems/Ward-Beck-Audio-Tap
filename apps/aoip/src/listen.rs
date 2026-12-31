// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multicast sockets and the receive threads of the SAP (Session Announcement Protocol), SIP and PTP (Precision Time Protocol, sockets mode) listeners.
//!
//! Why a separate file: to bind, join and receive is one job, apart from the parsers and the registry. lib.rs
//! starts `run_listener` for each listener.

use crate::registry::registry;
use crate::interface_address;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wbs_common::now_seconds;

/// An error of `open_socket`, as a Python exception (class, message, errno).
///
/// Why: `describe_error` gives the same texts as the Python port, with the setcap command for a permission error.
pub(crate) struct OpenError {
    kind: io::ErrorKind,
    message: String,
}

/// Makes the error from an I/O error. Why: `?` on the socket calls.
impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        OpenError { kind: error.kind(), message: error.to_string() }
    }
}

/// Gives the error text of a listener that cannot open UDP (User Datagram Protocol) `port`.
///
/// Why: the snapshot shows why a listener does not listen. A permission error gives the setcap command.
pub(crate) fn describe_error(error: &OpenError, port: u16) -> String {
    if error.kind == io::ErrorKind::PermissionDenied {
        let executable = std::env::current_exe()
            .ok()
            .and_then(|path| std::fs::canonicalize(&path).ok().or(Some(path)))
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        return format!(
            "bind UDP {port}: {}; needs CAP_NET_BIND_SERVICE (sudo setcap cap_net_bind_service=+ep {executable}) or run as root",
            error.message
        );
    }
    format!("UDP {port}: {}", error.message)
}

/// Reads an IPv4 address. Why: AOIP_IFACE and the groups.
fn parse_ip_version_4_address(text: &str) -> Result<Ipv4Addr, OpenError> {
    text.parse().map_err(|_| OpenError { kind: io::ErrorKind::InvalidInput, message: format!("{text} is not an IPv4 address") })
}

/// Binds UDP `port` and joins each multicast group. Gives (socket, joined interfaces, join errors).
///
/// Why: each listener needs a socket on its groups. Without AOIP_IFACE, the socket joins on each interface; when no
/// join works, it joins on INADDR_ANY.
pub(crate) fn open_socket(groups: &[&str], port: u16) -> Result<(UdpSocket, Vec<String>, Vec<String>), OpenError> {
    use socket2::{Domain, InterfaceIndexOrAddress, Protocol, SockAddr, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    wbs_sys::reuse_port(&socket);
    socket.bind(&SockAddr::from(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))))?;
    let interface = interface_address();
    let mut joined = Vec::new();
    let mut errors = Vec::new();
    if interface != "0.0.0.0" {
        let local = parse_ip_version_4_address(&interface)?;
        for group in groups {
            wbs_net::join_multicast_version_4(&socket, &parse_ip_version_4_address(group)?, InterfaceIndexOrAddress::Address(local))?;
        }
        joined.push(interface);
    } else {
        for (interface_index, name) in wbs_sys::interfaces() {
            let mut joined_any = false;
            for group in groups {
                // struct ip_mreqn {multiaddr, address, ifindex} (Linux).
                match wbs_net::join_multicast_version_4(&socket, &parse_ip_version_4_address(group)?, InterfaceIndexOrAddress::Index(interface_index)) {
                    Ok(()) => joined_any = true,
                    // a local only adapter (Wi-Fi) is left out on purpose: GET /api/ports tells it
                    Err(_) if wbs_net::is_local_only(interface_index) => {}
                    Err(error) => errors.push(format!("{name}: {error}")),
                }
            }
            if joined_any {
                joined.push(name);
            }
        }
        if joined.is_empty() {
            for group in groups {
                wbs_net::join_multicast_version_4(&socket, &parse_ip_version_4_address(group)?, InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED))?;
            }
            joined.push("INADDR_ANY".into());
        }
    }
    socket.set_read_timeout(Some(Duration::from_secs(1)))?;
    Ok((socket.into(), joined, errors))
}

#[derive(Clone, Copy)]
/// The kind of a listener: SAP, SIP or PTP on a port. Why: the receive loop gives each packet to its handler.
pub(crate) enum Kind {
    Sap,
    Sip,
    Ptp(u16),
}

/// Receives packets until the stop and gives each to the registry handler of `kind`.
///
/// Why: the body of each listener thread. A receive error waits 500 milliseconds, then the loop continues.
fn receive_loop(socket: UdpSocket, kind: Kind, stop: &AtomicBool) {
    let mut buffer = vec![0u8; 65535];
    // A live switch to the profile `local` (Tap #9) ends the loop within 1 s; the socket closes and leaves its groups.
    while !stop.load(Ordering::Relaxed) && wbs_common::profile::receive() {
        let (byte_count, address) = match socket.recv_from(&mut buffer) {
            Ok(registry_guard) => registry_guard,
            Err(error) if wbs_sys::is_timeout(&error) => continue,
            Err(_) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        let address_text = address.ip().to_string();
        let data = &buffer[..byte_count];
        let now = now_seconds();
        let mut registry_guard = registry();
        match kind {
            Kind::Sap => {
                registry_guard.sap.packets += 1;
                registry_guard.handle_sap(data, &address_text, now);
            }
            Kind::Sip => {
                registry_guard.sip.packets += 1;
                registry_guard.handle_sip(data, &address_text, now);
            }
            Kind::Ptp(_) => {
                registry_guard.ptp.packets += 1;
                registry_guard.handle_ptp(data, &address_text, now);
            }
        }
    }
}

/// Opens the socket of a listener, writes its state into the registry, then runs the receive loop.
///
/// Why: `start` runs one per listener, each in its own thread. A failure to open writes the error and ends.
pub(crate) fn run_listener(groups: Vec<&'static str>, port: u16, kind: Kind, stop: Arc<AtomicBool>) {
    let (socket, joined, join_errors) = match open_socket(&groups, port) {
        Ok(opened) => opened,
        Err(error) => {
            let mut registry_guard = registry();
            let message = describe_error(&error, port);
            match kind {
                Kind::Ptp(ptp_port) => {
                    registry_guard.ptp_errors.insert(ptp_port, message);
                    let joined = registry_guard.ptp_errors.values().cloned().collect::<Vec<_>>().join("; ");
                    registry_guard.ptp.error = Some(joined);
                }
                Kind::Sap => {
                    registry_guard.sap.listening = false;
                    registry_guard.sap.error = Some(message);
                }
                Kind::Sip => {
                    registry_guard.sip.listening = false;
                    registry_guard.sip.error = Some(message);
                }
            }
            return;
        }
    };
    {
        let mut registry_guard = registry();
        let registry_guard = &mut *registry_guard;
        let listener_state = match kind {
            Kind::Sap => &mut registry_guard.sap,
            Kind::Sip => &mut registry_guard.sip,
            Kind::Ptp(_) => &mut registry_guard.ptp,
        };
        listener_state.listening = true;
        for interface_name in joined {
            if !listener_state.joined_interfaces.contains(&interface_name) {
                listener_state.joined_interfaces.push(interface_name);
            }
        }
        listener_state.join_errors.extend(join_errors.into_iter().take(20));
        if let Kind::Ptp(ptp_port) = kind {
            registry_guard.ptp_bound.insert(ptp_port);
        }
    }
    receive_loop(socket, kind, &stop);
    if !wbs_common::profile::receive() {
        let mut registry_guard = registry();
        match kind {
            Kind::Sap => registry_guard.sap.listening = false,
            Kind::Sip => registry_guard.sip.listening = false,
            Kind::Ptp(ptp_port) => {
                registry_guard.ptp_bound.remove(&ptp_port);
            }
        }
    }
}
