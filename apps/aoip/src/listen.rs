// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multicast sockets and the receive threads of the SAP, SIP and PTP (sockets mode) listeners.
//!
//! Why a separate file: to bind, join and receive is one job, apart from the parsers and the registry. lib.rs
//! starts `run_listener` for each listener.

use crate::registry::registry;
use crate::{interface_address, py};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wbs_common::now_f64;

/// An error of `open_socket`, as a Python exception (class, message, errno).
///
/// Why: `describe_error` gives the same texts as the Python port, with the setcap command for a permission error.
pub(crate) struct OpenErr {
    class: &'static str,
    msg: String,
    errno: Option<i32>,
}

/// Makes the error from an I/O error. Why: `?` on the socket calls.
impl From<io::Error> for OpenErr {
    fn from(e: io::Error) -> Self {
        OpenErr { class: py::exception_class(&e), msg: py::os_error(&e), errno: e.raw_os_error() }
    }
}

/// Gives the error text of a listener that cannot open UDP `port`.
///
/// Why: the snapshot shows why a listener does not listen. A permission error gives the setcap command.
pub(crate) fn describe_error(e: &OpenErr, port: u16) -> String {
    if e.class == "PermissionError" || matches!(e.errno, Some(1) | Some(13)) {
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        return format!(
            "bind UDP {port}: {}; needs CAP_NET_BIND_SERVICE (sudo setcap cap_net_bind_service=+ep {exe}) or run as root",
            e.msg
        );
    }
    format!("UDP {port}: {}: {}", e.class, e.msg)
}

/// Reads an IPv4 address with the error of Python's inet_aton. Why: AOIP_IFACE and the groups.
fn parse_v4(s: &str) -> Result<Ipv4Addr, OpenErr> {
    s.parse().map_err(|_| OpenErr { class: "OSError", msg: "illegal IP address string passed to inet_aton".into(), errno: None })
}

/// Binds UDP `port` and joins each multicast group. Gives (socket, joined interfaces, join errors).
///
/// Why: each listener needs a socket on its groups. Without AOIP_IFACE, the socket joins on each interface; when no
/// join works, it joins on INADDR_ANY.
pub(crate) fn open_socket(groups: &[&str], port: u16) -> Result<(UdpSocket, Vec<String>, Vec<String>), OpenErr> {
    use socket2::{Domain, InterfaceIndexOrAddress, Protocol, SockAddr, Socket, Type};
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    wbs_sys::reuse_port(&sock);
    sock.bind(&SockAddr::from(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))))?;
    let ifc = interface_address();
    let mut joined = Vec::new();
    let mut errors = Vec::new();
    if ifc != "0.0.0.0" {
        let local = parse_v4(&ifc)?;
        for g in groups {
            wbs_net::join_v4(&sock, &parse_v4(g)?, InterfaceIndexOrAddress::Address(local))?;
        }
        joined.push(ifc);
    } else {
        for (idx, name) in py::if_nameindex() {
            let mut ok = false;
            for g in groups {
                // struct ip_mreqn {multiaddr, address, ifindex} (Linux).
                match wbs_net::join_v4(&sock, &parse_v4(g)?, InterfaceIndexOrAddress::Index(idx)) {
                    Ok(()) => ok = true,
                    Err(e) => errors.push(format!("{name}: {}", py::os_error(&e))),
                }
            }
            if ok {
                joined.push(name);
            }
        }
        if joined.is_empty() {
            for g in groups {
                wbs_net::join_v4(&sock, &parse_v4(g)?, InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED))?;
            }
            joined.push("INADDR_ANY".into());
        }
    }
    sock.set_read_timeout(Some(Duration::from_secs(1)))?;
    Ok((sock.into(), joined, errors))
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
/// Why: the body of each listener thread. A receive error waits 500 ms, then the loop continues.
fn rx_loop(sock: UdpSocket, kind: Kind, stop: &AtomicBool) {
    let mut buf = vec![0u8; 65535];
    // A live switch to the profile `local` (Tap #9) ends the loop within 1 s; the socket closes and leaves its groups.
    while !stop.load(Ordering::Relaxed) && wbs_common::profile::receive() {
        let (n, addr) = match sock.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e) if py::is_timeout(&e) => continue,
            Err(_) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        let ip = addr.ip().to_string();
        let data = &buf[..n];
        let now = now_f64();
        let mut r = registry();
        match kind {
            Kind::Sap => {
                r.sap.packets += 1;
                r.handle_sap(data, &ip, now);
            }
            Kind::Sip => {
                r.sip.packets += 1;
                r.handle_sip(data, &ip, now);
            }
            Kind::Ptp(_) => {
                r.ptp.packets += 1;
                r.handle_ptp(data, &ip, now);
            }
        }
    }
}

/// Opens the socket of a listener, writes its state into the registry, then runs the receive loop.
///
/// Why: `start` runs one per listener, each in its own thread. A failure to open writes the error and ends.
pub(crate) fn run_listener(groups: Vec<&'static str>, port: u16, kind: Kind, stop: Arc<AtomicBool>) {
    let (sock, joined, join_errors) = match open_socket(&groups, port) {
        Ok(v) => v,
        Err(e) => {
            let mut r = registry();
            let msg = describe_error(&e, port);
            match kind {
                Kind::Ptp(p) => {
                    r.ptp_errors.insert(p, msg);
                    let joined = r.ptp_errors.values().cloned().collect::<Vec<_>>().join("; ");
                    r.ptp.error = Some(joined);
                }
                Kind::Sap => {
                    r.sap.listening = false;
                    r.sap.error = Some(msg);
                }
                Kind::Sip => {
                    r.sip.listening = false;
                    r.sip.error = Some(msg);
                }
            }
            return;
        }
    };
    {
        let mut r = registry();
        let r = &mut *r;
        let st = match kind {
            Kind::Sap => &mut r.sap,
            Kind::Sip => &mut r.sip,
            Kind::Ptp(_) => &mut r.ptp,
        };
        st.listening = true;
        for j in joined {
            if !st.joined_interfaces.contains(&j) {
                st.joined_interfaces.push(j);
            }
        }
        st.join_errors.extend(join_errors.into_iter().take(20));
        if let Kind::Ptp(p) = kind {
            r.ptp_bound.insert(p);
        }
    }
    rx_loop(sock, kind, &stop);
    if !wbs_common::profile::receive() {
        let mut r = registry();
        match kind {
            Kind::Sap => r.sap.listening = false,
            Kind::Sip => r.sip.listening = false,
            Kind::Ptp(p) => {
                r.ptp_bound.remove(&p);
            }
        }
    }
}
