// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP text of a transmitter (RFC 4566 with the AES67 / RFC 7273 clock attributes), its signal path lines, its
//! channel block and the shorter SDP for SAP.
//!
//! Why a separate file: to write the SDP is one job. transmitters.rs makes the SDP of each transmitter; sap.rs announces it;
//! ravenna.rs serves it on RTSP.

use crate::{fnv, host_v4, port, ptime_text, ttl, Engine, PAYLOAD_TYPE};
use std::net::Ipv4Addr;
use wbs_plugin::{path, services};

/// The ts-refclk value of the SDP (RFC 7273) from the PTP leader. Why: `sdp` names the clock of the stream.
pub use wbs_net::refclk;

/// Gives the SDP (RFC 4566 with the AES67 / RFC 7273 clock attributes) of one transmitter.
///
/// Why: SAP, RTSP and the API give this SDP to the receivers. `tx_id` makes the session id; `flow` is the MXL flow
/// that the media i= names.
#[allow(clippy::too_many_arguments)]
pub fn sdp(
    tx_id: &str,
    flow: &str,
    engine: Engine,
    name: &str,
    version: u32,
    group: Ipv4Addr,
    channels: usize,
    sample_rate: u32,
    frames: usize,
    refclk: &str,
    info: &SdpInfo,
) -> String {
    let host = host_v4();
    let sess = fnv(tx_id);
    let (port, ttl) = (port(), ttl());
    let ptime = ptime_text(frames, sample_rate);
    let by = match engine {
        Engine::Native => "AES67",
        Engine::Gst => "ipMXL-67-30-gst",
    };
    format!(
        "v=0\r\n\
         o=- {sess} {version} IN IP4 {host}\r\n\
         s={name}\r\n\
         i={session_i}\r\n\
         c=IN IP4 {group}/{ttl}\r\n\
         t=0 0\r\n\
         a=recvonly\r\n\
         {app}{tape}{path}m=audio {port} RTP/AVP {PAYLOAD_TYPE}\r\n\
         i={media_i}\r\n\
         a=rtpmap:{PAYLOAD_TYPE} L24/{sample_rate}/{channels}\r\n\
         a=ptime:{ptime}\r\n\
         a=maxptime:{ptime}\r\n\
         a=source-filter: incl IN IP4 {group} {host}\r\n\
         a=ts-refclk:{refclk}\r\n\
         a=mediaclk:direct=0\r\n{chans}",
        session_i = info_line(if info.session.is_empty() { format!("Ward-Beck {by}") } else { info.session.clone() }),
        media_i = info_line(format!("{}MXL flow {flow} → Ward-Beck {by}", if info.routed_from.is_empty() { String::new() } else { format!("Routed from {} → ", info.routed_from) })),
        chans = info.channels,
        app = info.app.as_ref().map(|a| format!(
            "a=x-wbs-app:{} {}\r\na=x-wbs-domain:{}\r\na=x-wbs-shape:{}\r\n",
            info_line(a.model.clone()), info_line(a.name.clone()), info_line(a.domain.clone()),
            a.svg.chars().filter(|c| !c.is_control()).collect::<String>()
        )).unwrap_or_default(),
        tape = if info.tape.is_empty() { String::new() } else { format!("a=x-wbs-tape:{}\r\n", info_line(info.tape.clone())) },
        path = path_lines(&info.path, &format!("Sent as AES67 L24/{sample_rate}/{channels} ({by}), {ptime} ms packets, to {group}:{port} TTL {ttl}, as \"{name}\""), &format!("http://{host}:{}", wbs_common::port())),
    )
}

/// Gives the signal path lines of the SDP (wbs_plugin::path), at the session level before m=. Empty when the path is
/// not known.
///
/// Why: a receiver can see and control each step of the path. The lines are:
/// - one `a=x-wbs-path:` line: the steps joined by " → ";
/// - an `a=x-wbs-step:<n>` line for each step;
/// - under a step that has a control, `a=x-wbs-control:<n> <url>`: the Tap's API at `base` (http://<host>:<port>)
///   that sets the process (a GET with its settings in the query).
pub fn path_lines(path: &[String], last: &str, base: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let steps: Vec<String> = path.iter().map(|p| path::sdp_text(p, 400)).chain(std::iter::once(path::sdp_text(last, 400))).collect();
    let mut out = format!("a=x-wbs-path:{}\r\n", path::sdp_text(&steps.join(" → "), 2000));
    for (k, st) in steps.iter().enumerate() {
        out.push_str(&format!("a=x-wbs-step:{} {st}\r\n", k + 1));
        if let Some(c) = path.get(k).and_then(|p| path::control_of(p)) {
            let c: String = c.chars().filter(|ch| !ch.is_control() && !ch.is_whitespace()).take(1000).collect();
            out.push_str(&format!("a=x-wbs-control:{} {base}{c}\r\n", k + 1));
        }
    }
    out
}

/// What the SDP of a transmitter says about its signal (the i= lines and the block of each channel).
///
/// Why: information.rs finds it, and `sdp` writes it. A change makes a new announcement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdpInfo {
    /// The session i=: "Source: … · Playing: … · Line fault: …".
    pub session: String,
    /// What feeds the MXL flow ("Browser Tab, POD-33 REF 1"). Empty = not known.
    pub routed_from: String,
    /// The a=Channel / a=label / a=track-name / a=i / a=synth-info lines, each ended by CRLF.
    pub channels: String,
    /// The signal path, source first (flow_path): a=x-wbs-path / a=x-wbs-step.
    pub path: Vec<String>,
    /// The masking tape of the source: "<colour> <text>" (a=x-wbs-tape), "" = none. The colour is a CSS colour without
    /// spaces ("#3a78d8"), or "-" for plain masking tape.
    ///
    /// Why: the label travels with the stream, colour and all (user, 2026-12-12: "the masking tape of the SDP should
    /// also travel with the masking tape inside it... a colours label that transfers").
    pub tape: String,
    /// The application that makes the flow and its domain's shape (wbs_plugin::shape): the top level that other
    /// machines see, printed first (a=x-wbs-app, a=x-wbs-domain, a=x-wbs-shape with the SVG on one line). None: not
    /// declared.
    pub app: Option<wbs_plugin::shape::AppTag>,
}

/// Cleans one SDP text field: no line breaks, at most 240 characters. Why: a line break breaks the SDP.
pub(crate) fn info_line(t: String) -> String {
    let t: String = t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(240).collect()
}

/// Gives the block of each channel for channels `first .. first+n` of a described flow, numbered from 01.
/// Why: a receiver sees the label and the content of each channel.
pub fn channel_lines(chans: &[services::ChannelDesc], first: usize, n: usize) -> String {
    let mut out = String::new();
    for (k, c) in chans.iter().skip(first).take(n).enumerate() {
        out.push_str(&format!(
            "a=Channel:{:02}\r\na=label:{}\r\na=track-name:{}\r\na=i:{}\r\n{}",
            k + 1,
            info_line(c.label.clone()),
            info_line(c.track.replace(' ', "_")),
            info_line(c.info.clone()),
            if c.params.is_empty() { String::new() } else { format!("a=synth-info:{}\r\n", info_line(c.params.clone())) }
        ));
    }
    out
}

/// The maximum SDP size in a SAP packet. Why: SAP has one datagram; a longer SDP drops its channel block on SAP only.
const SAP_SDP_MAX: usize = 1200;

/// Gives the SDP that SAP announces: the whole SDP, or without its channel block when it is too big.
///
/// Why: the full SDP stays on RTSP and the API.
pub(crate) fn sap_sdp(sdp: &str) -> std::borrow::Cow<'_, str> {
    if sdp.len() <= SAP_SDP_MAX {
        return sdp.into();
    }
    let s = sdp.find("a=Channel:").map(|i| &sdp[..i]).unwrap_or(sdp);
    if s.len() <= SAP_SDP_MAX {
        return s.into();
    }
    // Still too big: the step lines of the path go too (a=x-wbs-path keeps the whole path on one line).
    s.split_inclusive("\r\n").filter(|l| !l.starts_with("a=x-wbs-step:")).collect::<String>().into()
}
