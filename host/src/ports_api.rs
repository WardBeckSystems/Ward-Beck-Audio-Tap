// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GET /api/ports: every row of the port table (core/linux/tap-ports.tsv) and the sockets that are open for it now
//! (Ward-Beck-Audio-Tap#114, docs/PORT-DISCOVERY.md).
//!
//! Why each process reads only its own sockets: the installed Tap has file capabilities, so Linux hides the open files
//! of one of its processes from another (wbs_common::tap_process). The supervisor asks each running process for its
//! list (GET /__rack/sockets) and joins the lists. TCP (Transmission Control Protocol) sockets that listen and UDP
//! (User Datagram Protocol) sockets with no peer are read from /proc/self: Linux only.
//!
//! The answer also has the network adapters: what carries each one, which are local only, and what each process sent
//! by each of them against its send budget (wbs-net, Ward-Beck-Audio-Tap#183). Each process counts its own packets
//! (GET /__rack/sends), for the same reason.

use crate::racks::table::Rack;
use serde_json::{json, Value};
use std::net::IpAddr;
use wbs_common::profile::{self, PortRow};

/// One open socket. Why: the rows are matched against these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Socket {
    /// tcp or udp
    pub protocol: String,
    pub address: IpAddr,
    pub port: u16,
    /// the process that holds it: a process name of host/racks.toml, supervisor, or one
    pub process: String,
}

impl Socket {
    /// Gives the socket as JSON (JavaScript Object Notation). Why: the answer and the internal route use one form.
    fn json(&self) -> Value {
        json!({"protocol": self.protocol, "address": self.address.to_string(), "port": self.port, "process": self.process})
    }

    /// Reads the form that `json` writes. Why: the supervisor reads the lists of the other processes.
    fn from_json(value: &Value) -> Option<Socket> {
        Some(Socket {
            protocol: value["protocol"].as_str()?.to_string(),
            address: value["address"].as_str()?.parse().ok()?,
            port: u16::try_from(value["port"].as_u64()?).ok()?,
            process: value["process"].as_str()?.to_string(),
        })
    }
}

/// Reads the lines of one table of /proc/net (tcp, tcp6, udp, udp6): each socket that waits for callers, with its
/// inode number. A TCP socket waits when its state is 0A (listen); a UDP socket with no peer has state 07.
/// Why: the kernel writes each 32-bit word of an address as one number of this computer's byte order.
#[cfg(any(target_os = "linux", test))]
fn parse_table(text: &str, protocol: &str) -> Vec<(u64, IpAddr, u16)> {
    let waiting = if protocol == "tcp" { "0A" } else { "07" };
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            if *words.get(3)? != waiting {
                return None;
            }
            let (address, port) = words.get(1)?.split_once(':')?;
            let bytes: Vec<u8> = (0..address.len() / 8)
                .map(|index| u32::from_str_radix(address.get(index * 8..index * 8 + 8)?, 16).ok())
                .collect::<Option<Vec<u32>>>()?
                .into_iter()
                .flat_map(u32::to_ne_bytes)
                .collect();
            let address = match bytes.len() {
                4 => IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?),
                16 => IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?),
                _ => return None,
            };
            Some((words.get(9)?.parse().ok()?, address, u16::from_str_radix(port, 16).ok()?))
        })
        .collect()
}

/// Gives the waiting sockets of this computer, as this process's network sees them, with their inode numbers.
#[cfg(target_os = "linux")]
fn all_sockets() -> Vec<(u64, &'static str, IpAddr, u16)> {
    [("tcp", "tcp"), ("tcp6", "tcp"), ("udp", "udp"), ("udp6", "udp")]
        .iter()
        .flat_map(|(file, protocol)| {
            let text = std::fs::read_to_string(format!("/proc/self/net/{file}")).unwrap_or_default();
            parse_table(&text, protocol).into_iter().map(move |(inode, address, port)| (inode, *protocol, address, port))
        })
        .collect()
}

/// Gives the inode numbers of the open files that are sockets, of the process with this folder in /proc.
#[cfg(target_os = "linux")]
fn socket_inodes(folder: &std::path::Path) -> impl Iterator<Item = u64> {
    std::fs::read_dir(folder.join("fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok()?.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok())
}

/// Gives the /proc folders of the GStreamer programs that this process started. Why: the receiver of an ipMXL-67-30-gst
/// stream runs as a child (apps/ipmxl), which holds the RTP (Real-time Transport Protocol) socket. Other children
/// (a browser, a Companion module) are not the Tap's own streams and are not listed.
#[cfg(target_os = "linux")]
fn streamer_folders() -> Vec<std::path::PathBuf> {
    std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
        .flat_map(|children| children.split_whitespace().map(|child| std::path::Path::new("/proc").join(child)).collect::<Vec<_>>())
        .filter(|folder| std::fs::read_to_string(folder.join("comm")).is_ok_and(|name| name.trim_end() == "gst-launch-1.0"))
        .collect()
}

/// Gives the sockets that this process and its GStreamer children hold, named `process`.
#[cfg(target_os = "linux")]
pub fn own(process: &str) -> Vec<Socket> {
    let mut inodes: std::collections::HashSet<u64> = socket_inodes(std::path::Path::new("/proc/self")).collect();
    inodes.extend(streamer_folders().iter().flat_map(|folder| socket_inodes(folder)));
    all_sockets()
        .into_iter()
        .filter(|(inode, ..)| inodes.contains(inode))
        .map(|(_, protocol, address, port)| Socket { protocol: protocol.into(), address, port, process: process.into() })
        .collect()
}

/// Gives nothing on other operating systems. Why: there is no /proc to read; the answer says `supported: false`.
#[cfg(not(target_os = "linux"))]
pub fn own(_process: &str) -> Vec<Socket> {
    Vec::new()
}

/// Gives the answer of GET /__rack/sockets for the process named `process`.
pub fn own_json(process: &str) -> Value {
    Value::Array(own(process).iter().map(Socket::json).collect())
}

/// Gives the first and last port of a row, or None for `any` and `ephemeral`. Why: those rows name no number.
fn range(row: &PortRow) -> Option<(u16, u16)> {
    let (first, last) = row.port.split_once('-').unwrap_or((row.port, row.port));
    Some((first.parse().ok()?, last.parse().ok()?))
}

/// The variables that move the port of a service, with the service of their rows (host/tests/port-defaults.py holds the
/// same pairs to the defaults in the code). Why: a moved socket is still that service, so its row names it.
const MOVES: [(&str, &str); 17] = [
    ("WBS_PORT", "tap-http"),
    ("WBS_AES67_RTSP_PORT", "rtsp-aes67"),
    ("WBS_DISCOVERY_RTSP_PORT", "rtsp-discovery"),
    ("WBS_EMBER_PORT", "ember"),
    ("WBS_NMOS_PORT", "nmos-node"),
    ("WBS_IS07_PORT", "nmos-is07"),
    ("WBS_IS12_PORT", "nmos-is12"),
    ("WBS_ST2138_PORT", "st2138"),
    ("WBS_RPC_PORT", "rpc"),
    ("WBS_OSC_PORT", "osc"),
    ("WBS_AES70_PORT", "aes70"),
    ("WBS_SNMP_PORT", "snmp"),
    ("WBS_MOS_LOWER", "mos"),
    ("WBS_MOS_UPPER", "mos"),
    ("WBS_MOS_QUERY", "mos"),
    ("WBS_MOS_WEBSOCKET", "mos"),
    ("WBS_NV_CONTROLLER_PORT", "nmos-controller"),
];

/// Gives (service, port) for each variable of MOVES that `read` gives a port number for.
fn moves(read: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, u16)> {
    MOVES.iter().filter_map(|(variable, service)| Some((*service, read(variable)?.trim().parse().ok().filter(|port| *port != 0)?))).collect()
}

/// A row of the table and the ports outside it that its service was moved to.
struct Placed<'a> {
    row: &'a PortRow,
    moved_to: Vec<u16>,
}

/// Joins the rows with `moves`. Only the first row of a service and protocol takes a moved port. Why: the second one of
/// SNMP (Simple Network Management Protocol) is the port that the Tap takes when it may not have the first.
fn placed<'a>(rows: &'a [PortRow], moves: &[(&str, u16)]) -> Vec<Placed<'a>> {
    let rows: Vec<&PortRow> = rows.iter().filter(|row| row.tier != profile::Tier::Retired).collect();
    rows.iter()
        .enumerate()
        .map(|(position, row)| {
            let first = !rows[..position].iter().any(|earlier| earlier.service == row.service && earlier.protocol == row.protocol);
            let outside = |port: &u16| range(row).is_some_and(|(low, high)| !(low..=high).contains(port));
            Placed { row, moved_to: moves.iter().filter(|(service, _)| first && *service == row.service).map(|(_, port)| *port).filter(outside).collect() }
        })
        .collect()
}

/// Gives how many ports the row covers when the socket belongs to it (0: it is a port that a variable moved there). An `rtp` row takes only a UDP socket that is
/// bound to a multicast group. Why: a socket goes to its narrowest row, so mDNS, the multicast form of DNS (Domain Name System),
/// on 5353 is not also counted as RTP (Real-time Transport Protocol) 5004-65535.
fn width(Placed { row, moved_to }: &Placed, socket: &Socket) -> Option<u16> {
    let (first, last) = range(row)?;
    let protocol = match row.protocol {
        "rtp" => socket.address.is_multicast() && socket.protocol == "udp",
        protocol => socket.protocol == protocol,
    };
    if protocol && moved_to.contains(&socket.port) {
        return Some(0);
    }
    (protocol && (first..=last).contains(&socket.port)).then(|| last - first)
}

/// Makes the answer from the rows, the Tap's sockets and, for the rows of containers, the sockets of the computer.
/// `containers`: none when the profile runs no container. Why apart from `get`: the tests give their own sockets.
fn answer(rows: &[Placed], sockets: &[Socket], containers: Option<&[Socket]>, supported: bool) -> Value {
    // The narrowest width of the Tap's rows for each socket (None: no row names its number).
    let narrowest: Vec<Option<u16>> = sockets.iter().map(|socket| rows.iter().filter(|placed| placed.row.tap).filter_map(|row| width(row, socket)).min()).collect();
    let listed: Vec<Value> = rows
        .iter()
        .map(|placed| {
            let row = placed.row;
            let found: Vec<Value> = if row.tap {
                sockets.iter().zip(&narrowest).filter(|(socket, narrowest)| width(placed, socket).is_some_and(|width| Some(width) == **narrowest)).map(|(socket, _)| socket.json()).collect()
            } else {
                containers.unwrap_or_default().iter().filter(|socket| width(placed, socket).is_some()).map(Socket::json).collect()
            };
            // null: the table gives no number to look for, or this system cannot be asked
            let active = (supported && range(row).is_some()).then_some(!found.is_empty());
            json!({
                "service": row.service, "protocol": row.protocol, "port": row.port, "tier": format!("{:?}", row.tier).to_lowercase(),
                "owner": if row.tap { "tap" } else { "docker" }, "bind": row.bind, "callers": row.callers, "what": row.what,
                "moved_to": placed.moved_to, "active": active, "sockets": found,
            })
        })
        .collect();
    let other: Vec<Value> = sockets.iter().zip(&narrowest).filter(|(_, narrowest)| narrowest.is_none()).map(|(socket, _)| socket.json()).collect();
    json!({"supported": supported, "rows": listed, "other": other})
}

/// Gives the sockets of the computer that wait on any address, for the rows of containers. Why: a container's socket
/// belongs to Docker, not to a process of the Tap, so only its number can be looked for.
fn container_sockets() -> Option<Vec<Socket>> {
    let gates = profile::gates();
    if !gates.docker_extras || gates.loopback_only {
        return None;
    }
    #[cfg(target_os = "linux")]
    return Some(all_sockets().into_iter().map(|(_, protocol, address, port)| Socket { protocol: protocol.into(), address, port, process: "container".into() }).collect());
    #[cfg(not(target_os = "linux"))]
    None
}

/// Gives the names of the processes that run. Why: a process that does not run holds no socket. One that starts or
/// restarts has no private port yet: it cannot answer, so it is named in `unanswered`.
fn running(racks: &[Rack]) -> Vec<&'static str> {
    racks.iter().filter(|rack| rack.process_id.is_some() || rack.port.is_some()).map(|rack| rack.name).collect()
}

/// Gives the socket list of the process `name`, or None when it does not answer in time.
fn list_of(name: &'static str) -> Option<Vec<Value>> {
    let reply = crate::racks::forward::send_to_quick(name, "GET", "/__rack/sockets", &[], &[], std::time::Duration::from_secs(3)).ok()?;
    (reply.status == 200).then(|| serde_json::from_slice(&reply.body).ok()).flatten()
}

/// Gives the send counts of the process `name` (wbs_net::sends_json), or None when it does not answer in time.
fn sends_of(name: &'static str) -> Option<Vec<Value>> {
    let reply = crate::racks::forward::send_to_quick(name, "GET", "/__rack/sends", &[], &[], std::time::Duration::from_secs(3)).ok()?;
    (reply.status == 200).then(|| serde_json::from_slice(&reply.body).ok()).flatten()
}

/// Joins the send counts of the processes to one list, each entry with the name of its process, in the order of
/// adapter, module and process. A process that did not answer adds nothing: `unanswered` names it already.
fn join_sends(lists: Vec<(&str, Option<Vec<Value>>)>) -> Vec<Value> {
    let mut sends: Vec<Value> = lists
        .into_iter()
        .flat_map(|(process, list)| {
            list.unwrap_or_default().into_iter().map(move |mut entry| {
                entry["process"] = json!(process);
                entry
            })
        })
        .collect();
    let key = |entry: &Value| (entry["adapter"].as_str().unwrap_or_default().to_string(), entry["module"].as_str().unwrap_or_default().to_string(), entry["process"].as_str().unwrap_or_default().to_string());
    sends.sort_by_key(key);
    sends
}

/// Asks all the processes at the same time and gives each reply with its name. Why: one question after another held
/// the caller for the sum of the time limits of the slow processes, and a split Tap has many processes.
fn ask_each<Reply: Send>(names: &[&'static str], ask: impl Fn(&'static str) -> Option<Reply> + Sync) -> Vec<(&'static str, Option<Reply>)> {
    let ask = &ask;
    std::thread::scope(|scope| {
        let asked: Vec<_> = names.iter().map(|&name| (name, scope.spawn(move || ask(name)))).collect();
        asked.into_iter().map(|(name, question)| (name, question.join().ok().flatten())).collect()
    })
}

/// Joins the lists of the other processes to `sockets`, in the order of their ports. Gives them with the names of the
/// processes that did not answer.
fn join(mut sockets: Vec<Socket>, lists: Vec<(&'static str, Option<Vec<Value>>)>) -> (Vec<Socket>, Vec<&'static str>) {
    let mut unanswered = Vec::new();
    for (name, list) in lists {
        match list {
            Some(list) => sockets.extend(list.iter().filter_map(Socket::from_json)),
            None => unanswered.push(name),
        }
    }
    sockets.sort_by(|first, second| (first.port, &first.protocol, first.address, &first.process).cmp(&(second.port, &second.protocol, second.address, &second.process)));
    // One socket for each thread of a shared port is one line.
    sockets.dedup();
    (sockets, unanswered)
}

/// Answers GET /api/ports. Why: see the file comment.
pub fn get() -> Value {
    let supervisor = crate::racks::is_supervisor();
    let lists = if supervisor { ask_each(&running(&crate::racks::table::all()), list_of) } else { Vec::new() };
    let (sockets, unanswered) = join(own(if supervisor { "supervisor" } else { crate::racks::rack().unwrap_or("one") }), lists);
    // Each process of the Tap has the environment of this one.
    let rows = placed(profile::port_rows(), &moves(|variable| std::env::var(variable).ok()));
    let mut reply = answer(&rows, &sockets, container_sockets().as_deref(), cfg!(target_os = "linux"));
    reply["unanswered"] = json!(unanswered);
    (reply["adapters"], reply["adapter_warnings"]) = wbs_net::json();
    let own_name = if supervisor { "supervisor" } else { crate::racks::rack().unwrap_or("one") };
    let mut send_lists = vec![(own_name, wbs_net::sends_json().as_array().cloned())];
    if supervisor {
        send_lists.extend(ask_each(&running(&crate::racks::table::all()), sends_of));
    }
    let sends = Value::Array(join_sends(send_lists));
    if let Some(warnings) = reply["adapter_warnings"].as_array_mut() {
        warnings.extend(wbs_net::send_warnings(&sends).into_iter().map(Value::String));
    }
    reply["adapter_sends"] = sends;
    reply
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a socket of the test process.
    fn socket(protocol: &str, address: &str, port: u16) -> Socket {
        Socket { protocol: protocol.into(), address: address.parse().unwrap(), port, process: "test".into() }
    }

    /// Gives the rows of the answer whose service has an open socket, as `service protocol port`.
    fn active(reply: &Value) -> Vec<String> {
        reply["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["active"] == true)
            .map(|row| format!("{} {} {}", row["service"].as_str().unwrap(), row["protocol"].as_str().unwrap(), row["port"].as_str().unwrap()))
            .collect()
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn the_kernel_tables_read() {
        let text = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
                    0: 0100007F:2113 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4711 1\n\
                    1: 0100007F:2113 0100007F:D000 01 00000000:00000000 00:00000000 00000000  1000        0 4712 1\n";
        assert_eq!(parse_table(text, "tcp"), vec![(4711, "127.0.0.1".parse().unwrap(), 8467)]);
        assert!(parse_table(text, "udp").is_empty());
        let six = "header\n0: 00000000000000000000000001000000:14E9 0:0 07 0:0 0:0 0 1000 0 99 2\n";
        assert_eq!(parse_table(six, "udp"), vec![(99, "::1".parse().unwrap(), 5353)]);
    }

    #[test]
    fn each_socket_goes_to_its_narrowest_row() {
        let sockets = [
            socket("tcp", "127.0.0.1", 8467),
            socket("udp", "0.0.0.0", 5353),
            socket("udp", "239.69.1.2", 5353),
            socket("udp", "239.69.1.2", 5004),
            socket("udp", "0.0.0.0", 40000),
            socket("tcp", "127.0.0.1", 40001),
        ];
        let reply = answer(&placed(profile::port_rows(), &[]), &sockets, None, true);
        assert_eq!(active(&reply), ["tap-http tcp 8467", "mdns udp 5353", "rtp rtp 5004-65535"]);
        let other: Vec<u64> = reply["other"].as_array().unwrap().iter().map(|socket| socket["port"].as_u64().unwrap()).collect();
        assert_eq!(other, [40000, 40001], "a socket with no numbered row is listed, not lost");
    }

    #[test]
    fn a_row_without_a_number_and_a_system_that_cannot_be_asked_say_null() {
        let reply = answer(&placed(profile::port_rows(), &[]), &[], None, true);
        let rows = reply["rows"].as_array().unwrap();
        assert!(rows.iter().filter(|row| row["port"] == "any" || row["port"] == "ephemeral").all(|row| row["active"].is_null()));
        assert!(rows.iter().filter(|row| row["port"] == "8467").all(|row| row["active"] == false));
        assert!(rows.iter().all(|row| row["tier"] != "retired"));
        let unsupported = answer(&placed(profile::port_rows(), &[]), &[], None, false);
        assert!(unsupported["rows"].as_array().unwrap().iter().all(|row| row["active"].is_null()));
    }

    /// A port that a variable moved is the port of its row, and the default number is not lost. SNMP has two rows: the
    /// first takes the move.
    #[test]
    fn a_moved_port_is_named_by_its_row() {
        let settings = [("WBS_OSC_PORT", "39017"), ("WBS_SNMP_PORT", " 31161 "), ("WBS_MOS_UPPER", "10541"), ("WBS_RPC_PORT", "none"), ("WBS_EMBER_PORT", "0")];
        let moves = moves(|variable| settings.iter().find(|(name, _)| *name == variable).map(|(_, value)| value.to_string()));
        assert_eq!(moves, [("osc", 39017), ("snmp", 31161), ("mos", 10541)]);
        let sockets = [socket("udp", "127.0.0.1", 39017), socket("tcp", "127.0.0.1", 39017), socket("udp", "127.0.0.1", 31161), socket("tcp", "127.0.0.1", 31161)];
        let reply = answer(&placed(profile::port_rows(), &moves), &sockets, None, true);
        assert_eq!(active(&reply), ["osc udp 9017", "osc tcp 9017", "snmp udp 161"]);
        assert_eq!(reply["other"].as_array().unwrap().len(), 1, "SNMP has no TCP row: {}", reply["other"]);
        let row = |service: &str| reply["rows"].as_array().unwrap().iter().find(|row| row["service"] == service).unwrap().clone();
        assert_eq!((row("osc")["moved_to"].clone(), row("mos")["moved_to"].clone()), (json!([39017]), json!([])), "10541 is inside the row");
    }

    /// Each variable that a test Tap sets for a free port has its service, and each service has its row.
    #[test]
    fn every_port_variable_has_its_row() {
        for variable in include_str!("../tests/test-tap-ports.txt").lines().map(str::trim).filter(|line| line.starts_with("WBS_")) {
            assert!(MOVES.iter().any(|(known, _)| *known == variable), "{variable}");
        }
        for (variable, service) in MOVES {
            assert!(profile::port_rows().iter().any(|row| row.service == service), "{variable}: no row {service}");
        }
    }

    #[test]
    fn a_process_that_gives_no_list_is_unanswered() {
        let theirs = json!([{"protocol": "udp", "address": "239.69.1.2", "port": 5004, "process": "engine"}, {"protocol": "udp"}]);
        let own_socket = socket("tcp", "127.0.0.1", 8467);
        let (sockets, unanswered) = join(vec![own_socket.clone(), own_socket.clone()], vec![("engine", theirs.as_array().cloned()), ("router", None), ("coms", Some(Vec::new()))]);
        assert_eq!(unanswered, ["router"]);
        assert_eq!(sockets, [Socket { process: "engine".into(), ..socket("udp", "239.69.1.2", 5004) }, own_socket]);
    }

    /// The whole question in a Tap of one process: a UDP socket that waits is in it. One with a peer is not: it hears that
    /// peer only.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tap_of_one_process_lists_its_waiting_sockets() {
        let bound = || std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let (waiting, connected) = (bound(), bound());
        connected.connect(waiting.local_addr().unwrap()).unwrap();
        let reply = get();
        assert_eq!((&reply["supported"], &reply["unanswered"]), (&json!(true), &json!([])));
        let listed = |socket: &std::net::UdpSocket| {
            let port = socket.local_addr().unwrap().port();
            reply["other"].as_array().unwrap().iter().any(|other| other["port"] == port && other["protocol"] == "udp" && other["process"] == "one")
        };
        assert!(listed(&waiting), "{}", reply["other"]);
        assert!(!listed(&connected));
    }

    #[test]
    fn a_container_row_looks_at_the_computer_and_takes_no_socket_of_the_tap() {
        let containers = [socket("tcp", "0.0.0.0", 3000)];
        assert_eq!(active(&answer(&placed(profile::port_rows(), &[]), &[], Some(&containers), true)), ["nmos-controller tcp 3000"]);
        assert!(active(&answer(&placed(profile::port_rows(), &[]), &containers, None, true)).is_empty());
    }

    /// The adapters of the answer, with the warning of a laptop on Wi-Fi.
    #[test]
    fn the_answer_has_the_adapters_and_the_warning() {
        use wbs_net::{set_adapters_for_test, NetworkAdapter};
        let _serial = profile::serial();
        let before = profile::current();
        profile::set_unsaved(profile::Profile::Full);
        let adapter = |medium| Some(vec![NetworkAdapter::new(7, "wlp2s0", medium, &["192.0.2.7".parse().unwrap()])]);
        set_adapters_for_test(adapter(wbs_net::Medium::Wireless));
        let wireless = get();
        set_adapters_for_test(adapter(wbs_net::Medium::Unknown));
        let unknown = get();
        set_adapters_for_test(None);
        profile::set_unsaved(before);
        assert_eq!(wireless["adapters"][0], json!({
            "name": "wlp2s0", "index": 7, "addresses": ["192.0.2.7"], "medium": "wireless", "medium_from": "system", "policy": "local_only", "policy_from": "default",
            "send_budget": null, "send_budget_from": "default",
        }));
        assert!(wireless["adapter_sends"].is_array());
        assert_eq!(wireless["adapter_warnings"].as_array().unwrap().len(), 1);
        assert_eq!((&unknown["adapters"][0]["medium"], &unknown["adapters"][0]["policy"]), (&json!("unknown"), &json!("full")));
        assert_eq!(unknown["adapter_warnings"], json!([]));
    }

    /// The send counts of two processes are one list, and a stopped account is a warning.
    #[test]
    fn the_send_counts_of_the_processes_are_joined() {
        let entry = |adapter: &str, module: &str, stopped: Value| json!({"adapter": adapter, "module": module, "packets": 3, "stopped": stopped});
        let lists = vec![
            ("lighting", Some(vec![entry("wlp2s0", "sacn", json!("sacn sent more by network adapter wlp2s0 than its send budget"))])),
            ("engine", Some(vec![entry("wlp2s0", "aes67", Value::Null), entry("enp1s0", "aes67", Value::Null)])),
            ("discovery", None),
        ];
        let sends = join_sends(lists);
        let places: Vec<String> = sends.iter().map(|entry| format!("{} {} {}", entry["adapter"].as_str().unwrap(), entry["module"].as_str().unwrap(), entry["process"].as_str().unwrap())).collect();
        assert_eq!(places, ["enp1s0 aes67 engine", "wlp2s0 aes67 engine", "wlp2s0 sacn lighting"]);
        assert_eq!(wbs_net::send_warnings(&Value::Array(sends)).len(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_finds_its_own_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let found = own("test");
        assert!(found.contains(&socket("tcp", "127.0.0.1", port)), "{found:?}");
    }

    /// The child is a shell that takes the name of GStreamer and holds the only handle of a listener.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_socket_of_a_gstreamer_child_is_listed() {
        use std::process::{Command, Stdio};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut child = Command::new("sh")
            .args(["-c", "printf gst-launch-1.0 > /proc/$$/comm; read line"])
            .stdin(Stdio::piped())
            .stdout(Stdio::from(std::os::fd::OwnedFd::from(listener)))
            .spawn()
            .unwrap();
        let wanted = socket("tcp", "127.0.0.1", port);
        let found = (0..500).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            own("test").contains(&wanted)
        });
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(found, "port {port} of the child");
    }

    #[test]
    fn a_process_that_starts_is_named_and_one_that_does_not_run_is_not() {
        let rack = |name, process_id, port| Rack { name, port, process_id, started: None, restarts: 0, last_exit: None, plugins: Vec::new(), services: Vec::new(), version: String::new(), binary: 0, rolling: false };
        let racks = [rack("ready", Some(1), Some(2)), rack("starting", Some(3), None), rack("asleep", None, None)];
        assert_eq!(running(&racks), ["ready", "starting"]);
    }

    #[test]
    fn the_processes_are_asked_at_the_same_time() {
        // Each question waits for the other two: one after another would not end.
        let all_asked = std::sync::Barrier::new(3);
        let replies = ask_each(&["first", "second", "third"], |name| {
            all_asked.wait();
            (name != "second").then_some(name)
        });
        assert_eq!(replies, [("first", Some("first")), ("second", None), ("third", Some("third"))]);
    }
}
