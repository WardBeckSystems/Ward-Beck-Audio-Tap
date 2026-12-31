// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SDP (Session Description Protocol) text of a transmitter (RFC 4566 with the AES67 / RFC 7273 clock attributes), its signal path lines, its
//! channel block and the shorter SDP for SAP (Session Announcement Protocol).
//!
//! Why a separate file: to write the SDP is one job. transmitters.rs makes the SDP of each transmitter; sap.rs announces it;
//! ravenna.rs serves it on RTSP (Real Time Streaming Protocol).

use crate::{declared, fnv, host_v4, port, ptime_text, ttl, Engine, PAYLOAD_TYPE};
use std::net::Ipv4Addr;
use wbs_plugin::{path, services};

/// The ts-refclk value of the SDP (RFC 7273) from the PTP (Precision Time Protocol) leader. Why: `SessionDescription` names the clock of the stream.
pub use wbs_net::refclk;

/// Builds the SDP (RFC 4566 with the AES67 / RFC 7273 clock attributes) of one transmitter.
///
/// Why: SAP, RTSP and the API (Application Programming Interface) give this SDP to the receivers. A stream has many
/// facts, and several have the same type: a builder names each one where it is set. `new` takes the facts that no
/// stream can do without. The rest start as: the native engine, no name, version 0, 2 channels at 48000 hertz with 48
/// frames a packet, the reference clock of a host without a PTP leader, and no signal information.
#[derive(Clone, Debug)]
#[must_use]
pub struct SessionDescription<'a> {
    transmitter_identifier: &'a str,
    flow: &'a str,
    group: Ipv4Addr,
    engine: Engine,
    name: &'a str,
    version: u32,
    channels: usize,
    sample_rate: u32,
    frames: usize,
    reference_clock: Option<&'a str>,
    information: Option<&'a SdpInformation>,
}

impl<'a> SessionDescription<'a> {
    /// Starts the description of the transmitter `transmitter_identifier`, which sends to `group`.
    ///
    /// `transmitter_identifier` makes the session identifier; `flow` is the MXL (Media eXchange Layer) flow that the
    /// media i= names.
    pub fn new(transmitter_identifier: &'a str, flow: &'a str, group: Ipv4Addr) -> Self {
        Self { transmitter_identifier, flow, group, engine: Engine::Native, name: "", version: 0, channels: 2, sample_rate: 48_000, frames: 48, reference_clock: None, information: None }
    }

    /// Sets the engine that sends the stream. Why: the i= lines and the path name it.
    pub fn engine(mut self, engine: Engine) -> Self {
        self.engine = engine;
        self
    }

    /// Sets the name of the transmitter (s=).
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// Sets the version of the session (o=). Why: a receiver takes a higher version as a change.
    pub fn version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// Sets the audio format: the channels, the sample rate in hertz and the frames of one packet (ptime).
    pub fn audio_format(mut self, channels: usize, sample_rate: u32, frames: usize) -> Self {
        (self.channels, self.sample_rate, self.frames) = (channels, sample_rate, frames);
        self
    }

    /// Sets the ts-refclk value (`refclk`).
    pub fn reference_clock(mut self, reference_clock: &'a str) -> Self {
        self.reference_clock = Some(reference_clock);
        self
    }

    /// Sets what the SDP says about the signal.
    pub fn information(mut self, information: &'a SdpInformation) -> Self {
        self.information = Some(information);
        self
    }

    /// Gives the SDP text, with the address of this host and the port and TTL (Time To Live) of the transmitters.
    pub fn text(&self) -> String {
        let Self { transmitter_identifier, flow, group, engine, name, version, channels, sample_rate, frames, .. } = *self;
        let unknown_clock;
        let reference_clock = match self.reference_clock {
            Some(reference_clock) => reference_clock,
            None => {
                unknown_clock = refclk(None);
                &unknown_clock
            }
        };
        let no_information = SdpInformation::default();
        let information = self.information.unwrap_or(&no_information);
        let host = host_v4();
        let session_identifier = fnv(transmitter_identifier);
        let (port, ttl) = (port(), ttl());
        let ptime = ptime_text(frames, sample_rate);
        let by = match engine {
            Engine::Native => "AES67",
            Engine::Gst => "ipMXL-67-30-gst",
        };
        format!(
            "v=0\r\n\
             o=- {session_identifier} {version} IN IP4 {host}\r\n\
             s={name}\r\n\
             i={session_i}\r\n\
             c=IN IP4 {group}/{ttl}\r\n\
             t=0 0\r\n\
             a=recvonly\r\n\
             {app}{tape}{declared}{path}m=audio {port} RTP/AVP {PAYLOAD_TYPE}\r\n\
             i={media_i}\r\n\
             a=rtpmap:{PAYLOAD_TYPE} L24/{sample_rate}/{channels}\r\n\
             a=ptime:{ptime}\r\n\
             a=maxptime:{ptime}\r\n\
             a=source-filter: incl IN IP4 {group} {host}\r\n\
             a=ts-refclk:{reference_clock}\r\n\
             a=mediaclk:direct=0\r\n{channel_descriptions}",
            session_i = information_line(if information.session.is_empty() { format!("Ward-Beck {by}") } else { information.session.clone() }),
            media_i = information_line(format!("{}MXL flow {flow} → Ward-Beck {by}", if information.routed_from.is_empty() { String::new() } else { format!("Routed from {} → ", information.routed_from) })),
            channel_descriptions = information.channels,
            declared = information.declared,
            app = information.app.as_ref().map(|application| format!(
                "a=x-wbs-app:{} {}\r\na=x-wbs-domain:{}\r\na=x-wbs-shape:{}\r\n",
                information_line(application.model.clone()), information_line(application.name.clone()), information_line(application.domain.clone()),
                application.svg.chars().filter(|character| !character.is_control()).collect::<String>()
            )).unwrap_or_default(),
            tape = if information.tape.is_empty() { String::new() } else { format!("a=x-wbs-tape:{}\r\n", information_line(information.tape.clone())) },
            path = path_lines(&information.path, &format!("Sent as AES67 L24/{sample_rate}/{channels} ({by}), {ptime} ms packets, to {group}:{port} TTL {ttl}, as \"{name}\""), &format!("http://{host}:{}", wbs_common::port())),
        )
    }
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
    let steps: Vec<String> = path.iter().map(|step_path| path::sdp_text(step_path, 400)).chain(std::iter::once(path::sdp_text(last, 400))).collect();
    let mut out = format!("a=x-wbs-path:{}\r\n", path::sdp_text(&steps.join(" → "), 2000));
    for (step_index, step) in steps.iter().enumerate() {
        out.push_str(&format!("a=x-wbs-step:{} {step}\r\n", step_index + 1));
        if let Some(control) = path.get(step_index).and_then(|step_path| path::control_of(step_path)) {
            let control: String = control.chars().filter(|character| !character.is_control() && !character.is_whitespace()).take(1000).collect();
            out.push_str(&format!("a=x-wbs-control:{} {base}{control}\r\n", step_index + 1));
        }
    }
    out
}

/// What the SDP of a transmitter says about its signal (the i= lines and the block of each channel).
///
/// Why: information.rs finds it, and `SessionDescription` writes it. A change makes a new announcement.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdpInformation {
    /// The session i=: "Source: … · Playing: … · Line fault: …".
    pub session: String,
    /// What feeds the MXL flow ("Browser Tab, POD-33 REF 1"). Empty = not known.
    pub routed_from: String,
    /// The a=Channel / a=label / a=track-name / a=i / a=synth-info lines, each ended by CRLF (Carriage Return Line Feed).
    pub channels: String,
    /// The signal path, source first (flow_path): a=x-wbs-path / a=x-wbs-step.
    pub path: Vec<String>,
    /// The masking tape of the source: "<colour> <text>" (a=x-wbs-tape), "" = none. The colour is a CSS (Cascading Style Sheets) colour without
    /// spaces ("#3a78d8"), or "-" for plain masking tape.
    ///
    /// Why: the label travels with the stream, colour and all (user, 2026-12-12: "the masking tape of the SDP should
    /// also travel with the masking tape inside it... a colours label that transfers").
    pub tape: String,
    /// The a=x-wbs-declared lines of the declared sources (declared.rs), each ended by CRLF (Carriage Return Line
    /// Feed). Empty = nothing is declared, and the SDP is as it was.
    pub declared: String,
    /// The application that makes the flow and its domain's shape (wbs_plugin::shape): the top level that other
    /// machines see, printed first (a=x-wbs-app, a=x-wbs-domain, a=x-wbs-shape with the SVG (Scalable Vector Graphics) on one line). None: not
    /// declared.
    pub app: Option<wbs_plugin::shape::AppTag>,
}

/// Cleans one SDP text field: no line breaks, at most 240 characters. Why: a line break breaks the SDP.
pub(crate) fn information_line(text: String) -> String {
    let text: String = text.chars().map(|character| if character.is_control() { ' ' } else { character }).collect();
    text.trim().chars().take(240).collect()
}

/// Gives the block of each channel for channels `first .. first+n` of a described flow, numbered from 01.
/// Why: a receiver sees the label and the content of each channel.
pub fn channel_lines(channel_descriptions: &[services::ChannelDescription], first: usize, channel_count: usize) -> String {
    let mut out = String::new();
    for (channel_index, channel) in channel_descriptions.iter().skip(first).take(channel_count).enumerate() {
        out.push_str(&format!(
            "a=Channel:{:02}\r\na=label:{}\r\na=track-name:{}\r\na=i:{}\r\n{}",
            channel_index + 1,
            information_line(channel.label.clone()),
            information_line(channel.track.replace(' ', "_")),
            information_line(channel.information.clone()),
            if channel.params.is_empty() { String::new() } else { format!("a=synth-info:{}\r\n", information_line(channel.params.clone())) }
        ));
    }
    out
}

/// The maximum SDP size in a SAP packet. Why: SAP has one datagram; a longer SDP drops its channel block on SAP only.
const SAP_SDP_MAXIMUM: usize = 1200;

/// Gives the SDP that SAP announces: the whole SDP, or without its channel block when it is too big.
///
/// Why: the full SDP stays on RTSP and the API.
pub(crate) fn sap_sdp(sdp: &str) -> std::borrow::Cow<'_, str> {
    if sdp.len() <= SAP_SDP_MAXIMUM {
        return sdp.into();
    }
    let shortened = sdp.find("a=Channel:").map(|channel_start| &sdp[..channel_start]).unwrap_or(sdp);
    if shortened.len() <= SAP_SDP_MAXIMUM {
        return shortened.into();
    }
    // Still too big: the step lines of the path go too (a=x-wbs-path keeps the whole path on one line).
    fewer_declared(shortened.split_inclusive("\r\n").filter(|line| !line.starts_with("a=x-wbs-step:")).collect()).into()
}

/// The most SDP that one Ethernet frame holds in a SAP packet: 1500 bytes less 20 of IP (Internet Protocol), 8 of UDP
/// (User Datagram Protocol), 8 of SAP and 16 of "application/sdp".
const FRAME_SDP_MAXIMUM: usize = 1448;

/// Takes declared sources off the end of the list and counts them in a=x-wbs-declared-more, while the SDP does not fit
/// one frame, or while this alone would bring it to the SAP maximum. An SDP with no declared source does not change.
///
/// Why: a fragmented announcement is lost more often; a list that is cut must say so.
fn fewer_declared(mut sdp: String) -> String {
    let declared_length: usize = sdp.split_inclusive("\r\n").filter(|line| line.starts_with(declared::LINE)).map(str::len).sum();
    let can_reach_maximum = sdp.len().saturating_sub(declared_length) + declared::MORE_LINE.len() + 8 <= SAP_SDP_MAXIMUM;
    let limit = if can_reach_maximum { SAP_SDP_MAXIMUM } else { FRAME_SDP_MAXIMUM };
    let mut left_out: u64 = 0;
    while sdp.len() > limit {
        let Some(start) = sdp.rfind(declared::LINE) else { break };
        let end = sdp[start..].find("\r\n").map_or(sdp.len(), |length| start + length + 2);
        let counted = sdp.find(declared::MORE_LINE);
        sdp.replace_range(start..end, "");
        left_out += 1;
        match counted {
            Some(_) => {
                let more_start = sdp.find(declared::MORE_LINE).unwrap_or(start);
                let more_end = sdp[more_start..].find("\r\n").map_or(sdp.len(), |length| more_start + length);
                let value_start = more_start + declared::MORE_LINE.len();
                let before: u64 = sdp[value_start..more_end].parse().unwrap_or(0);
                sdp.replace_range(value_start..more_end, &(before + 1).to_string());
            }
            None => sdp.insert_str(start, &format!("{}{left_out}\r\n", declared::MORE_LINE)),
        }
    }
    sdp
}
